// A change made while a save runs (its dialog, or its write) is either in the
// file or still unsaved: it never shows as saved when it isn't. The host is
// src/lib/mock-appbridge.ts; the real one is Rust (apps/office).
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp, fileCommand } from "./harness";

const BOOK = { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] };
const DECK_URL = "/__fixture/deck.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const DECK = { format_version: 1, title: "", theme: "Pikko", slides: [{ layout: "Title", title: [run("Hello")], body: [], right: [], image: null, notes: "" }] };
const cell = (row: number, input: string) => ({ sheet: 0, row, col: 0, shown: input, input, fmt: "general", bold: false, kind: "text" });

const replies = {
  office_recent: { files: [] },
  docs_new: { name: "Untitled", saved: false },
  docs_save_as: { name: "Plan.pikkodoc" },
  docs_save_begin: { upload: 1 },
  docs_save_end: { name: "Plan.pikkodoc", saved: true },
  sheets_current: { open: false },
  sheets_new: BOOK,
  sheets_set_cell: { cells: [cell(0, "5")] },
  sheets_save_as: { name: "Marks.pikkosheet" },
  sheets_save: { name: "Marks.pikkosheet", saved: true, dirty: false },
  slides_new: { name: "Untitled", saved: false, body_url: DECK_URL },
  slides_save_as: { name: "Talk.pikkoslides" },
  slides_save_begin: { upload: 1 },
  slides_save_end: { name: "Talk.pikkoslides", saved: true },
};

async function mount(page: Page, kind: "document" | "spreadsheet" | "presentation", extra: Record<string, unknown> = {}) {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", { replies: { ...replies, ...extra } });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: `New ${kind}`, exact: true }).click();
  if (kind === "spreadsheet") {
    // A workbook takes no keys until it is open.
    await expect.poll(() => count(page, "sheets_new")).toBe(1);
    await expect(sheets(page).getByText("Opening…")).toHaveCount(0);
  }
}

type Held = Window & { __letGo?: () => void };

/** The next answer to `call` waits for `letGo` (the host has done it). */
async function hold(page: Page, call: string) {
  await page.evaluate((name) => {
    const w = window as unknown as { webkit: { messageHandlers: { pikko: { postMessage(m: string): Promise<unknown> } } } };
    const pikko = w.webkit.messageHandlers.pikko;
    const send = pikko.postMessage.bind(pikko);
    pikko.postMessage = async (m) => {
      const answer = await send(m);
      if ((JSON.parse(m) as { body: { call: string } }).body.call === name) {
        pikko.postMessage = send;
        await new Promise<void>((ok) => ((window as Held).__letGo = ok));
      }
      return answer;
    };
  }, call);
}

/** Waits until the held call was made. */
const held = (page: Page) => page.waitForFunction(() => (window as Held).__letGo !== undefined);
const letGo = (page: Page) =>
  page.evaluate(() => {
    const w = window as Held;
    w.__letGo!();
    delete w.__letGo;
  });

const count = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call).length;
/** What the last save sent up. */
const sent = async (page: Page, chunk: "slides_save_chunk" | "docs_save_chunk") => {
  const all = (await appCalls(page)).flatMap((c) => (c.call === chunk ? [c.args.text] : []));
  return all.at(-1) ?? "";
};
const tab = (page: Page, name: string) => page.getByRole("tab", { name, exact: true });

const slides = (page: Page) => page.frameLocator('iframe[title^="Presentation"]');
const sheets = (page: Page) => page.frameLocator('iframe[title^="Spreadsheet"]');
const docs = (page: Page) => page.frameLocator('iframe[title^="Document"]');
const title = (page: Page) => slides(page).getByLabel("Title", { exact: true });
const saveDeck = (page: Page) => slides(page).getByRole("button", { name: "Save", exact: true }).click();

test("Slides: a change made while the Save As dialog is open is in the file", async ({ page }) => {
  await mount(page, "presentation");
  await title(page).fill("One");
  await hold(page, "slides_save_as");
  await saveDeck(page);
  await held(page);
  await title(page).fill("Two");
  await letGo(page);
  await expect(slides(page).getByText("Saved.")).toBeVisible();
  expect(await sent(page, "slides_save_chunk")).toContain('"Two"');
  await expect(tab(page, "Talk")).toBeVisible();
});

test("Slides: a change made while the deck is written is still unsaved", async ({ page }) => {
  await mount(page, "presentation");
  await title(page).fill("One");
  await hold(page, "slides_save_end");
  await saveDeck(page);
  await held(page);
  await title(page).fill("Two");
  await letGo(page);
  await expect(slides(page).getByText("Saved.")).toBeVisible();
  expect(await sent(page, "slides_save_chunk")).toContain('"One"');
  await expect(tab(page, "Talk (not saved)")).toBeVisible();
  await saveDeck(page);
  await expect(tab(page, "Talk")).toBeVisible();
  expect(await sent(page, "slides_save_chunk")).toContain('"Two"');
});

test("Slides: an undo made while the deck is written is still unsaved", async ({ page }) => {
  await mount(page, "presentation");
  await slides(page).getByRole("button", { name: "Add slide" }).click();
  await expect(slides(page).locator(".sorter-item")).toHaveCount(2);
  await hold(page, "slides_save_end");
  await saveDeck(page);
  await held(page);
  await slides(page).getByRole("button", { name: "Present", exact: true }).focus();
  await page.keyboard.press("Control+z");
  await expect(slides(page).locator(".sorter-item")).toHaveCount(1);
  await letGo(page);
  await expect(slides(page).getByText("Saved.")).toBeVisible();
  await expect(tab(page, "Talk (not saved)")).toBeVisible();
});

test("Slides: one save at a time, so an older deck never lands last", async ({ page }) => {
  await mount(page, "presentation");
  await title(page).fill("One");
  await hold(page, "slides_save_end");
  await saveDeck(page);
  await held(page);
  await title(page).fill("Two");
  await page.keyboard.press("Control+s");
  await page.waitForTimeout(300);
  expect(await count(page, "slides_save_begin")).toBe(1);
  await letGo(page);
  await expect(tab(page, "Talk (not saved)")).toBeVisible();
});

test("Slides: New asks again when the deck changed while it was saved", async ({ page }) => {
  await mount(page, "presentation");
  await title(page).fill("One");
  await fileCommand(slides(page), "New");
  const ask = slides(page).getByRole("alertdialog", { name: "Unsaved changes" });
  await hold(page, "slides_save_end");
  await ask.getByRole("button", { name: "Save", exact: true }).click();
  await held(page);
  await title(page).fill("Two");
  await letGo(page);
  await expect(ask).toBeVisible();
  await expect(title(page)).toHaveValue("Two");
  expect(await count(page, "slides_new")).toBe(1);
});

/** Types `text` in the cell that is selected, and moves down. */
async function type(page: Page, text: string) {
  await sheets(page).getByRole("grid").focus();
  await page.keyboard.type(text);
  await page.keyboard.press("Enter");
}

test("Sheets: a change made while the workbook is written is still unsaved", async ({ page }) => {
  await mount(page, "spreadsheet");
  await type(page, "5");
  await expect(tab(page, "Untitled (not saved)")).toBeVisible();
  await hold(page, "sheets_save");
  await sheets(page).getByRole("button", { name: "Save", exact: true }).click();
  await held(page);
  await type(page, "6");
  await expect.poll(() => count(page, "sheets_set_cell")).toBe(2);
  await letGo(page);
  await expect(sheets(page).getByText("Saved.")).toBeVisible();
  await expect(tab(page, "Marks (not saved)")).toBeVisible();
  await sheets(page).getByRole("button", { name: "Save", exact: true }).click();
  await expect(tab(page, "Marks")).toBeVisible();
});

test("Sheets: the host's word that a change landed during the save is kept", async ({ page }) => {
  await mount(page, "spreadsheet", { sheets_save: { name: "Marks.pikkosheet", saved: true, dirty: true } });
  await type(page, "5");
  await sheets(page).getByRole("button", { name: "Save", exact: true }).click();
  await expect(sheets(page).getByText("Saved.")).toBeVisible();
  await expect(tab(page, "Marks (not saved)")).toBeVisible();
});

test("Sheets: New asks again when the workbook changed while it was saved", async ({ page }) => {
  await mount(page, "spreadsheet");
  await type(page, "5");
  await fileCommand(sheets(page), "New");
  const ask = sheets(page).getByRole("alertdialog", { name: "Save your changes?" });
  await hold(page, "sheets_save");
  await ask.getByRole("button", { name: "Save", exact: true }).click();
  await held(page);
  await type(page, "6");
  await expect.poll(() => count(page, "sheets_set_cell")).toBe(2);
  await letGo(page);
  await expect(ask).toBeVisible();
  expect(await count(page, "sheets_new")).toBe(1);
});

test("Docs: New asks again when the document changed while it was saved", async ({ page }) => {
  await mount(page, "document");
  const body = docs(page).locator(".ProseMirror");
  await expect(body).toBeEditable();
  await body.click();
  await page.keyboard.type("One");
  await fileCommand(docs(page), "New");
  const ask = docs(page).getByRole("alertdialog");
  await hold(page, "docs_save_end");
  await ask.getByRole("button", { name: "Save", exact: true }).click();
  await held(page);
  await body.click();
  await page.keyboard.type("Two");
  await letGo(page);
  await expect(ask).toBeVisible();
  expect(await sent(page, "docs_save_chunk")).not.toContain("Two");
  expect(await count(page, "docs_new")).toBe(1);
});

// ---- the host has opened another file; this page still shows the last one ------------------------

const docOf = (text: string) => ({ format_version: 1, title: "", page: "A4", blocks: [{ type: "paragraph", align: "Left", runs: [run(text)] }] });
const deckOf = (text: string) => ({ ...DECK, slides: [{ ...DECK.slides[0], title: [run(text)] }] });

const EDITORS = [
  {
    ns: "docs",
    kind: "document",
    first: { docs_new: { name: "Untitled", saved: false, body_url: "/__fixture/first.js" } },
    body: (text: string) => `window.__pikkoDocsBody = ${JSON.stringify(docOf(text))};`,
    frame: docs,
    editor: (page: Page) => docs(page).locator(".ProseMirror"),
    shows: (page: Page, text: string) => expect(docs(page).locator(".ProseMirror")).toHaveText(text),
    refused: "Another document is open here now, so nothing was saved.",
    gone: "That document isn't available any more. Open a document, or make a new one.",
    ending: "pikkodoc",
  },
  {
    ns: "slides",
    kind: "presentation",
    first: { slides_new: { name: "Untitled", saved: false, body_url: "/__fixture/first.js" } },
    body: (text: string) => `window.__pikkoSlidesBody = ${JSON.stringify(deckOf(text))};`,
    frame: slides,
    editor: title,
    shows: (page: Page, text: string) => expect(title(page)).toHaveValue(text),
    refused: "Another deck is open here now, so nothing was saved.",
    gone: "That deck isn't available any more. Open a deck, or make a new one.",
    ending: "pikkoslides",
  },
] as const;

for (const e of EDITORS) {
  /** "First" saved in its file, then changed; "Second" opened over it without
   * saving. Its body waits for `arrive`, or never comes when `lost`. */
  const openOver = async (page: Page, lost: boolean) => {
    let arrive = () => {};
    const gate = new Promise<void>((ok) => (arrive = ok));
    await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: e.body("First") }));
    await page.route("**/__fixture/second.js", async (r) => {
      await gate;
      if (lost) await r.fulfill({ status: 404, contentType: "text/plain", body: "" });
      else await r.fulfill({ contentType: "text/javascript", body: e.body("Second") });
    });
    await mount(page, e.kind, {
      ...e.first,
      [`${e.ns}_pick_open`]: { token: "tok-second" },
      [`${e.ns}_open`]: { name: "Second", saved: true, body_url: "/__fixture/second.js" },
      [`${e.ns}_save_as`]: { name: `First.${e.ending}` },
      [`${e.ns}_save_end`]: { name: `First.${e.ending}`, saved: true },
      [`${e.ns}_save_begin`]: { upload: 1 },
    });
    await e.shows(page, "First");
    await e.editor(page).fill("First, saved");
    await e.frame(page).getByRole("button", { name: "Save", exact: true }).click();
    await expect(tab(page, "First")).toBeVisible();
    await e.editor(page).fill("First, not saved");
    await expect(tab(page, "First (not saved)")).toBeVisible();
    await fileCommand(e.frame(page), "Open");
    await e.frame(page).getByRole("button", { name: "Don't save" }).click();
    await expect.poll(() => count(page, `${e.ns}_open`)).toBe(1);
    return arrive;
  };
  /** How many saves the host took to the end. */
  const saves = (page: Page) => count(page, `${e.ns}_save_end`);

  test(`${e.ns}: Ctrl+S while another file is on its way leaves that file alone`, async ({ page }) => {
    const arrive = await openOver(page, false);
    await e.frame(page).locator("body").press("Control+s");
    await page.waitForTimeout(300);
    expect(await saves(page)).toBe(1);
    await expect(e.frame(page).getByText(e.refused)).toBeVisible();
    // It is still there, still not saved.
    await e.shows(page, "First, not saved");
    await expect(tab(page, "First (not saved)")).toBeVisible();
    arrive();
    await e.shows(page, "Second");
    await expect(tab(page, "Second")).toBeVisible();
    // The new one is saved as itself.
    await e.editor(page).fill("Second, changed");
    await e.frame(page).getByRole("button", { name: "Save", exact: true }).click();
    await expect(e.frame(page).getByText("Saved.")).toBeVisible();
    expect(await saves(page)).toBe(2);
    expect(await sent(page, `${e.ns}_save_chunk`)).toContain("Second, changed");
  });

  test(`${e.ns}: nothing can be typed in a file that is about to go`, async ({ page }) => {
    const arrive = await openOver(page, false);
    const locked = () => e.editor(page).evaluate((el) => el.closest("[inert]") !== null || el.getAttribute("contenteditable") === "false");
    await expect.poll(locked).toBe(true);
    arrive();
    await e.shows(page, "Second");
    expect(await locked()).toBe(false);
  });

  test(`${e.ns}: when the file opened can't be shown, the last one isn't saved over it`, async ({ page }) => {
    const arrive = await openOver(page, true);
    const answered = page.waitForResponse("**/__fixture/second.js");
    arrive();
    await answered;
    await page.waitForTimeout(300);
    await e.frame(page).locator("body").press("Control+s");
    await page.waitForTimeout(300);
    expect(await saves(page)).toBe(1);
    await expect(e.frame(page).getByText(e.gone)).toBeVisible();
    await expect(e.editor(page)).toBeHidden();
    await expect(e.frame(page).getByText("First, not saved")).toHaveCount(0);
    await expect(page.getByRole("tab", { name: /not saved/ })).toHaveCount(0);
    // A new one works as ever.
    await fileCommand(e.frame(page), "New");
    await e.shows(page, "First");
    await expect(e.frame(page).getByText(e.gone)).toHaveCount(0);
    await e.editor(page).fill("Third");
    await e.frame(page).getByRole("button", { name: "Save", exact: true }).click();
    await expect.poll(() => saves(page)).toBe(2);
    expect(await sent(page, `${e.ns}_save_chunk`)).toContain("Third");
  });

  /** "First, saved" in its file and unchanged, with "Second" to open next. */
  const saved = async (page: Page, extra: Record<string, unknown> = {}) => {
    await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: e.body("First") }));
    await page.route("**/__fixture/second.js", (r) => r.fulfill({ contentType: "text/javascript", body: e.body("Second") }));
    await mount(page, e.kind, {
      ...e.first,
      [`${e.ns}_pick_open`]: { token: "tok-second" },
      [`${e.ns}_open`]: { name: "Second", saved: true, body_url: "/__fixture/second.js" },
      [`${e.ns}_save_as`]: { name: `First.${e.ending}` },
      [`${e.ns}_save_end`]: { name: `First.${e.ending}`, saved: true },
      [`${e.ns}_save_begin`]: { upload: 1 },
      ...extra,
    });
    await e.shows(page, "First");
    await e.editor(page).fill("First, saved");
    await press(page, "Save");
    await expect(tab(page, "First")).toBeVisible();
  };
  const press = (page: Page, name: string) =>
    ["Open", "New", "Save as"].includes(name) ? fileCommand(e.frame(page), name) : e.frame(page).getByRole("button", { name, exact: true }).click();
  /** Types at the end of the editor, as a person does: whether it lets them or not. */
  const typeOn = async (page: Page, text: string) => {
    await e.editor(page).click({ force: true });
    await page.keyboard.press("End");
    await page.keyboard.type(text);
  };

  test(`${e.ns}: what is typed while the host opens a file never goes unsaid`, async ({ page }) => {
    await saved(page);
    await hold(page, `${e.ns}_open`);
    await press(page, "Open");
    await held(page);
    // The file takes its time: nothing is typed into what is about to go, and the page says why.
    await typeOn(page, "+more");
    await e.shows(page, "First, saved");
    await expect(e.frame(page).getByText("Opening…")).toBeVisible();
    await letGo(page);
    await e.shows(page, "Second");
    await expect(e.frame(page).getByText("Opening…")).toHaveCount(0);
    await typeOn(page, "+more");
    await e.shows(page, "Second+more");
  });

  test(`${e.ns}: the file shown can be typed in again when the next one doesn't open`, async ({ page }) => {
    await saved(page, { [`${e.ns}_open`]: { err: "That file isn't available any more." } });
    await hold(page, `${e.ns}_open`);
    await press(page, "Open");
    await held(page);
    await letGo(page);
    await expect(e.frame(page).getByText("That file isn't available any more.")).toBeVisible();
    await typeOn(page, "+more");
    await e.shows(page, "First, saved+more");
    await expect(tab(page, "First (not saved)")).toBeVisible();
  });

  test(`${e.ns}: what is typed while a file is being chosen is asked about`, async ({ page }) => {
    await saved(page);
    await e.editor(page).fill("First, changed");
    await hold(page, `${e.ns}_pick_open`);
    await press(page, "Open");
    await press(page, "Don't save");
    await held(page);
    await typeOn(page, "+again");
    await letGo(page);
    // "Don't save" was said of less than this.
    await press(page, "Cancel");
    expect(await count(page, `${e.ns}_open`)).toBe(0);
    await e.shows(page, "First, changed+again");
    await expect(tab(page, "First (not saved)")).toBeVisible();
  });

  test(`${e.ns}: "Don't save" counts for one time only`, async ({ page }) => {
    await saved(page, { [`${e.ns}_pick_open`]: { cancelled: true } });
    await e.editor(page).fill("First, changed");
    for (let i = 1; i <= 2; i++) {
      await press(page, "Open");
      await press(page, "Don't save");
      await expect.poll(() => count(page, `${e.ns}_pick_open`)).toBe(i);
    }
  });

  test(`${e.ns}: a file the host no longer knows is asked for at the next save`, async ({ page }) => {
    await saved(page);
    await page.evaluate((call) => (window.__mockApp!.replies[call] = { err: "Choose where to save first." }), `${e.ns}_save_end`);
    await e.editor(page).fill("First, changed");
    await press(page, "Save");
    await expect(e.frame(page).getByText("Choose where to save first.")).toBeVisible();
    expect(await count(page, `${e.ns}_save_as`)).toBe(1);
    await page.evaluate((call) => (window.__mockApp!.replies[call] = { name: "Elsewhere", saved: true }), `${e.ns}_save_end`);
    await press(page, "Save");
    await expect(tab(page, "Elsewhere")).toBeVisible();
    expect(await count(page, `${e.ns}_save_as`)).toBe(2);
  });

  test(`${e.ns}: a picture chosen for one file isn't put in the next`, async ({ page }) => {
    await saved(page, { [`${e.ns}_add_image`]: { asset: "a".repeat(64), url: "/__fixture/none.png" } });
    if (e.ns === "slides") {
      await slides(page).getByLabel("Layout").selectOption("Picture");
      await press(page, "Save");
      await expect(tab(page, "First")).toBeVisible();
    }
    await hold(page, `${e.ns}_add_image`);
    await press(page, e.ns === "docs" ? "Insert picture" : "Add a picture");
    await held(page);
    await press(page, "Open");
    await e.shows(page, "Second");
    await letGo(page);
    await expect(e.frame(page).getByText(`Another ${e.ns === "docs" ? "document" : "deck"} is open here now, so the picture wasn't added.`)).toBeVisible();
    await expect(tab(page, "Second")).toBeVisible();
  });
}

test("Docs: text the person said not to save isn't kept while they choose the next file", async ({ page }) => {
  await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: EDITORS[0].body("First") }));
  await mount(page, "document", { ...EDITORS[0].first, docs_pick_open: { cancelled: true } });
  await EDITORS[0].shows(page, "First");
  await docs(page).locator(".ProseMirror").fill("Changed");
  await hold(page, "docs_pick_open");
  await fileCommand(docs(page), "Open");
  await docs(page).getByRole("button", { name: "Don't save" }).click();
  await held(page);
  const kept = await count(page, "docs_draft_end");
  await page.waitForTimeout(6000);
  expect(await count(page, "docs_draft_end")).toBe(kept);
  // They stay after all: it is kept again.
  await letGo(page);
  await expect.poll(() => count(page, "docs_draft_end"), { timeout: 8000 }).toBeGreaterThan(kept);
});

for (const why of ["its body doesn't come", "the host can't read it"]) {
  test(`Docs: a page that starts again opens nothing over its own text when ${why}`, async ({ page }) => {
    const unreadable = why === "the host can't read it";
    let there = false;
    await page.route("**/__fixture/own.js", (r) =>
      there ? r.fulfill({ contentType: "text/javascript", body: EDITORS[0].body("My own") }) : r.fulfill({ status: 404, contentType: "text/plain", body: "" }),
    );
    await mountApp(page, "office", {
      replies: {
        ...replies,
        docs_recover_find: { found: false, own: true },
        docs_recover_take: unreadable ? { err: "Your unsaved text couldn't be read, so I left it where it is." } : { name: "Plan", saved: true, resumed: true, body_url: "/__fixture/own.js" },
        docs_open: { name: "First", saved: true, body_url: "/__fixture/first.js" },
      },
    });
    await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: EDITORS[0].body("First") }));
    await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
    await emitApp(page, { event: "office_open", data: { open: [{ kind: "doc", token: "tok-first", name: "First" }] } });
    await expect(docs(page).getByText("No document is open")).toBeVisible();
    if (unreadable) await expect(docs(page).getByText("Your unsaved text couldn't be read")).toBeVisible();
    expect(await count(page, "docs_open")).toBe(0);
    expect(await count(page, "docs_new")).toBe(0);
    if (unreadable) return;
    // It is still there to be asked for again, as often as it takes.
    for (there of [false, true]) {
      const takes = await count(page, "docs_recover_take");
      await docs(page).getByRole("button", { name: "Open it" }).click();
      await expect.poll(() => count(page, "docs_recover_take")).toBe(takes + 1);
    }
    await EDITORS[0].shows(page, "My own");
    await expect(tab(page, "Plan (not saved)")).toBeVisible();
    await expect(docs(page).getByText("I kept your unsaved text.")).toHaveCount(0);
    // Now it is asked about, so it goes with the tab.
    await page.locator(".tab-close").first().click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Don't save" }).click();
    await expect.poll(() => forgotten(page)).toEqual([{ tab: 0, keep_draft: false }]);
  });
}

/** What the host was told to forget. */
const forgotten = async (page: Page) =>
  (await appCalls(page)).flatMap((c) => (c.call === "office_tab_closed" ? [(c as { args: { tab: number; keep_draft: boolean } }).args] : []));

for (const gone of ["its tab closes", "the window closes"]) {
  test(`Docs: text that is kept but couldn't be shown is still kept when ${gone}`, async ({ page }) => {
    await page.route("**/__fixture/own.js", (r) => r.fulfill({ status: 404, contentType: "text/plain", body: "" }));
    const saved = JSON.stringify({ tabs: [{ id: 3, kind: "doc", token: "tok-first", title: "Plan" }], active: 3, next: 4 });
    await mountApp(page, "office", {
      replies: {
        ...replies,
        app_ready: { state: saved, launch: { open: [], new: null } },
        docs_recover_find: { found: false, own: true },
        docs_recover_take: { name: "Plan", saved: true, resumed: true, body_url: "/__fixture/own.js" },
      },
    });
    await expect(docs(page).getByText("No document is open")).toBeVisible();
    await expect(docs(page).getByText("I kept your unsaved text.")).toBeVisible();
    // Long enough for a title to have come; the tab keeps the name it had.
    await page.waitForTimeout(300);
    await expect.soft(page.getByRole("tab", { name: "Plan", exact: true })).toBeVisible();
    if (gone === "its tab closes") await page.locator(".tab-close").first().click();
    else {
      await emitApp(page, { event: "close_requested", data: { unsaved: 1 } });
      await page.getByRole("alertdialog").getByRole("button", { name: "Close without saving" }).click();
      await expect.poll(() => count(page, "app_request_close")).toBe(1);
    }
    await expect.poll(() => forgotten(page)).toEqual([{ tab: 3, keep_draft: true }]);
  });
}

test("Docs: text a reload took is said to be gone", async ({ page }) => {
  await page.route("**/__fixture/second.js", (r) => r.fulfill({ contentType: "text/javascript", body: EDITORS[0].body("Second") }));
  await mount(page, "document", { docs_look: { state: "same" } });
  await hold(page, "docs_look");
  await page.evaluate(() => {
    window.__mockApp!.replies.docs_look = { state: "reloaded", name: "Plan", saved: true, body_url: "/__fixture/second.js" };
  });
  await held(page);
  await docs(page).locator(".ProseMirror").fill("Typed just then");
  await page.evaluate(() => (window.__mockApp!.replies.docs_look = { state: "same" }));
  await letGo(page);
  await EDITORS[0].shows(page, "Second");
  await expect(docs(page).getByText("What you typed just now wasn't kept.")).toBeVisible();
});

test("Docs: with no document open nothing is said of its file", async ({ page }) => {
  await page.route("**/__fixture/second.js", (r) => r.fulfill({ status: 404, contentType: "text/plain", body: "" }));
  await mount(page, "document", {
    docs_look: { state: "gone" },
    docs_pick_open: { token: "tok-second" },
    docs_open: { name: "Second", saved: true, body_url: "/__fixture/second.js" },
  });
  await fileCommand(docs(page), "Open");
  await expect(docs(page).getByText("No document is open")).toBeVisible();
  const looks = await count(page, "docs_look");
  await expect.poll(() => count(page, "docs_look"), { timeout: 6000 }).toBeGreaterThan(looks + 1);
  await expect(docs(page).getByText("What you see stays here")).toHaveCount(0);
});

test("Docs: an autosave the next document cut short isn't tried again for that one", async ({ page }) => {
  const e = EDITORS[0];
  await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: e.body("First") }));
  await page.route("**/__fixture/second.js", (r) => r.fulfill({ contentType: "text/javascript", body: e.body("Second") }));
  await mount(page, "document", {
    ...e.first,
    docs_pick_open: { token: "tok-second" },
    docs_open: { name: "Second", saved: true, body_url: "/__fixture/second.js" },
  });
  await e.shows(page, "First");
  await hold(page, "docs_save_begin");
  await e.editor(page).fill("First, not saved");
  await page.waitForFunction(() => (window as Held).__letGo !== undefined, null, { timeout: 10_000 });
  await fileCommand(docs(page), "Open");
  await docs(page).getByRole("button", { name: "Don't save" }).click();
  await e.shows(page, "Second");
  await letGo(page);
  // Longer than an autosave takes to come round: nothing in this one was changed.
  await page.waitForTimeout(6000);
  expect(await count(page, "docs_save_begin")).toBe(1);
});

test("Sheets: a place chosen for one workbook isn't used for the next", async ({ page }) => {
  await mountApp(page, "office", {
    replies: { office_recent: { files: [] }, sheets_pick_open: { token: "tok-second" }, sheets_save_as: { name: "Elsewhere.pikkosheet" } },
    book: { name: "Marks.pikkosheet", cells: { A1: "1" } },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New spreadsheet" }).click();
  await expect(sheets(page).locator('[data-cell="A1"]')).toHaveText("1");
  await hold(page, "sheets_save_as");
  await fileCommand(sheets(page), "Save as");
  await held(page);
  await fileCommand(sheets(page), "Open");
  await expect.poll(() => count(page, "sheets_open")).toBe(1);
  await page.waitForTimeout(300);
  await letGo(page);
  await expect(sheets(page).getByText("Another workbook is open in this window now, so I left it as it is.")).toBeVisible();
  await expect(sheets(page).getByText("Saved.")).toHaveCount(0);
});

// ---- Sheets: the workbook shown is about to go ---------------------------------------------------

const MARKS = { name: "Marks.pikkosheet", cells: { A1: "1" } };

/** A workbook whose A1 is "1", in a tab of its own. */
async function marks(page: Page, extra: Record<string, unknown> = {}, look?: "ask") {
  await mountApp(page, "office", {
    replies: { office_recent: { files: [] }, sheets_pick_open: { token: "tok-second" }, ...extra },
    book: { ...structuredClone(MARKS), ...(look ? { look } : {}) },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New spreadsheet" }).click();
  await expect(at(page, "A1")).toHaveText("1");
}
const unsaved = (page: Page) => page.getByRole("tab", { name: /^Marks.*\(not saved\)$/ });
const at = (page: Page, cell: string) => sheets(page).locator(`[data-cell="${cell}"]`);
const pressIn = (page: Page, name: string) =>
  ["Open", "New"].includes(name) ? fileCommand(sheets(page), name) : sheets(page).getByRole("button", { name, exact: true }).click();
const formula = (page: Page) => sheets(page).getByLabel("Formula", { exact: true });

for (const o of [
  { what: "opens", call: "sheets_open", press: "Open" },
  { what: "is made", call: "sheets_new", press: "New" },
  { what: "is recovered", call: "sheets_recover_take", press: "Open it" },
  { what: "is put back from the file", call: "sheets_take_theirs", press: "Use the other version" },
] as const) {
  test(`Sheets: nothing can be typed in a workbook that goes while another ${o.what}`, async ({ page }) => {
    await marks(
      page,
      o.press === "Open it" ? { sheets_recover_find: { found: true, message: "I kept your unsaved workbook." } } : {},
      o.press === "Use the other version" ? "ask" : undefined,
    );
    // The host has the next one open; this page hasn't heard yet.
    await hold(page, o.call);
    await pressIn(page, o.press);
    await held(page);
    await type(page, "99");
    await formula(page).focus();
    await page.keyboard.type("99");
    await page.keyboard.press("Enter");
    await at(page, "A1").click();
    await expect(formula(page)).toHaveValue("1");
    await expect(sheets(page).getByText("Opening…")).toBeVisible();
    await expect(sheets(page).getByLabel("Number format")).toBeDisabled();
    expect(await count(page, "sheets_set_cell")).toBe(0);
    await letGo(page);
    await expect(sheets(page).getByText("Opening…")).toHaveCount(0);
    await type(page, "99");
    await expect(at(page, "A1")).toHaveText("99");
    await expect(unsaved(page)).toBeVisible();
    expect(await count(page, "sheets_set_cell")).toBe(1);
  });
}

test("Sheets: the workbook shown can be typed in again when the next one doesn't open", async ({ page }) => {
  await marks(page, { sheets_open: { err: "That file isn't available any more." } });
  await type(page, "5");
  await expect(unsaved(page)).toBeVisible();
  await hold(page, "sheets_open");
  await pressIn(page, "Open");
  await pressIn(page, "Don't save");
  await held(page);
  await letGo(page);
  await expect(sheets(page).getByText("That file isn't available any more.")).toBeVisible();
  await expect(at(page, "A1")).toHaveText("5");
  await type(page, "6");
  await expect(at(page, "A2")).toHaveText("6");
  await expect(unsaved(page)).toBeVisible();
});

test("Sheets: what is typed while a workbook is being chosen is asked about", async ({ page }) => {
  await marks(page);
  await type(page, "5");
  await expect(unsaved(page)).toBeVisible();
  await hold(page, "sheets_pick_open");
  await pressIn(page, "Open");
  await pressIn(page, "Don't save");
  await held(page);
  // Not even kept in its cell yet.
  await sheets(page).getByRole("grid").focus();
  await page.keyboard.type("6");
  await letGo(page);
  // "Don't save" was said of less than this.
  await pressIn(page, "Cancel");
  expect(await count(page, "sheets_open")).toBe(0);
  await expect(at(page, "A1")).toHaveText("5");
  await expect(at(page, "A2")).toHaveText("6");
});

test('Sheets: "Don\'t save" counts for one time only', async ({ page }) => {
  await marks(page, { sheets_pick_open: { cancelled: true } });
  await type(page, "5");
  await expect(unsaved(page)).toBeVisible();
  for (let i = 1; i <= 2; i++) {
    await pressIn(page, "Open");
    await pressIn(page, "Don't save");
    await expect.poll(() => count(page, "sheets_pick_open")).toBe(i);
  }
});

for (const keys of [["7"], ["7", "Enter"], ["Delete"]]) test(`Sheets: what a reload took is said to be gone (${keys.join(", ")})`, async ({ page }) => {
  await marks(page, { sheets_look: { state: "same" } });
  await hold(page, "sheets_look");
  await page.evaluate(() => {
    const sheets = [{ name: "Sheet1", rows: 1, cols: 1 }];
    window.__mockApp!.replies.sheets_look = { state: "reloaded", open: true, book: 1, name: "Marks", saved: true, dirty: false, sheets };
  });
  await held(page);
  await sheets(page).getByRole("grid").focus();
  for (const k of keys) await page.keyboard.press(k);
  // Entered: the host took it, for the version that is about to go.
  if (keys.length > 1 || keys[0] === "Delete") await expect(unsaved(page)).toBeVisible();
  await page.evaluate(() => (window.__mockApp!.replies.sheets_look = { state: "same" }));
  await letGo(page);
  await expect(sheets(page).getByText("What you typed just now wasn't kept.")).toBeVisible();
});

const SUGGESTED = { sheets_ask: { edits: [{ row: 0, col: 0, input: "9", before: "1" }] } };

/** Presses Apply on a suggestion of "9" for A1; the answer is held once the host has done it. */
async function applyHeld(page: Page) {
  await pressIn(page, "Ask Plutos");
  await sheets(page).getByRole("complementary", { name: "Ask the assistant" }).getByRole("textbox").fill("Make it nine");
  await sheets(page).getByRole("complementary", { name: "Ask the assistant" }).getByRole("button", { name: "Ask", exact: true }).click();
  await hold(page, "sheets_apply");
  await pressIn(page, "Apply");
  await held(page);
}

/** The other version of the file is taken, and shows "other" in A1. */
async function takeOther(page: Page) {
  await page.evaluate(() => (window.__mockApp!.book!.cells.A1 = "other"));
  await pressIn(page, "Use the other version");
  await expect(at(page, "A1")).toHaveText("other");
}

test("Sheets: New asks about a suggestion that is still being put in", async ({ page }) => {
  await marks(page, SUGGESTED);
  await applyHeld(page);
  await pressIn(page, "New");
  await page.waitForTimeout(300);
  expect(await count(page, "sheets_new")).toBe(0);
  await letGo(page);
  await expect(sheets(page).getByRole("alertdialog", { name: "Save your changes?" })).toBeVisible();
  await pressIn(page, "Cancel");
  await expect(at(page, "A1")).toHaveText("9");
  await expect(unsaved(page)).toBeVisible();
});

test("Sheets: a suggestion put in the last workbook leaves the next alone", async ({ page }) => {
  await marks(page, SUGGESTED, "ask");
  await applyHeld(page);
  await takeOther(page);
  await letGo(page);
  await page.waitForTimeout(300);
  await expect(at(page, "A1")).toHaveText("other");
  // Nor is there a step of the last one's to take back.
  await sheets(page).getByRole("grid").focus();
  await page.keyboard.press("Control+z");
  await page.waitForTimeout(300);
  expect(await count(page, "sheets_apply")).toBe(1);
  await expect(unsaved(page)).toHaveCount(0);
});

test("Sheets: a step taken back in the last workbook leaves the next alone", async ({ page }) => {
  await marks(page, {}, "ask");
  await type(page, "5");
  await expect(unsaved(page)).toBeVisible();
  await hold(page, "sheets_apply");
  await page.keyboard.press("Control+z");
  await held(page);
  await takeOther(page);
  await letGo(page);
  await page.waitForTimeout(300);
  await expect(at(page, "A1")).toHaveText("other");
  await expect(unsaved(page)).toHaveCount(0);
});
