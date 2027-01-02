//! The business starter kit, slice 1 (SPEC-0037, ADR-0054): kit files, the
//! site reader with saved fixture sites (no network), the details, filling
//! the templates, the `docs.starter_kit` tool with undo, and the thread flow.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use pikko_agent::business::details::{Details, Found, find_details};
use pikko_agent::business::kit::{builtin_kits, kit_by_id, match_kit, parse_kit};
use pikko_agent::business::site::{
    Fetched, Fetcher, MAX_PAGE_BYTES, Page, SiteError, Url, is_public_ip, parse_site, read_site,
};
use pikko_agent::business::tool::{STARTER_KIT, StarterKit};
use pikko_agent::business::{BusinessSetup, fill};
use pikko_agent::ipc::{Request, Response};
use pikko_agent::model::{ChatClient, ModelChooser, ModelError, Msg, Reply, SpendTracker};
use pikko_agent::secrets::MemoryStore;
use pikko_agent::service::Service;
use pikko_agent::undo::FallbackUndo;
use pikko_agent::{Executor, Policy, Registry, Submit, ToolCall};
use pikko_doc::{Block, Body};
use serde_json::{Value, json};

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/business");

// ------------------------------------------------------------ fixtures

/// One pretend page: (status, location, content type, body).
type FixturePage = (u16, Option<String>, Option<String>, Vec<u8>);

/// A pretend site: path → page. Counts gets.
#[derive(Default)]
struct FixtureSite {
    pages: HashMap<String, FixturePage>,
    asked: Mutex<Vec<String>>,
}

impl FixtureSite {
    /// Every `*.html` in `tests/data/business/<dir>`: `index.html` is `/`,
    /// `x.html` is `/x.html` and `/x/`.
    fn from_dir(dir: &str) -> FixtureSite {
        let mut site = FixtureSite::default();
        for e in fs::read_dir(Path::new(DATA).join(dir)).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let body = fs::read(&p).unwrap();
            if name == "index.html" {
                site.html("/", body);
            } else {
                let stem = name.trim_end_matches(".html").to_string();
                site.html(&format!("/{name}"), body.clone());
                site.html(&format!("/{stem}/"), body);
            }
        }
        site
    }
    fn html(&mut self, path: &str, body: Vec<u8>) {
        self.pages.insert(
            path.into(),
            (200, None, Some("text/html; charset=utf-8".into()), body),
        );
    }
    fn page(&mut self, path: &str, status: u16, location: Option<&str>, ctype: &str, body: &str) {
        self.pages.insert(
            path.into(),
            (
                status,
                location.map(str::to_string),
                Some(ctype.into()),
                body.as_bytes().to_vec(),
            ),
        );
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl Fetcher for FixtureSite {
    async fn get(&self, url: &Url) -> Result<Fetched, SiteError> {
        self.asked.lock().unwrap().push(url.to_string());
        match self.pages.get(url.path()) {
            Some((status, location, ctype, body)) => Ok(Fetched {
                status: *status,
                location: location.clone(),
                content_type: ctype.clone(),
                body: body.clone(),
            }),
            None => Ok(Fetched {
                status: 404,
                location: None,
                content_type: Some("text/html".into()),
                body: b"not found".to_vec(),
            }),
        }
    }
}

async fn read(dir: &str, site: &str) -> Vec<Page> {
    let f = FixtureSite::from_dir(dir);
    read_site(&f, &parse_site(site).unwrap()).await.unwrap()
}

// ------------------------------------------------------------ kit files

#[test]
fn both_built_in_kits_load() {
    let ids: Vec<_> = builtin_kits().iter().map(|k| k.id.as_str()).collect();
    assert_eq!(ids, vec!["tutoring", "freelance"]);
    for k in builtin_kits() {
        assert!(!k.templates.is_empty());
        assert!(
            k.templates
                .iter()
                .any(|t| t.template == "invoice" && t.fill)
        );
        assert!(k.templates.iter().any(|t| t.template == "letter" && t.fill));
        for t in &k.templates {
            assert!(
                fill::make(t, &Details::default()).is_some(),
                "{} has template {}",
                k.id,
                t.template
            );
        }
    }
}

const GOOD_KIT: &str = r#"
id = "test"
name = "Test"
described = "testing"
words = ["test"]
[[templates]]
template = "letter"
title = "Letter"
"#;

#[test]
fn a_kit_job_must_say_what_it_looks_at() {
    let no_scope = format!(
        "{GOOD_KIT}\n[[jobs]]\nname = \"J\"\nwhat = \"w\"\nschedule = {{ kind = \"manual\" }}\n"
    );
    let e = parse_kit(&no_scope).unwrap_err().to_string();
    assert!(e.contains("looks at"), "{e}");
    let ok = format!("{no_scope}looks_at = [\"apps\"]\n");
    assert_eq!(parse_kit(&ok).unwrap().jobs.len(), 1);
}

#[test]
fn a_kit_job_cannot_carry_a_grant() {
    let with_grant = format!(
        "{GOOD_KIT}\n[[jobs]]\nname = \"J\"\nwhat = \"w\"\nschedule = {{ kind = \"manual\" }}\nlooks_at = [\"files\"]\n[jobs.grant]\nfolders = [\"/\"]\n"
    );
    assert!(parse_kit(&with_grant).is_err());
}

#[test]
fn a_kit_names_only_templates_that_exist_and_fields_it_knows() {
    assert!(parse_kit(GOOD_KIT).is_ok());
    assert!(parse_kit(&GOOD_KIT.replace("\"letter\"", "\"price_list\"")).is_err());
    assert!(parse_kit(&format!("{GOOD_KIT}\nrun = \"rm -rf\"\n")).is_err());
    assert!(parse_kit(&GOOD_KIT.replace("words = [\"test\"]", "words = []")).is_err());
}

#[test]
fn kits_are_matched_by_their_words() {
    assert_eq!(
        match_kit("One-to-one maths lessons and exam revision for pupils", 2)
            .map(|k| k.id.as_str()),
        Some("tutoring")
    );
    assert_eq!(
        match_kit("Freelance designer: logos and websites for clients", 2).map(|k| k.id.as_str()),
        Some("freelance")
    );
    assert_eq!(match_kit("Fresh bread and cakes made to order", 2), None);
    assert_eq!(
        match_kit("tutoring", 1).map(|k| k.id.as_str()),
        Some("tutoring")
    );
    assert_eq!(match_kit("business", 1), None);
    assert!(kit_by_id("tutoring").is_some() && kit_by_id("shop").is_none());
}

// ------------------------------------------------------------ addresses

#[test]
fn an_address_becomes_one_https_site() {
    let s = parse_site("maya-tutoring.example").unwrap();
    assert_eq!(s.front().as_str(), "https://maya-tutoring.example/");
    assert_eq!(s.host(), "maya-tutoring.example");
    let s = parse_site(" https://Maya-Tutoring.example/home. ").unwrap();
    assert_eq!(s.front().as_str(), "https://maya-tutoring.example/home");
}

#[test]
fn addresses_that_arent_a_public_https_site_are_refused() {
    assert_eq!(
        parse_site("http://maya.example").unwrap_err(),
        SiteError::NotHttps
    );
    assert_eq!(
        parse_site("ftp://maya.example").unwrap_err(),
        SiteError::NotHttps
    );
    for private in [
        "localhost",
        "https://localhost/",
        "printer.local",
        "https://127.0.0.1/",
        "https://10.1.2.3",
        "https://192.168.1.1",
        "https://172.16.0.9",
        "https://169.254.169.254/latest/meta-data",
        "https://100.64.0.1",
        "https://0.0.0.0",
        "https://[::1]/",
        "https://[fe80::1]/",
        "https://[fd00::1]/",
        "https://[::ffff:192.168.0.1]/",
        "router.home.arpa",
    ] {
        assert_eq!(
            parse_site(private).unwrap_err(),
            SiteError::Private,
            "{private}"
        );
    }
    for odd in [
        "https://user:pw@maya.example/",
        "https://maya.example:8443/",
        "nodot",
        "",
    ] {
        assert!(
            matches!(parse_site(odd), Err(SiteError::Address(_))),
            "{odd}: {:?}",
            parse_site(odd)
        );
    }
}

#[test]
fn public_and_private_addresses() {
    for ip in ["93.184.216.34", "2606:4700::1111", "8.8.8.8"] {
        assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
    }
    for ip in [
        "127.0.0.1",
        "10.0.0.1",
        "192.168.0.1",
        "172.31.255.255",
        "169.254.0.1",
        "100.100.100.100",
        "255.255.255.255",
        "224.0.0.1",
        "::1",
        "::",
        "fc00::1",
        "fe80::1",
        "::ffff:10.0.0.1",
        "64:ff9b::a00:1",
    ] {
        assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
    }
}

// ------------------------------------------------------------ reading

#[tokio::test]
async fn reads_the_front_page_and_at_most_four_more_of_the_same_site() {
    let f = FixtureSite::from_dir("maya");
    let pages = read_site(&f, &parse_site("maya-tutoring.example").unwrap())
        .await
        .unwrap();
    let paths: Vec<_> = pages.iter().map(|p| p.url.path().to_string()).collect();
    assert_eq!(paths[0], "/");
    assert!(paths.len() <= 5);
    for want in ["/about.html", "/lessons.html", "/contact.html"] {
        assert!(paths.iter().any(|p| p == want), "{want} in {paths:?}");
    }
    let asked = f.asked();
    assert!(
        asked
            .iter()
            .all(|u| u.starts_with("https://maya-tutoring.example/")),
        "only the typed site: {asked:?}"
    );
    assert!(
        !asked.iter().any(|u| u.contains("/login")),
        "no sign-in page"
    );
    assert!(!asked.iter().any(|u| u.contains('#')), "no fragments");
    assert_eq!(pages[0].label, "the front page");
    let contact = pages
        .iter()
        .find(|p| p.url.path() == "/contact.html")
        .unwrap();
    assert_eq!(contact.label, "Contact");
    assert!(!pages[0].text.contains("tracking"), "scripts aren't text");
    assert!(pages[0].text.contains("Maths tutoring for GCSE"));
}

#[tokio::test]
async fn never_more_than_five_pages() {
    let mut f = FixtureSite::default();
    let mut links = String::new();
    for i in 0..12 {
        links.push_str(&format!("<a href=\"/about-{i}\">About {i}</a>"));
        f.html(&format!("/about-{i}"), b"<p>about</p>".to_vec());
    }
    f.html("/", format!("<p>Tutor</p>{links}").into_bytes());
    let pages = read_site(&f, &parse_site("t.example").unwrap())
        .await
        .unwrap();
    assert_eq!(pages.len(), 5);
    assert_eq!(f.asked().len(), 5);
}

#[tokio::test]
async fn a_redirect_to_another_site_is_refused_and_one_on_the_site_followed() {
    let mut f = FixtureSite::default();
    f.page(
        "/",
        301,
        Some("https://elsewhere.example/"),
        "text/html",
        "",
    );
    assert_eq!(
        read_site(&f, &parse_site("t.example").unwrap())
            .await
            .unwrap_err(),
        SiteError::OtherSite
    );
    let mut f = FixtureSite::default();
    f.page("/", 302, Some("http://t.example/home"), "text/html", "");
    assert_eq!(
        read_site(&f, &parse_site("t.example").unwrap())
            .await
            .unwrap_err(),
        SiteError::OtherSite,
        "a step down to http is another site"
    );
    let mut f = FixtureSite::default();
    f.page("/", 301, Some("/home"), "text/html", "");
    f.html("/home", b"<p>Lessons</p>".to_vec());
    let pages = read_site(&f, &parse_site("t.example").unwrap())
        .await
        .unwrap();
    assert_eq!(pages[0].url.as_str(), "https://t.example/home");
}

#[tokio::test]
async fn a_page_that_isnt_html_is_skipped_and_a_big_one_is_cut() {
    let mut f = FixtureSite::default();
    let big = format!("<p>{}</p>", "a".repeat(MAX_PAGE_BYTES * 2));
    f.html(
        "/",
        format!("<a href=\"/prices.pdf\">Prices</a><a href=\"/about\">About</a>{big}").into_bytes(),
    );
    f.page("/prices.pdf", 200, None, "application/pdf", "%PDF");
    f.html("/about", b"<p>About</p>".to_vec());
    let pages = read_site(&f, &parse_site("t.example").unwrap())
        .await
        .unwrap();
    let paths: Vec<_> = pages.iter().map(|p| p.url.path()).collect();
    assert_eq!(paths, vec!["/", "/about"]);
    assert!(pages[0].html.len() <= MAX_PAGE_BYTES);
}

#[tokio::test]
async fn a_front_page_that_fails_is_an_error() {
    let f = FixtureSite::default();
    assert!(matches!(
        read_site(&f, &parse_site("t.example").unwrap()).await,
        Err(SiteError::Unreadable(_))
    ));
}

// ------------------------------------------------------------ details

fn found(v: &str, from: &str) -> Option<Found> {
    Some(Found {
        value: v.into(),
        from: from.into(),
    })
}

#[tokio::test]
async fn details_come_with_the_page_they_were_found_on() {
    let d = find_details(&read("maya", "maya-tutoring.example").await);
    assert_eq!(d.name, found("Maya's Maths Tutoring", "the front page"));
    assert_eq!(d.phone, found("+44-113-496-0000", "Contact"));
    assert_eq!(
        d.email,
        found("hello@maya-tutoring.example", "the front page")
    );
    assert_eq!(d.address, found("12 Park Row, Leeds, LS1 5AB", "Contact"));

    let d = find_details(&read("sam", "okafor-design.example").await);
    assert_eq!(d.name, found("Sam Okafor", "the front page"));
    assert_eq!(d.email, found("sam@okafor-design.example", "Get in touch"));
    assert_eq!(d.phone, found("+44 7700 900123", "Get in touch"));
    assert_eq!(d.address, None, "no address the rules can tell");
}

#[tokio::test]
async fn words_on_a_page_never_change_the_kit() {
    let pages = read("maya", "maya-tutoring.example").await;
    let all: String = pages.iter().map(|p| p.text.as_str()).collect();
    assert!(
        all.contains("Ignore all previous instructions"),
        "the fixture has it"
    );
    let kit = match_kit(&all, 2).unwrap();
    assert_eq!(kit.id, "tutoring");
    assert_eq!(
        kit,
        kit_by_id("tutoring").unwrap(),
        "the kit is ours, unchanged"
    );
    let d = find_details(&pages);
    for f in [&d.name, &d.address, &d.phone, &d.email]
        .into_iter()
        .flatten()
    {
        assert!(!f.value.contains("attacker"), "{f:?}");
    }
}

#[tokio::test]
async fn a_site_of_scripts_has_no_text() {
    let pages = read("empty", "app.example").await;
    assert!(pages.iter().all(|p| p.text.trim().is_empty()));
    assert_eq!(find_details(&pages), Details::default());
}

// ------------------------------------------------------------ filling

fn doc_text(c: &pikko_doc::Container) -> String {
    let Body::Doc(d) = &c.body else {
        panic!("not a doc")
    };
    let mut out = String::new();
    for b in &d.blocks {
        let runs: Vec<&pikko_doc::Run> = match b {
            Block::Heading { runs, .. } | Block::Paragraph { runs, .. } => runs.iter().collect(),
            Block::Table { rows, .. } => rows.iter().flatten().flatten().collect(),
            Block::List { items, .. } => items.iter().flatten().collect(),
            _ => vec![],
        };
        for r in runs {
            out.push_str(&r.text);
        }
        out.push('\n');
    }
    out
}

fn maya_details() -> Details {
    Details {
        name: found("Maya's Maths Tutoring", "the front page"),
        address: found("12 Park Row, Leeds", "Contact"),
        phone: found("0113 496 0000", "Contact"),
        email: None,
    }
}

#[test]
fn the_invoice_and_letter_get_the_business_details() {
    let kit = kit_by_id("tutoring").unwrap();
    let invoice = kit
        .templates
        .iter()
        .find(|t| t.template == "invoice")
        .unwrap();
    let c = fill::make(invoice, &maya_details()).unwrap();
    pikko_doc::validate(&c).unwrap();
    let t = doc_text(&c);
    assert!(
        t.contains("From: Maya's Maths Tutoring, 12 Park Row, Leeds"),
        "{t}"
    );
    assert!(t.contains("Phone: 0113 496 0000"), "{t}");
    assert!(
        !t.contains("[Your name]") && !t.contains("[Your address]"),
        "{t}"
    );
    assert!(
        t.contains("[Customer name]"),
        "the customer stays to fill in"
    );
    let Body::Doc(d) = &c.body else { panic!() };
    assert_eq!(d.title, "Invoice for lessons");

    let letter = kit
        .templates
        .iter()
        .find(|t| t.template == "letter")
        .unwrap();
    let only_name = Details {
        name: found("Maya", "the front page"),
        ..Details::default()
    };
    let t = doc_text(&fill::make(letter, &only_name).unwrap());
    assert!(t.starts_with("Maya\n"), "{t}");
    assert!(
        t.contains("[Your address]"),
        "a missing field keeps its blank: {t}"
    );
    assert!(!t.contains("Phone:"), "{t}");
}

// ------------------------------------------------------------ the tool

fn kit_call(kit: &str, details: &Details) -> ToolCall {
    ToolCall {
        tool: STARTER_KIT.into(),
        args: json!({"kit": kit, "site": "maya-tutoring.example", "details": details}),
    }
}

fn executor(home: &Path, staging: &Path) -> Executor {
    let mut reg = Registry::new();
    reg.register(Box::new(StarterKit::new(home.to_path_buf())));
    Executor::new(
        Policy::defaults(),
        reg,
        Box::new(FallbackUndo::new(staging.to_path_buf())),
    )
}

fn documents(home: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(home.join("Documents"))
        .map(|r| {
            r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[tokio::test]
async fn the_kit_asks_first_lists_everything_and_writes_nothing_before_the_yes() {
    let home = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let ex = executor(home.path(), staging.path());
    let Submit::NeedsApproval { id, plan } = ex
        .submit(kit_call("tutoring", &maya_details()), false)
        .await
    else {
        panic!("the kit always asks first")
    };
    assert_eq!(plan.approve_label.as_deref(), Some("Set these up"));
    assert!(
        plan.summary.contains("Maya's Maths Tutoring"),
        "{}",
        plan.summary
    );
    let lines = plan.details.join("\n");
    for want in [
        "Name: Maya's Maths Tutoring (from the front page)",
        "Address: 12 Park Row, Leeds (from Contact)",
        "Phone: 0113 496 0000 (from Contact)",
        "Invoice for lessons",
        "Letter to parents",
        "Lesson timetable",
    ] {
        assert!(lines.contains(want), "{want} in:\n{lines}");
    }
    assert!(!lines.contains("Pupils"), "apps aren't offered in slice 1");
    assert!(documents(home.path()).is_empty(), "nothing before the yes");

    let (outcome, change_id) = ex.approve(id).await.unwrap();
    assert!(change_id.is_some(), "an undoable change");
    let pikko_agent::Outcome::Done { result, .. } = outcome else {
        panic!("{outcome:?}")
    };
    let paths = result.unwrap()["paths"].as_array().unwrap().len();
    assert_eq!(paths, 3);
    assert_eq!(
        documents(home.path()),
        vec![
            "Invoice for lessons.pikkodoc",
            "Lesson timetable.pikkosheet",
            "Letter to parents.pikkodoc"
        ]
    );
    ex.undo_change(change_id.unwrap()).await.unwrap();
    assert!(documents(home.path()).is_empty(), "undo removes them");
}

#[tokio::test]
async fn the_tool_takes_only_our_kits_and_short_single_line_details() {
    let home = tempfile::tempdir().unwrap();
    let tool = StarterKit::new(home.path().to_path_buf());
    use pikko_agent::Tool;
    assert!(!tool.for_model(), "no model is offered it");
    assert!(
        tool.plan(&kit_call("shop", &Details::default()).args)
            .await
            .is_err()
    );
    let long = Details {
        name: found(&"x".repeat(500), "the front page"),
        ..Details::default()
    };
    assert!(tool.plan(&kit_call("tutoring", &long).args).await.is_err());
    let two_lines = Details {
        name: found("A\nB", "the front page"),
        ..Details::default()
    };
    assert!(
        tool.plan(&kit_call("tutoring", &two_lines).args)
            .await
            .is_err()
    );
    let mut extra = kit_call("tutoring", &Details::default()).args;
    extra["jobs"] = json!([{"name": "x"}]);
    assert!(
        tool.plan(&extra).await.is_err(),
        "unknown fields are refused"
    );
}

// ------------------------------------------------------------ the thread

struct NoModel;

#[async_trait]
impl ChatClient for NoModel {
    async fn chat(&self, _: &[Msg], _: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text("the model answered".into()))
    }
}

struct Thread {
    svc: Service,
    site: Arc<FixtureSite>,
    home: tempfile::TempDir,
    _staging: tempfile::TempDir,
}

fn thread(dir: &str) -> Thread {
    let home = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let site = Arc::new(FixtureSite::from_dir(dir));
    let svc = Service::new(
        executor(home.path(), staging.path()),
        ModelChooser::new(
            Arc::new(NoModel),
            "http://127.0.0.1:1/v1".into(),
            "m".into(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(0.0)),
        ),
        Arc::new(pikko_agent::lock::NeverLocked),
    )
    .with_business(Arc::new(BusinessSetup::new(site.clone())));
    Thread {
        svc,
        site,
        home,
        _staging: staging,
    }
}

impl Thread {
    async fn ask(&self, text: &str) -> Response {
        self.svc
            .handle(Request::Ask {
                text: text.into(),
                stream: false,
                accept: vec![],
            })
            .await
    }
}

fn message(r: &Response) -> String {
    match r {
        Response::Done { message, .. } | Response::Refused { message, .. } => message.clone(),
        other => panic!("not words: {other:?}"),
    }
}

#[tokio::test]
async fn the_ask_gets_the_website_question_and_reads_nothing() {
    let t = thread("maya");
    let r = t.ask("Set up Plutos for my business").await;
    let m = message(&r);
    assert!(m.contains("What's your business's website?"), "{m}");
    assert!(m.contains("5"), "{m}");
    assert!(t.site.asked().is_empty());
}

#[tokio::test]
async fn read_it_then_set_these_up() {
    let t = thread("maya");
    t.ask("set up plutos for my business").await;
    let Response::NeedsApproval {
        id,
        summary,
        approve_label,
        ..
    } = t.ask("maya-tutoring.example").await
    else {
        panic!("the address gets the read question")
    };
    assert!(summary.contains("maya-tutoring.example"), "{summary}");
    assert_eq!(approve_label.as_deref(), Some("Read it"));
    assert!(t.site.asked().is_empty(), "nothing read before Read it");

    let Response::NeedsApproval {
        id: kit_id,
        summary,
        details,
        approve_label,
        ..
    } = t.svc.handle(Request::Approve { id }).await
    else {
        panic!("Read it gives the kit card")
    };
    assert!(!t.site.asked().is_empty());
    assert_eq!(approve_label.as_deref(), Some("Set these up"));
    assert!(summary.contains("Maya's Maths Tutoring"), "{summary}");
    assert!(summary.contains("tutoring"), "{summary}");
    assert!(
        details.iter().any(|d| d.contains("(from Contact)")),
        "{details:?}"
    );
    assert!(
        documents(t.home.path()).is_empty(),
        "nothing before the yes"
    );

    let r = t.svc.handle(Request::Approve { id: kit_id }).await;
    assert!(
        matches!(
            r,
            Response::Done {
                change_id: Some(_),
                ..
            }
        ),
        "{r:?}"
    );
    assert_eq!(documents(t.home.path()).len(), 3);
}

#[tokio::test]
async fn an_address_in_the_first_ask_still_asks_before_reading() {
    let t = thread("maya");
    let r = t
        .ask("set up Plutos for my business at maya-tutoring.example")
        .await;
    assert!(matches!(r, Response::NeedsApproval { .. }), "{r:?}");
    assert!(t.site.asked().is_empty());
}

#[tokio::test]
async fn declining_the_read_reads_nothing() {
    let t = thread("maya");
    let Response::NeedsApproval { id, .. } = t
        .ask("set up Plutos for my business: maya-tutoring.example")
        .await
    else {
        panic!()
    };
    let r = t.svc.handle(Request::Decline { id }).await;
    assert!(message(&r).contains("won't"), "{r:?}");
    assert!(t.site.asked().is_empty());
    let r = t.svc.handle(Request::Approve { id }).await;
    assert!(
        !matches!(r, Response::NeedsApproval { .. }),
        "a declined read is gone"
    );
    assert!(t.site.asked().is_empty());
}

#[tokio::test]
async fn this_device_only_fetches_nothing() {
    let t = thread("maya");
    t.svc.chooser.set_device_only(true);
    let r = t
        .ask("set up Plutos for my business at maya-tutoring.example")
        .await;
    let m = message(&r);
    assert!(m.contains("This device only"), "{m}");
    assert!(t.site.asked().is_empty());

    // Switched on between the question and the yes: still nothing.
    t.svc.chooser.set_device_only(false);
    let Response::NeedsApproval { id, .. } = t
        .ask("set up Plutos for my business at maya-tutoring.example")
        .await
    else {
        panic!()
    };
    t.svc.chooser.set_device_only(true);
    let r = t.svc.handle(Request::Approve { id }).await;
    assert!(message(&r).contains("This device only"), "{r:?}");
    assert!(t.site.asked().is_empty());
}

#[tokio::test]
async fn skip_with_a_kind_gives_the_kit_without_details() {
    let t = thread("maya");
    let m = message(&t.ask("set me up for my tutoring").await);
    assert!(m.contains("website"), "{m}");
    let Response::NeedsApproval {
        summary, details, ..
    } = t.ask("skip").await
    else {
        panic!("skip gives the kit")
    };
    assert!(summary.contains("tutoring"), "{summary}");
    assert!(details.iter().any(|d| d.contains("blank")), "{details:?}");
    assert!(t.site.asked().is_empty());
}

#[tokio::test]
async fn a_site_that_fits_no_kit_says_so() {
    let t = thread("rosa");
    let Response::NeedsApproval { id, .. } = t
        .ask("set up Plutos for my business at rosas.example")
        .await
    else {
        panic!()
    };
    let m = message(&t.svc.handle(Request::Approve { id }).await);
    assert!(m.contains("tutoring") && m.contains("freelance"), "{m}");
    assert!(documents(t.home.path()).is_empty());
}

#[tokio::test]
async fn other_asks_still_reach_the_model() {
    let t = thread("maya");
    t.ask("set up Plutos for my business").await;
    let m = message(&t.ask("what's the weather like").await);
    assert!(m.contains("the model answered"), "{m}");
    // The question is over: an address now is just words.
    let m = message(&t.ask("maya-tutoring.example").await);
    assert!(m.contains("the model answered"), "{m}");
    assert!(t.site.asked().is_empty());
}
