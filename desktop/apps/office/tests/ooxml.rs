//! Word and Excel files through the Office app's own open and save path.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use pikko_app_bridge::roots::Roots;
use pikko_office::{DocsModule, SheetsModule};
use serde_json::{Value, json};

const FIXTURES: &str = "../../../core/pikko-ooxml/tests/fixtures";

struct Home(PathBuf);
impl Home {
    fn new(tag: &str) -> Home {
        let p = std::fs::canonicalize(std::env::temp_dir())
            .expect("temp dir")
            .join(format!("pikko-office-ooxml-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("make home");
        Home(p)
    }
    fn roots(&self) -> Roots {
        Roots {
            home: self.0.clone(),
            drives: vec![],
        }
    }
    fn put(&self, name: &str) -> PathBuf {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(FIXTURES)
                .join(name),
        )
        .expect("fixture");
        let p = self.0.join(name);
        std::fs::write(&p, bytes).expect("copy fixture");
        p
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn parts(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).expect("open")).expect("zip");
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).expect("entry");
        let mut b = Vec::new();
        f.read_to_end(&mut b).expect("read");
        out.insert(f.name().to_string(), b);
    }
    out
}

fn changed(a: &Path, b: &Path) -> Vec<String> {
    let (pa, pb) = (parts(a), parts(b));
    let mut v: Vec<String> = pa
        .iter()
        .filter(|(k, v)| pb.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    v.extend(pb.keys().filter(|k| !pa.contains_key(*k)).cloned());
    v.sort();
    v
}

fn docs(home: &Home) -> std::sync::Arc<DocsModule> {
    DocsModule::new(
        home.0.join("state"),
        std::process::id(),
        0,
        PathBuf::from("/nonexistent"),
    )
}

/// The document the page was handed, from the script the host serves.
fn body_of(m: &DocsModule, reply: &Value) -> Value {
    let url = reply["body_url"].as_str().expect("body url");
    let key = url.strip_prefix("pikko://app/").expect("host url");
    let (bytes, _) = m.content(key).expect("served");
    let script = String::from_utf8(bytes).expect("utf8");
    let literal = script
        .strip_prefix("window.__pikkoDocsBody=JSON.parse(")
        .and_then(|s| s.strip_suffix(");"))
        .expect("script shape");
    let text: String = serde_json::from_str(literal).expect("string literal");
    serde_json::from_str(&text).expect("document json")
}

/// Saves `doc` as the document `opened` (an open's reply) names.
fn upload(m: &DocsModule, opened: &Value, doc: &Value, roots: &Roots) -> Result<Value, String> {
    let name = id_of(opened);
    let text = doc.to_string();
    let begin = m.save_begin(1, name, text.len() as u32)?;
    let id = begin["upload"].as_u64().expect("upload id") as u32;
    m.save_chunk(1, name, id, 0, &text)?;
    m.save_end(1, name, id, roots)
}

fn book_of(opened: &Value) -> u32 {
    opened["book"].as_u64().expect("its id") as u32
}

fn id_of(opened: &Value) -> u32 {
    opened["doc"].as_u64().expect("its id") as u32
}

#[test]
fn a_word_file_opens_edits_and_saves_back_as_word() {
    let home = Home::new("docx");
    let path = home.put("word-report.docx");
    let original = std::fs::read(&path).unwrap();
    let m = docs(&home);
    let roots = home.roots();
    let reply = m.open(1, &path, &roots).expect("opens");
    assert_eq!(reply["format"], "docx");
    assert_eq!(reply["read_only"], false);
    assert_eq!(reply["name"], "word-report.docx");
    let notice = reply["notice"].as_str().unwrap();
    assert!(
        notice.contains("headers and footers") && notice.contains("1 comments"),
        "{notice}"
    );
    let mut doc = body_of(&m, &reply);
    assert_eq!(doc["blocks"][1]["type"], "heading");
    // A save with no change writes the same file.
    upload(&m, &reply, &doc, &roots).expect("saves");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    // Change one paragraph.
    let last = doc["blocks"].as_array().unwrap().len() - 1;
    doc["blocks"][last]["runs"][0]["text"] = json!("The vinegar is about 0.85 M.");
    let r = upload(&m, &reply, &doc, &roots).expect("saves");
    assert_eq!(r["name"], "word-report.docx");
    let edited = std::fs::read(&path).unwrap();
    assert_ne!(edited, original);
    let backup = home.0.join("orig.docx");
    std::fs::write(&backup, &original).unwrap();
    assert_eq!(changed(&backup, &path), ["word/document.xml"]);
    // It opens again with the change, and nothing was left lying beside it.
    let again = m.open(2, &path, &roots).expect("reopens");
    assert_eq!(
        body_of(&m, &again)["blocks"][last]["runs"][0]["text"],
        "The vinegar is about 0.85 M."
    );
    let stray: Vec<_> = std::fs::read_dir(&home.0)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("pikko-save"))
        .collect();
    assert!(stray.is_empty(), "{stray:?}");
}

#[test]
fn save_as_plutos_format_leaves_the_word_file_alone() {
    let home = Home::new("docx-as");
    let path = home.put("word-report.docx");
    let original = std::fs::read(&path).unwrap();
    let m = docs(&home);
    let roots = home.roots();
    let reply = m.open(1, &path, &roots).unwrap();
    let mut doc = body_of(&m, &reply);
    doc["blocks"][2]["runs"][0]["text"] = json!("Changed in Plutos.");
    let plutos = home.0.join("report.pikkodoc");
    m.choose_target(1, id_of(&reply), plutos.clone()).unwrap();
    let r = upload(&m, &reply, &doc, &roots).expect("saves a Plutos document");
    assert_eq!(r["name"], "report.pikkodoc");
    assert_eq!(
        std::fs::read(&path).unwrap(),
        original,
        "the Word file is untouched"
    );
    let c = pikko_doc::load(&std::fs::read(&plutos).unwrap()).expect("a Plutos document");
    pikko_doc::validate(&c).expect("valid");
    assert!(!c.assets.is_empty(), "the picture came along");
    // From now on a plain save goes to the Plutos file.
    doc["blocks"][2]["runs"][0]["text"] = json!("Again.");
    upload(&m, &reply, &doc, &roots).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn macro_and_password_word_files_are_never_written() {
    let home = Home::new("docm");
    let path = home.put("macro.docm");
    let original = std::fs::read(&path).unwrap();
    let m = docs(&home);
    let roots = home.roots();
    let reply = m.open(1, &path, &roots).expect("opens to read");
    assert_eq!(reply["read_only"], true);
    assert!(reply["notice"].as_str().unwrap().contains("macros"));
    let doc = body_of(&m, &reply);
    let err = upload(&m, &reply, &doc, &roots).unwrap_err();
    assert!(err.contains("macros"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    // Saved as Plutos format, the content is kept and the macros are not.
    let plutos = home.0.join("copy.pikkodoc");
    m.choose_target(1, id_of(&reply), plutos.clone()).unwrap();
    upload(&m, &reply, &doc, &roots).expect("a copy in Plutos format");
    assert!(plutos.exists());

    let enc = home.put("encrypted.docx");
    let err = docs(&home).open(3, &enc, &roots).unwrap_err();
    assert!(err.contains("password"), "{err}");
}

#[test]
fn an_excel_file_opens_edits_and_saves_back_as_excel() {
    let home = Home::new("xlsx");
    let path = home.put("excel-budget.xlsx");
    let original = std::fs::read(&path).unwrap();
    let m = SheetsModule::new(
        home.0.join("state"),
        std::process::id(),
        0,
        PathBuf::from("/nonexistent"),
    );
    let roots = home.roots();
    let info = m.open(1, &path, &roots).expect("opens");
    assert_eq!(info["format"], "xlsx");
    assert_eq!(info["name"], "excel-budget.xlsx");
    assert_eq!(info["sheets"][0]["name"], "Sheet1");
    let notice = info["notice"].as_str().unwrap();
    assert!(
        notice.contains("merged cells") && notice.contains("charts"),
        "{notice}"
    );
    // No change, same file.
    m.save(1, book_of(&info), &roots).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    // Change a number: the formulas that read it follow, and the file stays an Excel file.
    let r = m.set_cell(1, book_of(&info), 0, 1, 1, "20").unwrap();
    assert!(r["cells"].as_array().unwrap().len() > 1);
    m.save(1, book_of(&info), &roots).unwrap();
    let backup = home.0.join("orig.xlsx");
    std::fs::write(&backup, &original).unwrap();
    assert_eq!(
        changed(&backup, &path),
        [
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml"
        ]
    );
    let sheet = String::from_utf8(parts(&path)["xl/worksheets/sheet1.xml"].clone()).unwrap();
    assert!(
        sheet.contains("<f t=\"shared\" ref=\"D2:D4\" si=\"0\">B2*C2</f><v>250</v>"),
        "{sheet}"
    );
    // Save As in Plutos format keeps the Excel file as the edit left it.
    let after = std::fs::read(&path).unwrap();
    m.set_cell(1, book_of(&info), 0, 3, 1, "9").unwrap();
    let plutos = home.0.join("budget.pikkosheet");
    m.choose_target(1, book_of(&info), plutos.clone()).unwrap();
    m.save(1, book_of(&info), &roots)
        .expect("saves a Plutos workbook");
    assert_eq!(std::fs::read(&path).unwrap(), after);
    let c = pikko_doc::load(&std::fs::read(&plutos).unwrap()).unwrap();
    pikko_doc::validate(&c).unwrap();
}

#[test]
fn a_macro_excel_file_opens_to_read_only() {
    let home = Home::new("xlsm");
    let path = home.put("macro.xlsm");
    let original = std::fs::read(&path).unwrap();
    let m = SheetsModule::new(
        home.0.join("state"),
        std::process::id(),
        0,
        PathBuf::from("/nonexistent"),
    );
    let roots = home.roots();
    let info = m.open(1, &path, &roots).unwrap();
    assert_eq!(info["read_only"], true);
    m.set_cell(1, book_of(&info), 0, 0, 0, "5").unwrap();
    let err = m.save(1, book_of(&info), &roots).unwrap_err();
    assert!(err.contains("macros"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn a_date_typed_into_an_excel_file_with_no_styles_part_saves() {
    let home = Home::new("xlsx-no-styles");
    let path = home.put("excel-minimal.xlsx");
    let original = std::fs::read(&path).unwrap();
    let m = SheetsModule::new(
        home.0.join("state"),
        std::process::id(),
        0,
        PathBuf::from("/nonexistent"),
    );
    let roots = home.roots();
    let info = m.open(1, &path, &roots).expect("opens");
    assert_eq!(info["format"], "xlsx");
    let c = m
        .set_cell(1, book_of(&info), 0, 0, 3, "2026-12-25")
        .unwrap();
    assert_eq!(c["cells"][0]["fmt"], "date", "{c}");
    m.save(1, book_of(&info), &roots)
        .expect("a typed date saves into a file with no styles part");
    let backup = home.0.join("orig.xlsx");
    std::fs::write(&backup, &original).unwrap();
    assert_eq!(
        changed(&backup, &path),
        [
            "[Content_Types].xml",
            "xl/_rels/workbook.xml.rels",
            "xl/styles.xml",
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml"
        ]
    );
    // Opened again, the date and what was there before are all in it.
    let again = SheetsModule::new(
        home.0.join("state2"),
        std::process::id(),
        0,
        PathBuf::from("/nonexistent"),
    );
    let info = again.open(2, &path, &roots).expect("opens again");
    let w = again.window(2, 0, 0, 1, 0, 4).unwrap();
    let shown: Vec<(String, String)> = w["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["shown"].as_str().unwrap().to_owned(),
                c["fmt"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("2".to_owned(), "general".to_owned()),
            ("3".to_owned(), "general".to_owned()),
            ("5".to_owned(), "general".to_owned()),
            ("2026-12-25".to_owned(), "date".to_owned()),
        ],
        "{info}"
    );
}
