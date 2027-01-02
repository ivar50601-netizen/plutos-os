//! The docs.* tools: arguments, files, saving, approvals, undo and export.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pikko_agent::generate::{
    CellEdit, DocGenerator, GenError, ModelGenerator, ModelSource, Rewrite, SourceText, source,
};
use pikko_agent::ipc::{Job, Where};
use pikko_agent::model::{ChatClient, ModelError, Msg, Reply};
use pikko_agent::tools::docs::{DocsCreate, DocsExport, DocsRewrite, register};
use pikko_agent::undo::{CommandRunner, FallbackUndo, UndoError};
use pikko_agent::{Executor, Outcome, Policy, Registry, Submit, Tool, ToolContext};
use pikko_doc::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn doc_container(title: &str, text: &str) -> Container {
    Container {
        kind: Kind::Doc,
        body: Body::Doc(Document {
            format_version: FORMAT_VERSION,
            title: title.into(),
            page: Page::A4,
            blocks: vec![
                Block::Heading {
                    level: 1,
                    runs: vec![Run::plain("Big title")],
                },
                Block::Paragraph {
                    align: Align::Left,
                    runs: vec![Run::plain(text)],
                },
                Block::List {
                    ordered: false,
                    items: vec![vec![Run::plain("item one")]],
                },
                Block::Table {
                    header_rows: 1,
                    rows: vec![vec![vec![Run::plain("c00")], vec![Run::plain("c01")]]],
                },
            ],
        }),
        assets: BTreeMap::new(),
    }
}

fn sheet_container() -> Container {
    let cell = |row, col, input: &str| CellEntry {
        row,
        col,
        input: input.into(),
        fmt: NumFmt::General,
        bold: false,
    };
    Container {
        kind: Kind::Sheet,
        body: Body::Sheet(Workbook {
            format_version: FORMAT_VERSION,
            title: "Book".into(),
            sheets: vec![Sheet {
                name: "S".into(),
                col_widths: vec![],
                cells: vec![cell(0, 0, "10"), cell(1, 2, "=SUM(A1:A2)")],
                charts: vec![],
            }],
        }),
        assets: BTreeMap::new(),
    }
}

fn deck_container() -> Container {
    Container {
        kind: Kind::Deck,
        body: Body::Deck(Deck {
            format_version: FORMAT_VERSION,
            title: "Deck".into(),
            theme: Theme::Pikko,
            slides: vec![Slide {
                layout: Layout::TitleBody,
                title: vec![Run::plain("Slide title")],
                body: vec![vec![Run::plain("Slide body")]],
                right: vec![],
                image: None,
                notes: "Speaker note".into(),
            }],
        }),
        assets: BTreeMap::new(),
    }
}

struct FakeGen {
    place: Where,
    template: bool,
    title: String,
    seen: Mutex<Vec<(Kind, String, Vec<String>)>>,
}

impl FakeGen {
    fn new(place: Where) -> Arc<FakeGen> {
        Arc::new(FakeGen {
            place,
            template: false,
            title: "My Letter".into(),
            seen: Mutex::new(vec![]),
        })
    }
}

#[async_trait]
impl DocGenerator for FakeGen {
    async fn generate(
        &self,
        kind: Kind,
        prompt: &str,
        source: &[SourceText],
    ) -> Result<(Container, Where), GenError> {
        self.seen.lock().unwrap().push((
            kind,
            prompt.into(),
            source.iter().map(|s| s.text.clone()).collect(),
        ));
        let c = match kind {
            Kind::Doc => doc_container(&self.title, "body"),
            Kind::Sheet => sheet_container(),
            Kind::Deck => deck_container(),
        };
        Ok((c, self.place))
    }
    async fn generate_noted(
        &self,
        kind: Kind,
        prompt: &str,
        source: &[SourceText],
    ) -> Result<(Container, Where, bool), GenError> {
        let (c, w) = self.generate(kind, prompt, source).await?;
        Ok((c, w, self.template))
    }
    async fn rewrite(
        &self,
        kind: Kind,
        _selection: &str,
        _instruction: &str,
    ) -> Result<(Rewrite, Where), GenError> {
        Ok(match kind {
            Kind::Sheet => (
                Rewrite::SheetEdits(vec![CellEdit {
                    row: 4,
                    col: 5,
                    input: "=SUM(B4:D4)".into(),
                }]),
                self.place,
            ),
            _ => (Rewrite::Text("shorter words".into()), self.place),
        })
    }
}

/// Records argv and, like the real program, writes the file named last.
#[derive(Default)]
struct TouchRunner {
    calls: Mutex<Vec<Vec<String>>>,
}

impl CommandRunner for TouchRunner {
    fn run(&self, argv: &[&str]) -> Result<String, UndoError> {
        self.calls
            .lock()
            .unwrap()
            .push(argv.iter().map(|s| s.to_string()).collect());
        fs::write(argv[3], b"exported").unwrap();
        Ok(String::new())
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    staging: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    Env {
        staging: root.join("staging"),
        home,
        root,
        _tmp: tmp,
    }
}

fn executor(e: &Env, generator: Arc<dyn DocGenerator>, runner: Arc<dyn CommandRunner>) -> Executor {
    let mut reg = Registry::new();
    register(&mut reg, generator, e.home.clone(), runner);
    Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(e.staging.clone())),
    )
}

fn save_to(path: &Path, c: &Container) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, save(c).unwrap()).unwrap();
}

fn create_tool(e: &Env, generator: Arc<dyn DocGenerator>) -> DocsCreate {
    DocsCreate::new(generator, e.home.clone())
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[tokio::test]
async fn create_asks_first_only_when_files_go_to_cloud() {
    let e = env();
    let tool = create_tool(&e, FakeGen::new(Where::Cloud));
    let cloud = ToolContext {
        will_use_cloud: true,
    };
    let device = ToolContext {
        will_use_cloud: false,
    };
    let with_files = json!({"kind": "doc", "prompt": "x", "files": [e.home.join("a.txt")]});
    let no_files = json!({"kind": "doc", "prompt": "x", "files": []});
    assert_eq!(tool.raise_action(&with_files, &cloud), Some("online.send"));
    assert_eq!(tool.raise_action(&no_files, &cloud), None);
    assert_eq!(
        tool.raise_action(&json!({"kind": "doc", "prompt": "x"}), &cloud),
        None
    );
    assert_eq!(tool.raise_action(&with_files, &device), None);

    // Through the executor: it asks, and the card names the file but not its text.
    fs::write(e.home.join("a.txt"), "SECRET CONTENT").unwrap();
    let ex = executor(
        &e,
        FakeGen::new(Where::Cloud),
        Arc::new(TouchRunner::default()),
    );
    match ex
        .submit_with(
            pikko_agent::ToolCall {
                tool: "docs.create".into(),
                args: with_files.clone(),
            },
            false,
            &cloud,
        )
        .await
    {
        Submit::NeedsApproval { plan, .. } => {
            let d = plan.details.join("\n");
            assert!(d.contains("a.txt"));
            assert!(!d.contains("SECRET"));
        }
        other => panic!("{other:?}"),
    }
    assert!(names_in(&e.home.join("Documents")).is_empty());
}

#[tokio::test]
async fn create_from_files_on_device_does_not_ask() {
    let e = env();
    fs::write(e.home.join("a.txt"), "notes").unwrap();
    let ex = executor(
        &e,
        FakeGen::new(Where::Device),
        Arc::new(TouchRunner::default()),
    );
    let args = json!({"kind": "doc", "prompt": "summarise", "files": [e.home.join("a.txt")]});
    let ctx = ToolContext {
        will_use_cloud: false,
    };
    match ex
        .submit_with(
            pikko_agent::ToolCall {
                tool: "docs.create".into(),
                args,
            },
            false,
            &ctx,
        )
        .await
    {
        Submit::Done {
            outcome: Outcome::Done { .. },
            ..
        } => {}
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn file_outside_home_refused() {
    let e = env();
    let outside = e.root.join("elsewhere.txt");
    fs::write(&outside, "x").unwrap();
    let tool = create_tool(&e, FakeGen::new(Where::Device));
    let args = |p: &Path| json!({"kind": "doc", "prompt": "x", "files": [p]});
    assert!(tool.plan(&args(&outside)).await.is_err());
    // A link inside home that points out of it.
    #[cfg(unix)]
    {
        let link = e.home.join("link.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(tool.plan(&args(&link)).await.is_err());
    }
    // A relative path and a path with ..
    assert!(tool.plan(&args(Path::new("a.txt"))).await.is_err());
    assert!(
        tool.plan(&args(&e.home.join("../elsewhere.txt")))
            .await
            .is_err()
    );
    // A missing file.
    assert!(tool.plan(&args(&e.home.join("nope.txt"))).await.is_err());
    // Too many files.
    fs::write(e.home.join("ok.txt"), "x").unwrap();
    let six: Vec<_> = (0..6).map(|_| e.home.join("ok.txt")).collect();
    assert!(
        tool.plan(&json!({"kind": "doc", "prompt": "x", "files": six}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn pdf_or_docx_source_refused_in_plain_words() {
    let e = env();
    let tool = create_tool(&e, FakeGen::new(Where::Device));
    for name in ["a.pdf", "a.docx", "a", "a.txt.exe"] {
        fs::write(e.home.join(name), "x").unwrap();
        let err = tool
            .plan(&json!({"kind": "doc", "prompt": "x", "files": [e.home.join(name)]}))
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "I can read Plutos documents and plain text for now.",
            "{name}"
        );
    }
    // Over 2 MB.
    fs::write(e.home.join("big.txt"), vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
    assert!(
        tool.plan(&json!({"kind": "doc", "prompt": "x", "files": [e.home.join("big.txt")]}))
            .await
            .is_err()
    );
    // A folder named like a text file.
    fs::create_dir(e.home.join("dir.txt")).unwrap();
    assert!(
        tool.plan(&json!({"kind": "doc", "prompt": "x", "files": [e.home.join("dir.txt")]}))
            .await
            .is_err()
    );
}

#[test]
fn source_text_extracts_each_pikko_kind() {
    let e = env();
    save_to(
        &e.home.join("a.pikkodoc"),
        &doc_container("T", "the paragraph"),
    );
    save_to(&e.home.join("b.pikkosheet"), &sheet_container());
    save_to(&e.home.join("c.pikkoslides"), &deck_container());
    fs::write(e.home.join("d.txt"), "plain words").unwrap();
    fs::write(e.home.join("e.md"), "# heading").unwrap();

    let d = source::source_text(&e.home.join("a.pikkodoc")).unwrap();
    assert_eq!(d.name, "a.pikkodoc");
    for want in ["Big title", "the paragraph", "item one", "c00", "c01"] {
        assert!(d.text.contains(want), "{want} in {}", d.text);
    }
    let s = source::source_text(&e.home.join("b.pikkosheet")).unwrap();
    assert!(s.text.contains("0,0: 10"), "{}", s.text);
    assert!(s.text.contains("1,2: =SUM(A1:A2)"), "{}", s.text);
    let k = source::source_text(&e.home.join("c.pikkoslides")).unwrap();
    for want in ["Slide title", "Slide body", "Speaker note"] {
        assert!(k.text.contains(want), "{want} in {}", k.text);
    }
    assert_eq!(
        source::source_text(&e.home.join("d.txt")).unwrap().text,
        "plain words"
    );
    assert_eq!(
        source::source_text(&e.home.join("e.md")).unwrap().text,
        "# heading"
    );

    // Not UTF-8.
    fs::write(e.home.join("bad.txt"), [0xff, 0xfe, 0xfd]).unwrap();
    assert!(source::source_text(&e.home.join("bad.txt")).is_err());
    // A damaged Pikko file.
    fs::write(e.home.join("x.pikkodoc"), b"junk").unwrap();
    assert!(source::source_text(&e.home.join("x.pikkodoc")).is_err());
}

#[test]
fn source_text_limits() {
    let e = env();
    // 200 KB cap, cut on a character boundary.
    let text = "é".repeat(150_000); // 300 KB
    fs::write(e.home.join("big.txt"), text).unwrap();
    let t = source::source_text(&e.home.join("big.txt")).unwrap().text;
    assert!(t.len() <= 200 * 1024);
    assert!(t.chars().all(|c| c == 'é'));
    // Only the first 5,000 cells of a sheet.
    let cells: Vec<CellEntry> = (0..6000)
        .map(|i| CellEntry {
            row: i,
            col: 0,
            input: format!("v{i}"),
            fmt: NumFmt::General,
            bold: false,
        })
        .collect();
    let c = Container {
        kind: Kind::Sheet,
        body: Body::Sheet(Workbook {
            format_version: FORMAT_VERSION,
            title: "B".into(),
            sheets: vec![Sheet {
                name: "S".into(),
                col_widths: vec![],
                cells,
                charts: vec![],
            }],
        }),
        assets: BTreeMap::new(),
    };
    save_to(&e.home.join("many.pikkosheet"), &c);
    let t = source::source_text(&e.home.join("many.pikkosheet"))
        .unwrap()
        .text;
    assert_eq!(t.lines().count(), 5000);
    assert!(t.contains("4999,0: v4999") && !t.contains("5000,0"));
    // The total over several files is capped too.
    let all = source::source_texts(&[e.home.join("big.txt"), e.home.join("big.txt")]).unwrap();
    assert!(all.iter().map(|s| s.text.len()).sum::<usize>() <= 200 * 1024);
}

async fn make(ex: &Executor, args: Value) -> (Value, Option<uuid::Uuid>, String) {
    let ctx = ToolContext {
        will_use_cloud: false,
    };
    match ex
        .submit_with(
            pikko_agent::ToolCall {
                tool: "docs.create".into(),
                args,
            },
            false,
            &ctx,
        )
        .await
    {
        Submit::Done {
            outcome: Outcome::Done { message, result },
            change_id,
        } => (result.unwrap(), change_id, message),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn never_overwrites() {
    let e = env();
    fs::create_dir_all(e.home.join("Documents")).unwrap();
    fs::write(e.home.join("Documents/My Letter.pikkodoc"), "precious").unwrap();
    let ex = executor(
        &e,
        FakeGen::new(Where::Device),
        Arc::new(TouchRunner::default()),
    );
    let (a, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    let (b, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    assert_ne!(a["path"], b["path"]);
    assert_eq!(
        fs::read_to_string(e.home.join("Documents/My Letter.pikkodoc")).unwrap(),
        "precious"
    );
    assert_eq!(names_in(&e.home.join("Documents")).len(), 3);
    for r in [&a, &b] {
        let p = PathBuf::from(r["path"].as_str().unwrap());
        assert!(p.starts_with(e.home.join("Documents")));
        load(&fs::read(p).unwrap()).unwrap();
    }
}

#[tokio::test]
async fn awkward_titles_make_safe_names() {
    let e = env();
    let mut g = FakeGen {
        place: Where::Device,
        template: false,
        title: "../../etc/passwd: a/b\\c".into(),
        seen: Mutex::new(vec![]),
    };
    g.title.push('\u{0}');
    let ex = executor(&e, Arc::new(g), Arc::new(TouchRunner::default()));
    let (r, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    let p = PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(p.parent().unwrap(), e.home.join("Documents"));
    assert!(p.extension().unwrap() == "pikkodoc");
}

#[tokio::test]
async fn titles_in_tamil_hindi_and_thai_keep_their_marks() {
    for title in [
        "தமிழ் பாடம்",
        "हिन्दी निबंध",
        "ภาษาไทย ที่นี่",
        // An accent typed as its own character.
        "re\u{301}sume\u{301}",
    ] {
        let e = env();
        let g = FakeGen {
            place: Where::Device,
            template: false,
            title: title.into(),
            seen: Mutex::new(vec![]),
        };
        let ex = executor(&e, Arc::new(g), Arc::new(TouchRunner::default()));
        let (r, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
        let p = PathBuf::from(r["path"].as_str().unwrap());
        assert_eq!(
            p.file_name().unwrap().to_str().unwrap(),
            format!("{title}.pikkodoc")
        );
    }
}

#[tokio::test]
async fn titles_with_no_letters_and_long_titles_make_good_names() {
    // Only a joiner, only a mark, only dashes: no usable letter.
    for title in ["\u{200d}", "\u{301}\u{301}", " - - ", "\u{bcd}"] {
        let e = env();
        let g = FakeGen {
            place: Where::Device,
            template: false,
            title: title.into(),
            seen: Mutex::new(vec![]),
        };
        let ex = executor(&e, Arc::new(g), Arc::new(TouchRunner::default()));
        let (r, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
        let p = PathBuf::from(r["path"].as_str().unwrap());
        assert_eq!(
            p.file_name().unwrap().to_str().unwrap(),
            "Untitled.pikkodoc"
        );
    }
    // 79 letters, then a letter with a vowel sign that would be cut in two.
    let title = format!("{}\u{ba4}\u{bbe}x", "a".repeat(79));
    let e = env();
    let g = FakeGen {
        place: Where::Device,
        template: false,
        title,
        seen: Mutex::new(vec![]),
    };
    let ex = executor(&e, Arc::new(g), Arc::new(TouchRunner::default()));
    let (r, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    let p = PathBuf::from(r["path"].as_str().unwrap());
    let name = p.file_stem().unwrap().to_str().unwrap().to_string();
    assert_eq!(
        name,
        "a".repeat(79),
        "the letter and its sign are both left out"
    );

    // Joiners at either end are dropped; so is a virama left at the end by a cut.
    // (U+0B95 ka, U+0BCD virama, U+0BB7 sha: a joined letter.)
    let tamil_word = "\u{ba4}\u{bae}\u{bbf}\u{bb4}\u{bcd}";
    let cases = [
        (format!("{}\u{200d}b", "a".repeat(79)), "a".repeat(79)),
        ("\u{200d}\u{200c}abc".to_string(), "abc".to_string()),
        (
            format!("{}\u{b95}\u{bcd}\u{bb7}", "a".repeat(78)),
            "a".repeat(78) + "\u{b95}",
        ),
        // A title that ends in a virama on its own is kept whole.
        (tamil_word.to_string(), tamil_word.to_string()),
    ];
    for (title, want) in cases {
        let e = env();
        let g = FakeGen {
            place: Where::Device,
            template: false,
            title,
            seen: Mutex::new(vec![]),
        };
        let ex = executor(&e, Arc::new(g), Arc::new(TouchRunner::default()));
        let (r, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
        let p = PathBuf::from(r["path"].as_str().unwrap());
        assert_eq!(p.file_stem().unwrap().to_str().unwrap(), want);
    }
}

#[tokio::test]
async fn create_result_is_path_and_kind() {
    let e = env();
    let ex = executor(
        &e,
        FakeGen::new(Where::Device),
        Arc::new(TouchRunner::default()),
    );
    for (kind, ext) in [
        ("doc", "pikkodoc"),
        ("sheet", "pikkosheet"),
        ("deck", "pikkoslides"),
    ] {
        let (r, ..) = make(&ex, json!({"kind": kind, "prompt": "x"})).await;
        assert_eq!(r["kind"], kind);
        assert!(r["path"].as_str().unwrap().ends_with(ext));
        assert!(Path::new(r["path"].as_str().unwrap()).is_file());
    }
}

#[tokio::test]
async fn cloud_reply_carries_where_cloud() {
    let e = env();
    let ex = executor(
        &e,
        FakeGen::new(Where::Cloud),
        Arc::new(TouchRunner::default()),
    );
    let (r, _, message) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    assert_eq!(r["where"], "cloud");
    assert!(!message.contains("template"));
    let ex = executor(
        &e,
        FakeGen::new(Where::Device),
        Arc::new(TouchRunner::default()),
    );
    let (r, ..) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    assert_eq!(r["where"], "device");
}

#[tokio::test]
async fn template_reply_says_so() {
    let e = env();
    let g = Arc::new(FakeGen {
        place: Where::Device,
        template: true,
        title: "T".into(),
        seen: Mutex::new(vec![]),
    });
    let ex = executor(&e, g, Arc::new(TouchRunner::default()));
    let (_, _, message) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    assert_eq!(
        message,
        "I made this on this device from a simple template. Fill in the highlighted parts."
    );
}

#[tokio::test]
async fn unknown_fields_in_args_refused() {
    let e = env();
    let c = create_tool(&e, FakeGen::new(Where::Device));
    assert!(
        c.plan(&json!({"kind": "doc", "prompt": "x", "path": "/etc/passwd"}))
            .await
            .is_err()
    );
    assert!(
        c.plan(&json!({"kind": "book", "prompt": "x"}))
            .await
            .is_err()
    );
    assert!(c.plan(&json!({"kind": "doc", "prompt": ""})).await.is_err());
    assert!(
        c.plan(&json!({"kind": "doc", "prompt": "a".repeat(4001)}))
            .await
            .is_err()
    );
    assert!(
        c.plan(&json!({"kind": "doc", "prompt": "a".repeat(4000)}))
            .await
            .is_ok()
    );
    let r = DocsRewrite::new(FakeGen::new(Where::Device));
    assert!(
        r.plan(&json!({"kind": "doc", "selection": "a", "instruction": "b", "path": "/x"}))
            .await
            .is_err()
    );
    assert!(
        r.plan(&json!({"kind": "doc", "selection": "a".repeat(20 * 1024 + 1), "instruction": "b"}))
            .await
            .is_err()
    );
    assert!(
        r.plan(&json!({"kind": "doc", "selection": "a", "instruction": "b".repeat(1001)}))
            .await
            .is_err()
    );
    assert!(
        r.plan(&json!({"kind": "doc", "selection": "a".repeat(20 * 1024), "instruction": "b"}))
            .await
            .is_ok()
    );
    let x = DocsExport::new(e.home.clone(), Arc::new(TouchRunner::default()));
    assert!(
        x.plan(&json!({"path": e.home.join("a.pikkodoc"), "format": "docx", "extra": 1}))
            .await
            .is_err()
    );
    // The schemas say the same.
    for s in [c.schema(), r.schema(), x.schema()] {
        assert_eq!(s["additionalProperties"], json!(false));
    }
}

#[tokio::test]
async fn rewrite_result_shapes_by_kind() {
    let e = env();
    let ex = executor(
        &e,
        FakeGen::new(Where::Cloud),
        Arc::new(TouchRunner::default()),
    );
    let ctx = ToolContext::default();
    let run = |kind: &str| {
        let args = json!({"kind": kind, "selection": "a", "instruction": "b"});
        ex.submit_with(
            pikko_agent::ToolCall {
                tool: "docs.rewrite".into(),
                args,
            },
            false,
            &ctx,
        )
    };
    for kind in ["doc", "deck"] {
        match run(kind).await {
            Submit::Done {
                outcome: Outcome::Done {
                    result: Some(r), ..
                },
                ..
            } => {
                assert_eq!(r["text"], "shorter words");
                assert!(r.get("edits").is_none());
                assert_eq!(r["where"], "cloud");
            }
            other => panic!("{other:?}"),
        }
    }
    match run("sheet").await {
        Submit::Done {
            outcome: Outcome::Done {
                result: Some(r), ..
            },
            ..
        } => {
            assert_eq!(
                r["edits"],
                json!([{"row": 4, "col": 5, "input": "=SUM(B4:D4)"}])
            );
            assert!(r.get("text").is_none());
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn undo_moves_the_new_file_to_staging() {
    let e = env();
    let ex = executor(
        &e,
        FakeGen::new(Where::Device),
        Arc::new(TouchRunner::default()),
    );
    let (r, change_id, _) = make(&ex, json!({"kind": "doc", "prompt": "x"})).await;
    let path = PathBuf::from(r["path"].as_str().unwrap());
    assert!(path.is_file());
    let id = change_id.expect("a new document can be undone");
    ex.undo_change(id).await.unwrap();
    assert!(!path.exists());
    // It is in staging, not deleted.
    let moved: Vec<_> = walk(&e.staging);
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(load(&fs::read(&moved[0]).unwrap()).unwrap().kind, Kind::Doc);
    // A second undo does nothing more.
    assert!(ex.undo_change(id).await.is_err());
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test]
async fn undo_after_an_approved_cloud_create() {
    let e = env();
    fs::write(e.home.join("a.txt"), "notes").unwrap();
    let ex = executor(
        &e,
        FakeGen::new(Where::Cloud),
        Arc::new(TouchRunner::default()),
    );
    let ctx = ToolContext {
        will_use_cloud: true,
    };
    let args = json!({"kind": "doc", "prompt": "x", "files": [e.home.join("a.txt")]});
    let Submit::NeedsApproval { id, .. } = ex
        .submit_with(
            pikko_agent::ToolCall {
                tool: "docs.create".into(),
                args,
            },
            false,
            &ctx,
        )
        .await
    else {
        panic!("should ask")
    };
    let (outcome, change_id) = ex.approve(id).await.unwrap();
    let Outcome::Done {
        result: Some(r), ..
    } = outcome
    else {
        panic!()
    };
    let path = PathBuf::from(r["path"].as_str().unwrap());
    assert!(path.is_file());
    ex.undo_change(change_id.unwrap()).await.unwrap();
    assert!(!path.exists());
    // A rewrite makes nothing, so it leaves nothing to undo.
    let args = json!({"kind": "doc", "selection": "a", "instruction": "b"});
    let Submit::Done { change_id, .. } = ex
        .submit_with(
            pikko_agent::ToolCall {
                tool: "docs.rewrite".into(),
                args,
            },
            false,
            &ctx,
        )
        .await
    else {
        panic!()
    };
    assert!(change_id.is_none());
}

#[tokio::test]
async fn export_uses_fixed_argv_and_checks_format_against_kind() {
    let e = env();
    let runner = Arc::new(TouchRunner::default());
    let tool = DocsExport::new(e.home.clone(), runner.clone());
    save_to(
        &e.home.join("Documents/Report.pikkodoc"),
        &doc_container("R", "x"),
    );
    save_to(
        &e.home.join("Documents/Book.pikkosheet"),
        &sheet_container(),
    );
    save_to(
        &e.home.join("Documents/Deck.pikkoslides"),
        &deck_container(),
    );
    let src = e.home.join("Documents/Report.pikkodoc");

    let args = json!({"path": src, "format": "docx"});
    let plan = tool.plan(&args).await.unwrap();
    let out = tool.apply(&plan, &args).await.unwrap();
    let Outcome::Done {
        result: Some(r), ..
    } = out
    else {
        panic!()
    };
    let out_path = e.home.join("Documents/Report.docx");
    assert_eq!(r["path"], json!(out_path));
    assert_eq!(
        runner.calls.lock().unwrap()[0],
        vec![
            "pikko-export".to_string(),
            src.display().to_string(),
            "docx".into(),
            out_path.display().to_string()
        ]
    );
    // Never overwrites: the next one gets a number.
    let again = tool.apply(&plan, &args).await.unwrap();
    let Outcome::Done {
        result: Some(r2), ..
    } = again
    else {
        panic!()
    };
    assert_ne!(r2["path"], r["path"]);
    assert_eq!(fs::read(&out_path).unwrap(), b"exported");

    // Formats must suit the kind.
    let bad = |p: &str, f: &str| json!({"path": e.home.join("Documents").join(p), "format": f});
    for (p, f) in [
        ("Report.pikkodoc", "xlsx"),
        ("Report.pikkodoc", "pptx"),
        ("Book.pikkosheet", "docx"),
        ("Book.pikkosheet", "pptx"),
        ("Deck.pikkoslides", "docx"),
        ("Deck.pikkoslides", "xlsx"),
        ("Deck.pikkoslides", "odt"),
    ] {
        assert!(tool.plan(&bad(p, f)).await.is_err(), "{p} {f}");
    }
    for (p, f) in [
        ("Report.pikkodoc", "pdf"),
        ("Book.pikkosheet", "xlsx"),
        ("Book.pikkosheet", "pdf"),
        ("Deck.pikkoslides", "pptx"),
        ("Deck.pikkoslides", "pdf"),
    ] {
        assert!(tool.plan(&bad(p, f)).await.is_ok(), "{p} {f}");
    }
    // Not a Pikko file, outside home, or a link out.
    fs::write(e.home.join("x.txt"), "x").unwrap();
    assert!(
        tool.plan(&json!({"path": e.home.join("x.txt"), "format": "pdf"}))
            .await
            .is_err()
    );
    let outside = e.root.join("o.pikkodoc");
    save_to(&outside, &doc_container("O", "x"));
    assert!(
        tool.plan(&json!({"path": outside, "format": "pdf"}))
            .await
            .is_err()
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, e.home.join("l.pikkodoc")).unwrap();
        assert!(
            tool.plan(&json!({"path": e.home.join("l.pikkodoc"), "format": "pdf"}))
                .await
                .is_err()
        );
    }
}

// ---- the real generator behind the tool: hostile output saves nothing ----

struct HostileSource;
struct Hostile;

#[async_trait]
impl ChatClient for Hostile {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text("{not json".into()))
    }
}

#[async_trait]
impl ModelSource for HostileSource {
    async fn client(&self, _: Job) -> Option<Arc<dyn ChatClient>> {
        Some(Arc::new(Hostile))
    }
}

#[tokio::test]
async fn hostile_output_through_the_tool_saves_nothing() {
    let e = env();
    let ex = executor(
        &e,
        Arc::new(ModelGenerator::new(Arc::new(HostileSource))),
        Arc::new(TouchRunner::default()),
    );
    let ctx = ToolContext::default();
    let args = json!({"kind": "doc", "prompt": "x"});
    match ex
        .submit_with(
            pikko_agent::ToolCall {
                tool: "docs.create".into(),
                args,
            },
            false,
            &ctx,
        )
        .await
    {
        Submit::Done {
            outcome: Outcome::Refused { message },
            change_id: None,
        } => {
            assert_eq!(
                message,
                "I couldn't make that into a document. Nothing was saved."
            )
        }
        other => panic!("{other:?}"),
    }
    assert!(names_in(&e.home.join("Documents")).is_empty());
}
