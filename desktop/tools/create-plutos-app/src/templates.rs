//! The files of a new app. Each text has @WORDS@ that [`fill`] replaces with
//! the app's names.

use std::path::PathBuf;

use crate::{Kind, Names};

/// Every file, by its path in the app's folder.
pub fn files(n: &Names, kind: &Kind) -> Vec<(PathBuf, String)> {
    let backend = matches!(kind, Kind::BuiltIn { backend: true });
    let outside = matches!(kind, Kind::Outside { .. });
    let css = format!("ui/{}.css", n.command);
    let mut out: Vec<(String, String)> = vec![
        ("app.toml".into(), manifest(n, backend)),
        ("icon.svg".into(), ICON.into()),
        ("ui/items.ts".into(), fill(ITEMS_TS, n)),
        (css, fill(CSS, n)),
    ];
    if backend {
        out.push(("backend/Cargo.toml".into(), fill(BACKEND_TOML, n)));
        out.push(("backend/src/lib.rs".into(), fill(BACKEND_LIB, n)));
        out.push(("backend/tests/calls.rs".into(), fill(BACKEND_TESTS, n)));
        out.push(("ui/index.tsx".into(), fill(PAGE_WITH_BACKEND, n)));
        out.push((
            format!("tests/{}.spec.ts", n.command),
            fill(SPEC_WITH_BACKEND, n),
        ));
    } else {
        out.push(("ui/index.tsx".into(), fill(PAGE_ONLY, n)));
        if outside {
            out.push(("tests/items.spec.ts".into(), fill(SPEC_OUTSIDE, n)));
            out.push(("README.md".into(), fill(README_OUTSIDE, n)));
        } else {
            out.push((
                format!("tests/{}.spec.ts", n.command),
                fill(SPEC_PAGE_ONLY, n),
            ));
        }
    }
    out.into_iter()
        .map(|(path, text)| (PathBuf::from(path), text))
        .collect()
}

/// `text` with the app's names in it.
fn fill(text: &str, n: &Names) -> String {
    text.replace("@COMMAND@", &n.command)
        .replace("@NS@", &n.ns)
        .replace("@PASCAL@", &n.pascal)
        .replace("@TITLE@", &n.title)
        .replace("@TITLE_TOML@", &toml_string(&n.title))
        .replace(
            "@DESCRIPTION_TOML@",
            &toml_string(&format!(
                "The backend of {} (desktop/apps/{}): it keeps the list",
                n.title, n.command
            )),
        )
        .replace("@ID@", &n.id)
        .replace("@PACKAGE@", &n.package)
        .replace("@LIB@", &n.lib)
}

/// `text` as a TOML string, quoted and escaped.
fn toml_string(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

fn manifest(n: &Names, backend: bool) -> String {
    let owns = if backend {
        format!("[\"{}\"]", n.ns)
    } else {
        "[]".to_string()
    };
    fill(
        &format!(
            "\
# The manifest: who the app is and how it starts (desktop/apps/README.md).
id = \"@ID@\"
name = @TITLE_TOML@
command = \"@COMMAND@\"
comment = \"A short list: type a line, then add it\"
window = {{ width = 480, height = 560 }}
categories = [\"Utility\"]
owns = {owns}
"
        ),
        n,
    )
}

const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" viewBox="0 0 64 64">
  <rect x="2" y="2" width="60" height="60" rx="18" fill="#1F4FC4"/>
  <circle cx="20" cy="22" r="3" fill="#FFFFFF"/>
  <rect x="27" y="20" width="20" height="4" rx="2" fill="#FFFFFF"/>
  <circle cx="20" cy="32" r="3" fill="#FFFFFF"/>
  <rect x="27" y="30" width="20" height="4" rx="2" fill="#FFFFFF"/>
  <circle cx="20" cy="42" r="3" fill="#8FB0FF"/>
  <rect x="27" y="40" width="14" height="4" rx="2" fill="#8FB0FF"/>
</svg>
"##;

const ITEMS_TS: &str = r#"// What one line of the list may be, the same rule as the backend's.

/** The longest item, in characters. */
export const MAX_ITEM_CHARS = 200;

/** What the person typed, as one item: trimmed; null when it is empty or too long. */
export function cleanItem(text: string): string | null {
  const item = text.trim();
  return item.length === 0 || [...item].length > MAX_ITEM_CHARS ? null : item;
}
"#;

const CSS: &str = r#"/* @TITLE@: a white window (startApp's look "light"). The colours and type
   are the design tokens of @plutos/app; all type is in rem through them, so
   the text scale applies. */

.list-app {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 20px 24px;
  display: flex;
  flex-direction: column;
  gap: 16px;
  color: var(--ink);
  font-family: var(--font-ui);
  font-size: var(--fs-body);
  line-height: var(--lh-body);
}

.list-app form {
  display: flex;
  align-items: center;
  gap: 8px;
}

.list-app input {
  flex: 1;
  min-width: 0;
  font: inherit;
  padding: 6px 10px;
  border: 1px solid var(--hairline);
  border-radius: 8px;
}

.list-app ul {
  margin: 0;
  padding-left: 20px;
}

.list-app .note {
  margin: 0;
  color: var(--quiet);
}

.list-app .error {
  margin: 0;
  color: var(--needs-you);
}
"#;

const BACKEND_TOML: &str = r#"[package]
name = "@PACKAGE@"
description = @DESCRIPTION_TOML@
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true
publish = false

[features]
# The registry turns it on for the app host. Anything that needs GLib goes
# behind it, so that the tests run anywhere without it.
host = []

[dependencies]
plutos-app = { path = "../../../../core/plutos-app" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
ts-rs = { version = "~12.0", features = ["no-serde-warnings"] }
"#;

const BACKEND_LIB: &str = r#"//! @TITLE@'s backend: it keeps a short list for the page. The page asks with
//! [`@PASCAL@Call`]; the host hands each call here, decoded in its exact
//! shape and checked first (`plutos_app::App`).
//!
//! The types are written into `../ui/gen/` as TypeScript when the tests run
//! (`#[ts(export)]`), and the page imports them from there.

use std::cell::RefCell;

use plutos_app::{App, AppCtx, Call};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// The most items the list keeps.
pub const MAX_ITEMS: usize = 100;
/// The longest item, in characters (the page's `MAX_ITEM_CHARS` too).
pub const MAX_ITEM_CHARS: usize = 200;

/// What @TITLE@'s page may ask. Each call's name starts with the app's
/// namespace, `@NS@`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum @PASCAL@Call {
    /// The list, oldest first (a [`@PASCAL@List`]).
    @PASCAL@List,
    /// Adds one item at the end; replies with the list.
    @PASCAL@Add { text: String },
}

impl Call for @PASCAL@Call {
    fn namespace(&self) -> &'static str {
        "@NS@"
    }

    fn check(&self) -> Result<(), String> {
        match self {
            @PASCAL@Call::@PASCAL@Add { text }
                if text.trim().is_empty() || text.chars().count() > MAX_ITEM_CHARS =>
            {
                Err(format!("an item is 1 to {MAX_ITEM_CHARS} characters"))
            }
            _ => Ok(()),
        }
    }
}

/// The reply to every call: the whole list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct @PASCAL@List {
    pub items: Vec<String>,
}

/// The app: one per process, shared by its windows.
#[derive(Default)]
pub struct @PASCAL@ {
    items: RefCell<Vec<String>>,
}

impl App for @PASCAL@ {
    type Call = @PASCAL@Call;

    async fn handle(&self, call: @PASCAL@Call, _ctx: &AppCtx) -> Result<Value, String> {
        if let @PASCAL@Call::@PASCAL@Add { text } = call {
            let mut items = self.items.borrow_mut();
            if items.len() >= MAX_ITEMS {
                return Err(format!("The list is full: it keeps {MAX_ITEMS} items."));
            }
            items.push(text.trim().to_string());
        }
        let list = @PASCAL@List {
            items: self.items.borrow().clone(),
        };
        serde_json::to_value(list).map_err(|e| e.to_string())
    }
}

/// The app as the host makes it: the generated registry calls this.
pub fn new() -> @PASCAL@ {
    @PASCAL@::default()
}
"#;

const BACKEND_TESTS: &str = r###"//! @TITLE@'s calls on the host's path, without a window: routed, decoded
//! only in their exact shape, then answered by the app.

use @LIB@::{@PASCAL@Call, MAX_ITEMS, new};
use plutos_app::testing::{Harness, call_rule_problems};
use serde_json::json;

const OWNS: &[&str] = &["@NS@"];

#[test]
fn it_keeps_the_list() {
    let h = Harness::new(new(), OWNS);
    assert_eq!(
        h.call(r##"{"id":1,"body":{"call":"@NS@_list"}}"##),
        json!({ "id": 1, "ok": { "items": [] }, "err": null })
    );
    assert_eq!(
        h.call(r##"{"id":2,"body":{"call":"@NS@_add","args":{"text":" Milk "}}}"##),
        json!({ "id": 2, "ok": { "items": ["Milk"] }, "err": null })
    );
    assert_eq!(
        h.call(r##"{"id":3,"body":{"call":"@NS@_list"}}"##)["ok"],
        json!({ "items": ["Milk"] })
    );
}

#[test]
fn a_full_list_says_so() {
    let h = Harness::new(new(), OWNS);
    for i in 0..MAX_ITEMS {
        let raw = format!(r##"{{"id":1,"body":{{"call":"@NS@_add","args":{{"text":"{i}"}}}}}}"##);
        assert_eq!(h.call(&raw)["err"], json!(null));
    }
    let raw = r##"{"id":2,"body":{"call":"@NS@_add","args":{"text":"one more"}}}"##;
    assert_eq!(
        h.call(raw)["err"],
        json!(format!("The list is full: it keeps {MAX_ITEMS} items."))
    );
}

#[test]
fn it_answers_only_its_own_calls_in_their_exact_shape() {
    let h = Harness::new(new(), OWNS);
    let not_understood = json!("I didn't understand that request.");
    for raw in [
        r##"{"id":4,"body":{"call":"@NS@_add","args":{"text":"  "}}}"##,
        r##"{"id":4,"body":{"call":"@NS@_add","args":{"text":"Milk","more":1}}}"##,
        r##"{"id":4,"body":{"call":"@NS@_list","args":{}}}"##,
        r##"{"id":4,"body":{"call":"@NS@_nothing"}}"##,
    ] {
        assert_eq!(h.call(raw)["err"], not_understood, "{raw}");
    }
    // Other apps' calls, and the assistant's, never reach it.
    for raw in [
        r##"{"id":5,"body":{"call":"notes_list"}}"##,
        r##"{"id":6,"body":{"call":"agent_ask","args":{"text":"hi"}}}"##,
    ] {
        assert_eq!(h.call(raw)["err"], json!("This app can't do that."), "{raw}");
    }
}

#[test]
fn its_calls_keep_the_rules() {
    assert_eq!(call_rule_problems::<@PASCAL@Call>(), Vec::<String>::new());
}
"###;

const PAGE_WITH_BACKEND: &str = r#"// @TITLE@: a short list. Type a line, then Add; the backend
// (../backend/src/lib.rs) keeps the list.
//
// Every control has a name a person can read (the field's label, the
// button's words), which is also how an assistant finds them: the page
// publishes its tree over PAP by itself.
import { useEffect, useState } from "preact/hooks";
import type { @PASCAL@Call } from "./gen/@PASCAL@Call";
import type { @PASCAL@List } from "./gen/@PASCAL@List";
import { call } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { startApp } from "@plutos/app";
import { MAX_ITEM_CHARS, cleanItem } from "./items";
import "./@COMMAND@.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function @PASCAL@() {
  const [items, setItems] = useState<string[] | null>(null);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);

  /** Asks the backend; true when it answered. */
  const ask = async (c: @PASCAL@Call): Promise<boolean> => {
    try {
      const list = (await call<@PASCAL@Call>(c)) as @PASCAL@List;
      setItems(list.items);
      setError(null);
      return true;
    } catch (e) {
      setError(words(e));
      return false;
    }
  };

  useEffect(() => {
    void ask({ call: "@NS@_list" });
  }, []);

  const add = async (e: Event) => {
    e.preventDefault();
    const item = cleanItem(text);
    if (item === null) return;
    if (await ask({ call: "@NS@_add", args: { text: item } })) setText("");
  };

  return (
    <main class="list-app">
      <form onSubmit={(e) => void add(e)}>
        <label for="new-item">New item</label>
        <input
          id="new-item"
          value={text}
          maxLength={MAX_ITEM_CHARS}
          onInput={(e) => setText(e.currentTarget.value)}
        />
        <Button primary submit>
          Add
        </Button>
      </form>
      {error !== null ? (
        <p class="error" role="alert">
          {error}
        </p>
      ) : null}
      {items === null ? null : items.length === 0 ? (
        <p class="note">Nothing on the list yet.</p>
      ) : (
        <ul aria-label="Items">
          {items.map((item, i) => (
            <li key={i}>{item}</li>
          ))}
        </ul>
      )}
    </main>
  );
}

startApp(() => <@PASCAL@ />, { look: "light" });
"#;

const PAGE_ONLY: &str = r#"// @TITLE@: a short list. Type a line, then Add. It is page-only: the list
// lives in the page, and the host answers only its App and PAP calls.
//
// Every control has a name a person can read (the field's label, the
// button's words), which is also how an assistant finds them: the page
// publishes its tree over PAP by itself.
import { useState } from "preact/hooks";
import { Button } from "@plutos/app/components/Button";
import { startApp } from "@plutos/app";
import { MAX_ITEM_CHARS, cleanItem } from "./items";
import "./@COMMAND@.css";

function @PASCAL@() {
  const [items, setItems] = useState<string[]>([]);
  const [text, setText] = useState("");

  const add = (e: Event) => {
    e.preventDefault();
    const item = cleanItem(text);
    if (item === null) return;
    setItems([...items, item]);
    setText("");
  };

  return (
    <main class="list-app">
      <form onSubmit={add}>
        <label for="new-item">New item</label>
        <input
          id="new-item"
          value={text}
          maxLength={MAX_ITEM_CHARS}
          onInput={(e) => setText(e.currentTarget.value)}
        />
        <Button primary submit>
          Add
        </Button>
      </form>
      {items.length === 0 ? (
        <p class="note">Nothing on the list yet.</p>
      ) : (
        <ul aria-label="Items">
          {items.map((item, i) => (
            <li key={i}>{item}</li>
          ))}
        </ul>
      )}
    </main>
  );
}

startApp(() => <@PASCAL@ />, { look: "light" });
"#;

const SPEC_WITH_BACKEND: &str = r#"// @TITLE@'s page. The host's answers are canned (mountApp's replies); the
// backend has its own tests (../backend/tests).
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, mountApp } from "../../../ui/tests/harness";

const open = (page: Page) =>
  mountApp(page, "@COMMAND@", {
    replies: { @NS@_list: { items: ["Milk"] }, @NS@_add: { items: ["Milk", "Bread"] } },
  });

test("it shows the list and adds to it", async ({ page }) => {
  await open(page);
  const items = page.getByRole("list", { name: "Items" }).getByRole("listitem");
  await expect(items).toHaveText(["Milk"]);
  await page.getByRole("textbox", { name: "New item" }).fill("  Bread ");
  await page.getByRole("button", { name: "Add" }).click();
  await expect(items).toHaveText(["Milk", "Bread"]);
  await expect(page.getByRole("textbox", { name: "New item" })).toHaveValue("");
  const adds = (await appCalls(page)).filter((c) => c.call === "@NS@_add");
  expect(adds).toEqual([{ call: "@NS@_add", args: { text: "Bread" } }]);
});

test("an empty line isn't sent", async ({ page }) => {
  await open(page);
  await page.getByRole("textbox", { name: "New item" }).fill("   ");
  await page.getByRole("button", { name: "Add" }).click();
  await expect(page.getByRole("list", { name: "Items" }).getByRole("listitem")).toHaveText(["Milk"]);
  expect((await appCalls(page)).some((c) => c.call === "@NS@_add")).toBe(false);
});

test("the backend's refusal is shown", async ({ page }) => {
  await mountApp(page, "@COMMAND@", {
    replies: { @NS@_list: { items: [] }, @NS@_add: { err: "The list is full: it keeps 100 items." } },
  });
  await expect(page.getByText("Nothing on the list yet.")).toBeVisible();
  await page.getByRole("textbox", { name: "New item" }).fill("Bread");
  await page.getByRole("button", { name: "Add" }).click();
  await expect(page.getByRole("alert")).toHaveText("The list is full: it keeps 100 items.");
});

test("no accessibility problems", async ({ page }) => {
  await open(page);
  await expect(page.getByRole("listitem")).toHaveText(["Milk"]);
  const results = await new AxeBuilder({ page }).analyze();
  expect(results.violations).toEqual([]);
});
"#;

const SPEC_PAGE_ONLY: &str = r#"// @TITLE@'s page. It is page-only: nothing is asked of a backend.
import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { mountApp } from "../../../ui/tests/harness";

test("it adds to the list", async ({ page }) => {
  await mountApp(page, "@COMMAND@");
  await expect(page.getByText("Nothing on the list yet.")).toBeVisible();
  const field = page.getByRole("textbox", { name: "New item" });
  await field.fill("  Milk ");
  await page.getByRole("button", { name: "Add" }).click();
  await field.fill("   ");
  await page.getByRole("button", { name: "Add" }).click();
  await expect(page.getByRole("list", { name: "Items" }).getByRole("listitem")).toHaveText(["Milk"]);
});

test("no accessibility problems", async ({ page }) => {
  await mountApp(page, "@COMMAND@");
  await expect(page.getByRole("textbox", { name: "New item" })).toBeVisible();
  const results = await new AxeBuilder({ page }).analyze();
  expect(results.violations).toEqual([]);
});
"#;

const SPEC_OUTSIDE: &str = r#"// The list's rule for one line (../ui/items.ts). Run with Playwright's test
// runner: npx playwright test
import { expect, test } from "@playwright/test";
import { MAX_ITEM_CHARS, cleanItem } from "../ui/items";

test("a line is trimmed", () => {
  expect(cleanItem("  Milk ")).toBe("Milk");
});

test("an empty line, or one too long, is no item", () => {
  expect(cleanItem("   ")).toBeNull();
  expect(cleanItem("a".repeat(MAX_ITEM_CHARS))).toBe("a".repeat(MAX_ITEM_CHARS));
  expect(cleanItem("a".repeat(MAX_ITEM_CHARS + 1))).toBeNull();
});
"#;

const README_OUTSIDE: &str = r#"# @TITLE@

A Plutos app that isn't built in: a page, with no backend. It keeps a short
list: type a line, then Add.

- `app.toml`: who the app is (`@ID@`) and its window. It owns no namespace:
  the host answers its App and PAP calls only.
- `ui/`: the page, written with `@plutos/app`.
- `tests/`: a test of the page's own rule, for Playwright's test runner.
- `icon.svg`: its icon.

An app that isn't built in never gets built-in rights. The first time an
assistant wants to use it, Plutos asks the person.

## Not ready yet

This folder is the layout outside apps will have. Two parts are still to come:

- the host can't run an app from a folder of its own yet (the planned
  `pikko-app dev <folder>` and `pikko-app install <folder>`);
- the `@plutos/app` package isn't on npm yet.
"#;
