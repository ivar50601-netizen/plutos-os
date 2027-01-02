// Office's PAP side (Task 13): stable keys on its controls, whatever the
// language, the spreadsheet's cells keyed only where they show, and the app
// verbs (doc.*, sheet.*, slides.*) run through the host's `pap_invoke` events
// and answered with `pap_result` calls. Each editor runs in its own tab, so
// its frames and results go to the host tagged with the tab's number; the
// Office page's own (the tab bar) carry none. The host is
// src/lib/mock-appbridge.ts, with a small workbook for the Sheets calls.
import { expect, test, type Browser, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp, type MockBook, fileCommand } from "./harness";
import * as pap from "@plutos/app/pap/types";
import type { PapPageFrame, PapPageNode, PapPageResult } from "@plutos/app/pap/types";
import { hasRowRange, insertRowPlan, namesSheet, parseA1, sheetNamesIn, shiftRefs } from "../src/apps/sheets/pap";

// Export is a menu in all three (one shared bar); its items carry "export"
// and "export.pdf" while it is open.
const DOC_KEYS = ["save", "undo", "redo", "bold", "italic", "export.menu"];
const SHEET_KEYS = ["save", "undo", "redo", "export.menu"];
const SLIDES_KEYS = ["save", "undo", "redo", "export.menu", "slide.1"];

/** The deck a new presentation opens with, served as the host serves one. */
const DECK_URL = "/__fixture/deck.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const DECK = { format_version: 1, title: "", theme: "Pikko", slides: [{ layout: "Title", title: [run("Hello")], body: [], right: [], image: null, notes: "" }] };

const replies = {
  pap_open: { on: true },
  office_recent: { files: [] },
  docs_new: { name: "Untitled", saved: false },
  slides_new: { name: "Untitled", saved: false, body_url: DECK_URL },
};

const marks = (): MockBook => ({
  name: "Marks.pikkosheet",
  cells: { A1: "Name", B1: "Mark", A2: "Asha", B2: "40", A3: "Ravi", B3: "35", B4: "=SUM(B2:B3)" },
});

/** Office's own page (its tab bar), as the host names its frames' source. */
const OFFICE = -1;

async function mount(page: Page, book: MockBook | null = marks(), extra: Record<string, unknown> = {}) {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", { replies: { ...replies, ...extra }, ...(book ? { book } : {}) });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
}

/** Opens the workbook by its token, as the host does when the student opens
 * a file (so the page knows the file it shows); its tab is the next number. */
async function openBook(page: Page, token = "tok-marks") {
  await emitApp(page, { event: "office_open", data: { open: [{ kind: "sheet", token, name: "Marks.pikkosheet" }] } });
  await expect(page.getByRole("tab", { name: /Marks/ })).toBeVisible();
}

/** Opens a new file of `kind` from Home; its tab is the next number. */
async function newTab(page: Page, kind: "document" | "spreadsheet" | "presentation") {
  await page.getByRole("tab", { name: "Home" }).click();
  await page.getByRole("button", { name: `New ${kind}`, exact: true }).click();
}

/** The frames sent for `tab` (OFFICE: the Office page's own), in order. */
function framesOf(page: Page, tab: number): Promise<PapPageFrame[]> {
  return page.evaluate((t) => {
    const m = window.__mockApp!;
    return structuredClone(
      m.calls.flatMap((c, i) => (c.call === "pap_frame" && (m.tabs[i] ?? -1) === t ? [c.args.frame] : [])),
    ) as PapPageFrame[];
  }, tab);
}

/** The host's copy of a source's tree, from its frames: the nodes that hang
 * from the root now. */
function treeOf(frames: PapPageFrame[]): PapPageNode[] {
  let nodes = new Map<number, PapPageNode>();
  let staged: Map<number, PapPageNode> | null = null;
  let root = 0;
  for (const f of frames) {
    if (f.kind === "snapshot") {
      staged ??= new Map();
      for (const n of f.nodes) staged.set(n.id, { ...n });
      if (!f.more) {
        nodes = staged;
        staged = null;
        root = f.root;
      }
    } else if (f.kind === "diff") {
      for (const u of f.upserts) nodes.set(u.id, { ...nodes.get(u.id), ...u });
      for (const id of f.removed) nodes.delete(id);
    } else if (f.kind === "text_delta") {
      const n = nodes.get(f.node);
      if (!n) continue;
      const text = [...(n.value && "text" in n.value ? (n.value.text ?? "") : "")];
      text.splice(f.start, f.deleteLen, ...f.insert);
      nodes.set(f.node, { ...n, value: { text: text.join("") } });
    }
  }
  const out: PapPageNode[] = [];
  const stack = [root];
  while (stack.length) {
    const n = nodes.get(stack.pop()!);
    if (!n) continue;
    out.push(n);
    stack.push(...(n.children ?? []));
  }
  return out;
}

/** Key -> name of every keyed node a source shows now. */
async function keyed(page: Page, tab: number): Promise<Map<string, string>> {
  const out = new Map<string, string>();
  for (const n of treeOf(await framesOf(page, tab))) if (n.key) out.set(n.key, n.name ?? "");
  return out;
}

/** Waits until a source shows every key in `keys`; returns key -> name. */
async function waitKeys(page: Page, tab: number, keys: string[]): Promise<Map<string, string>> {
  await expect
    .poll(async () => {
      const have = await keyed(page, tab);
      return keys.filter((k) => !have.has(k));
    })
    .toEqual([]);
  return keyed(page, tab);
}

/** The index of verb `id` in the tab's page, once its descriptor was sent. */
async function verb(page: Page, tab: number, id: string): Promise<number> {
  let index = 0;
  await expect
    .poll(async () => {
      for (const f of await framesOf(page, tab)) {
        const acts = f.kind === "snapshot" || f.kind === "diff" ? (f.actions ?? []) : [];
        for (const a of acts) if (a.id === id) index = a.index;
      }
      return index;
    })
    .toBeGreaterThanOrEqual(100);
  return index;
}

let nextRequest = 1;

/** Sends an invoke to the tab's editor, as the host does; returns its request id. */
async function begin(page: Page, tab: number, action: number, params: Record<string, string | number | boolean>, node?: number): Promise<number> {
  const requestId = nextRequest++;
  await emitApp(page, { event: "pap_invoke", tab, data: { requestId, node, action, params, deadlineUnixMs: String(Date.now() + 20_000) } });
  return requestId;
}

/** Waits for the result of an invoke. */
async function answered(page: Page, requestId: number): Promise<PapPageResult> {
  let result: PapPageResult | undefined;
  await expect
    .poll(async () => {
      const calls = await appCalls(page);
      const r = calls.find((c) => c.call === "pap_result" && c.args.result.requestId === requestId);
      result = r?.call === "pap_result" ? r.args.result : undefined;
      return result !== undefined;
    }, { timeout: 15_000 })
    .toBe(true);
  return result!;
}

/** Sends an invoke to the tab's editor, and waits for its result. */
async function invoke(
  page: Page,
  tab: number,
  action: number,
  params: Record<string, string | number | boolean>,
  node?: number,
): Promise<PapPageResult> {
  return answered(page, await begin(page, tab, action, params, node));
}

const book = (page: Page) => page.evaluate(() => ({ ...window.__mockApp!.book!.cells }));

/** Every keyed node and its name in a document, a spreadsheet and a
 * presentation, and the tab bar, with the UI in `locale`. */
async function keysIn(browser: Browser, locale: string) {
  const ctx = await browser.newContext({ locale, colorScheme: "dark", deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  try {
    await mount(page);
    await newTab(page, "document");
    await newTab(page, "spreadsheet");
    await newTab(page, "presentation");
    const out = {
      doc: await waitKeys(page, 0, DOC_KEYS),
      sheet: await waitKeys(page, 1, [...SHEET_KEYS, "sheet.cell.A1"]),
      slides: await waitKeys(page, 2, SLIDES_KEYS),
      office: await waitKeys(page, OFFICE, ["tab.close"]),
    };
    return out;
  } finally {
    await ctx.close();
  }
}

test("keys_are_the_same_in_tamil_and_english", async ({ browser }) => {
  const en = await keysIn(browser, "en-IN");
  const ta = await keysIn(browser, "ta-IN");
  // The same keys, whatever the language. (Which cells show depends on how
  // tall the bars above the grid are, so cells are compared where both show.)
  const controls = (m: Map<string, string>) => [...m.keys()].filter((k) => !k.startsWith("sheet.cell.")).sort();
  for (const part of ["doc", "sheet", "slides", "office"] as const) {
    expect(controls(ta[part]), part).toEqual(controls(en[part]));
  }
  for (const cell of ["A1", "B1", "A4", "B4", "C2"]) {
    expect(en.sheet.get(`sheet.cell.${cell}`), cell).toBe(ta.sheet.get(`sheet.cell.${cell}`));
  }
  // The keyed controls are named in the student's language.
  const named: [keyof typeof en, string][] = [
    ...DOC_KEYS.map((k) => ["doc", k] as [keyof typeof en, string]),
    ...SHEET_KEYS.map((k) => ["sheet", k] as [keyof typeof en, string]),
    ...SLIDES_KEYS.map((k) => ["slides", k] as [keyof typeof en, string]),
    ["office", "tab.close"],
  ];
  for (const [part, key] of named) {
    const a = en[part].get(key);
    const b = ta[part].get(key);
    expect(a, `${part} ${key} in English`).toBeTruthy();
    expect(b, `${part} ${key} in Tamil`).toBeTruthy();
    expect(b, `${part} ${key}`).not.toEqual(a);
  }
  expect(en.doc.get("save")).toBe("Save");
  expect(ta.doc.get("save")).toBe("சேமி");
  expect(en.office.get("tab.close")).toBe("Close tab");
});

for (const e of [
  { kind: "document", frame: "Document", keys: DOC_KEYS, first: "Export Word" },
  { kind: "spreadsheet", frame: "Spreadsheet", keys: SHEET_KEYS, first: "Export Excel" },
  { kind: "presentation", frame: "Presentation", keys: SLIDES_KEYS, first: "Export PowerPoint" },
] as const) {
  test(`a_${e.kind}s_export_menu_shows_its_two_keys_when_open`, async ({ page }) => {
    await mount(page);
    await newTab(page, e.kind);
    await waitKeys(page, 0, [...e.keys]);
    const frame = page.frameLocator(`iframe[title^="${e.frame}"]`);
    await frame.getByRole("button", { name: "Export", exact: true }).click();
    const keys = await waitKeys(page, 0, ["export", "export.pdf"]);
    expect(keys.get("export")).toBe(e.first);
    expect(keys.get("export.pdf")).toBe("Export PDF");
    // Escape closes it and gives the focus back to Export.
    await page.keyboard.press("Escape");
    await expect(frame.getByRole("menu")).toHaveCount(0);
    await expect(frame.getByRole("button", { name: "Export", exact: true })).toBeFocused();
  });
}

test("a_tabs_nodes_are_where_its_frame_shows_them_and_its_root_offers_its_verbs", async ({ page }) => {
  await mount(page);
  await newTab(page, "spreadsheet");
  const insertRow = await verb(page, 0, "sheet.insert_row");
  await waitKeys(page, 0, ["save"]);
  // Bounds are the window's, not the frame's: the tab bar is above the frame.
  const save = page.frameLocator('iframe[title^="Spreadsheet"]').locator('[data-pap-key="save"]');
  const box = (await save.boundingBox())!;
  expect(box.y).toBeGreaterThan((await page.getByRole("tablist").boundingBox())!.height);
  await expect
    .poll(async () => treeOf(await framesOf(page, 0)).find((n) => n.key === "save")?.bounds)
    .toEqual({ x: Math.round(box.x), y: Math.round(box.y), w: Math.round(box.width), h: Math.round(box.height) });
  // The tab's page offers its own verbs on its root; Office's page offers none.
  expect(treeOf(await framesOf(page, 0))[0]!.actions).toContain(insertRow);
  expect((treeOf(await framesOf(page, OFFICE))[0]!.actions ?? []).filter((a) => a >= 100)).toEqual([]);
});

test("a_hidden_tab_has_nothing_to_click_and_its_bounds_come_back_with_it", async ({ page }) => {
  await mount(page);
  await newTab(page, "spreadsheet");
  await newTab(page, "spreadsheet");
  await waitKeys(page, 0, ["save"]);
  await waitKeys(page, 1, ["save"]);
  const setCell = await verb(page, 0, "sheet.set_cell");
  const press = 1;
  const OFFSCREEN = pap.STATE.OFFSCREEN;
  /** What the host has of a tab: nodes a click could land on, and its root. */
  const look = async (tab: number) => {
    const tree = treeOf(await framesOf(page, tab));
    const boxed = (n: PapPageNode) => n.bounds !== undefined && (n.bounds.w > 0 || n.bounds.h > 0);
    return {
      clickable: tree.filter((n) => boxed(n) || !((n.states ?? 0) & OFFSCREEN)).length,
      focused: tree.filter((n) => (n.states ?? 0) & pap.STATE.FOCUSED).length,
      rootShows: !((tree[0]!.states ?? 0) & OFFSCREEN),
      verbs: (tree[0]!.actions ?? []).filter((a) => a >= 100).length,
      save: tree.find((n) => n.key === "save"),
    };
  };
  const saveBox = async (tab: number) => {
    const b = (await page.locator("iframe.editor").nth(tab).contentFrame().locator('[data-pap-key="save"]').boundingBox())!;
    return { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) };
  };
  // The second shows; the first, shown before it, has nothing to click but
  // still offers its verbs.
  const hidden = async (tab: number) => {
    await expect.poll(async () => (await look(tab)).clickable).toBe(0);
    const t = await look(tab);
    expect(t.rootShows).toBe(false);
    expect(t.focused).toBe(0);
    expect(t.verbs).toBeGreaterThan(0);
    return t;
  };
  const shown = async (tab: number) => {
    await expect.poll(async () => (await look(tab)).save?.bounds).toEqual(await saveBox(tab));
    const t = await look(tab);
    expect((t.save!.states ?? 0) & OFFSCREEN).toBe(0);
    expect(t.rootShows).toBe(true);
  };
  const first = await hidden(0);
  await shown(1);

  // A verb runs in the hidden tab, and a key is pressed by name there; the
  // frames that follow (the tab reads itself again) place nothing.
  expect((await invoke(page, 0, setCell, { cell: "C1", value: "Grade" })).status).toBe("done");
  expect((await book(page)).C1).toBe("Grade");
  expect((await invoke(page, 0, press, {}, first.save!.id)).status).toBe("done");
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "sheets_save")).toBe(true);
  await hidden(0);
  // So does a new observer, whose snapshot is of a hidden page.
  const from = (await framesOf(page, 0)).length;
  for (const on of [false, true]) await emitApp(page, { event: "pap_observed", tab: 0, data: { on } });
  await expect.poll(async () => (await framesOf(page, 0)).slice(from).some((f) => f.kind === "snapshot" && !f.more)).toBe(true);
  await hidden(0);

  // A password field in the hidden page, so its place is known when it shows.
  const inFirst = page.locator("iframe.editor").nth(0).contentFrame();
  await inFirst.locator("body").evaluate((b) => {
    const i = document.createElement("input");
    i.type = "password";
    i.setAttribute("data-pap-key", "pin");
    i.style.cssText = "position:fixed;left:40px;top:50px;width:120px;height:30px;z-index:99";
    b.append(i);
  });
  await hidden(0);

  // Shown again at the same size, with nothing else changing: each is where
  // it is drawn, and the other tab has nothing to click now.
  await page.getByRole("tab").nth(1).click();
  await shown(0);
  await hidden(1);
  const pin = (await inFirst.locator('[data-pap-key="pin"]').boundingBox())!;
  expect(treeOf(await framesOf(page, 0)).find((n) => n.key === "pin")?.bounds).toEqual({ x: pin.x, y: pin.y, w: pin.width, h: pin.height });
  // Home shows: no tab has anything to click.
  await page.getByRole("tab", { name: "Home" }).click();
  await hidden(0);
  await hidden(1);
});

test("insert_row_verb_inserts_and_returns_token", async ({ page }) => {
  await mount(page);
  await newTab(page, "spreadsheet");
  const insertRow = await verb(page, 0, "sheet.insert_row");
  const r = await invoke(page, 0, insertRow, { above: 3 });
  expect(r.status).toBe("done");
  expect(typeof r.undoToken).toBe("string");
  expect(r.undoToken!.length).toBeGreaterThan(0);
  // Row 3 is new and empty; what was there and below moved down one, and a
  // formula's references below the new row moved with it.
  expect(await book(page)).toEqual({ A1: "Name", B1: "Mark", A2: "Asha", B2: "40", A4: "Ravi", B4: "35", B5: "=SUM(B2:B4)" });
  // The grid shows it.
  const grid = page.frameLocator('iframe[title^="Spreadsheet"]').locator(".grid");
  await expect(grid.locator('[data-cell="A4"]')).toHaveText("Ravi");
  await expect(grid.locator('[data-cell="A3"]')).toHaveText("");
});

test("undo_token_reverts_insert_row", async ({ page }) => {
  await mount(page);
  await newTab(page, "spreadsheet");
  const before = await book(page);
  const insertRow = await verb(page, 0, "sheet.insert_row");
  const undo = await verb(page, 0, "sheet.undo");
  const r = await invoke(page, 0, insertRow, { above: 2 });
  expect(r.status).toBe("done");
  expect(await book(page)).not.toEqual(before);
  const u = await invoke(page, 0, undo, { token: r.undoToken! });
  expect(u).toMatchObject({ status: "done" });
  expect(u.undoToken).toBeUndefined();
  expect(await book(page)).toEqual(before);
  // A token is used once.
  expect((await invoke(page, 0, undo, { token: r.undoToken! })).status).toBe("refused");

  // A row whose moved cells the student changed since is not taken back.
  const again = await invoke(page, 0, insertRow, { above: 2 });
  const setCell = await verb(page, 0, "sheet.set_cell");
  expect((await invoke(page, 0, setCell, { cell: "A3", value: "Asha K" })).status).toBe("done");
  const late = await invoke(page, 0, undo, { token: again.undoToken! });
  expect(late.status).toBe("refused");
  expect((await book(page)).A3).toBe("Asha K");
});

test("export_pdf_verb_returns_done_and_file_exists", async ({ page }) => {
  await mount(page, { ...marks(), token: "tok-marks" });
  await openBook(page);
  const exportPdf = await verb(page, 0, "sheet.export_pdf");
  const r = await invoke(page, 0, exportPdf, {});
  expect(r.status).toBe("done");
  expect(r.undoToken).toBeUndefined();
  // The host made the PDF beside the workbook.
  expect(await page.evaluate(() => window.__mockApp!.made)).toEqual(["Marks.pdf"]);
  expect((await appCalls(page)).filter((c) => c.call === "sheets_export")).toEqual([{ call: "sheets_export", args: { book: expect.any(Number), format: "pdf" } }]);
});

test("cells_outside_viewport_are_not_sent", async ({ page }) => {
  await mount(page);
  await newTab(page, "spreadsheet");
  await waitKeys(page, 0, ["sheet.cell.A1", "sheet.cell.B4"]);
  const cells = async () => [...(await keyed(page, 0)).keys()].filter((k) => k.startsWith("sheet.cell."));
  const shown = await cells();
  expect(shown).not.toContain("sheet.cell.A100");
  expect(shown).not.toContain("sheet.cell.Z1");
  expect(shown.length).toBeLessThanOrEqual(40 * 12);
  // Every keyed cell is inside the grid's visible box.
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  const outside = await frame.locator(".grid").evaluate((g, keys) => {
    const box = g.getBoundingClientRect();
    return keys.filter((k) => {
      const r = g.querySelector(`[data-pap-key="${k}"]`)!.getBoundingClientRect();
      return r.right <= box.left + 52 || r.left >= box.left + g.clientWidth || r.bottom <= box.top + 28 || r.top >= box.top + g.clientHeight;
    });
  }, shown);
  expect(outside).toEqual([]);

  // Scrolled to the end of the sheet's 200 rows, the first rows go and the
  // rows in view come.
  await frame.locator(".grid").evaluate((g) => {
    g.scrollTop = g.scrollHeight;
  });
  await expect.poll(cells).toContain("sheet.cell.A200");
  const after = await cells();
  expect(after).not.toContain("sheet.cell.A1");
  expect(after.length).toBeLessThanOrEqual(40 * 12);
});

test("doc verbs insert text and set its style, and their tokens undo them", async ({ page }) => {
  await mount(page);
  await newTab(page, "document");
  const editor = page.frameLocator('iframe[title^="Document"]').locator(".ProseMirror");
  const insert = await verb(page, 0, "doc.insert_text");
  const style = await verb(page, 0, "doc.set_style");
  const undo = await verb(page, 0, "doc.undo");
  const a = await invoke(page, 0, insert, { text: "Water boils at 100 °C" });
  expect(a.status).toBe("done");
  await expect(editor).toHaveText("Water boils at 100 °C");
  const b = await invoke(page, 0, style, { style: "heading1" });
  expect(b.status).toBe("done");
  await expect(editor.locator("h1")).toHaveText("Water boils at 100 °C");
  expect((await invoke(page, 0, undo, { token: b.undoToken! })).status).toBe("done");
  await expect(editor.locator("h1")).toHaveCount(0);
  await expect(editor.locator("p")).toHaveText("Water boils at 100 °C");
  expect((await invoke(page, 0, undo, { token: a.undoToken! })).status).toBe("done");
  await expect(editor).toHaveText("");
  // A style outside the list is refused before the verb runs.
  expect((await invoke(page, 0, style, { style: "title" })).status).toBe("refused");
});

test("slides.add_slide adds one and its token takes it away; the tab's close is sent to the host", async ({ page }) => {
  await mount(page);
  await newTab(page, "presentation");
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await expect(frame.locator(".sorter-item")).toHaveCount(1);
  const add = await verb(page, 0, "slides.add_slide");
  const undo = await verb(page, 0, "slides.undo");
  const r = await invoke(page, 0, add, {});
  expect(r.status).toBe("done");
  await expect(frame.locator(".sorter-item")).toHaveCount(2);
  await waitKeys(page, 0, ["slide.1", "slide.2"]);
  expect((await invoke(page, 0, undo, { token: r.undoToken! })).status).toBe("done");
  await expect(frame.locator(".sorter-item")).toHaveCount(1);

  // Closing the tab tells the host its tree is gone.
  await page.locator('[data-pap-key="tab.close"]').first().click();
  await page.getByRole("button", { name: "Don't save" }).click();
  await expect(page.getByRole("tab")).toHaveCount(1);
  await expect
    .poll(async () => page.evaluate(() => window.__mockApp!.calls.flatMap((c, i) => (c.call === "pap_close" ? [window.__mockApp!.tabs[i]] : []))))
    .toEqual([0]);
});

test("the texts on a slide are read as they are on it, and set a line a point", async ({ page }) => {
  await mount(page);
  await newTab(page, "presentation");
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await expect(frame.locator(".sorter-item")).toHaveCount(1);
  const text = async (name: string) => treeOf(await framesOf(page, 0)).find((n) => n.name === name && n.value !== undefined);
  const says = async (name: string) => JSON.stringify((await text(name))?.value ?? null);
  await expect.poll(() => says("Title")).toContain('"Hello"');
  // The layout is set by its value or its words, and nothing else is taken.
  const layout = async () => treeOf(await framesOf(page, 0)).find((n) => n.name === "Layout" && n.role === "ComboBox");
  await expect.poll(async () => (await layout())?.value).toEqual({ text: "Title" });
  const choose = async (value: string) => (await invoke(page, 0, pap.STANDARD_VERBS.set_value, { value }, (await layout())!.id)).status;
  expect(await choose("Poster")).toBe("refused");
  expect(await choose("Two columns")).toBe("done");
  await expect.poll(async () => (await layout())?.value).toEqual({ text: "Two columns" });
  expect(await choose("TitleBody")).toBe("done");
  await expect.poll(async () => (await layout())?.value).toEqual({ text: "Title and text" });
  // Opened, its choices are there to select.
  await invoke(page, 0, pap.STANDARD_VERBS.expand, {}, (await layout())!.id);
  const section = async () => treeOf(await framesOf(page, 0)).find((n) => n.role === "ListBoxOption" && n.name === "Section");
  await expect.poll(async () => (await section()) !== undefined).toBe(true);
  expect((await invoke(page, 0, pap.STANDARD_VERBS.select, {}, (await section())!.id)).status).toBe("done");
  await expect.poll(async () => (await layout())?.value).toEqual({ text: "Section" });
  expect(await choose("TitleBody")).toBe("done");
  await expect.poll(async () => (await text("Text")) !== undefined).toBe(true);
  expect((await text("Text"))!.value).toMatchObject({ text: "" });
  const set = async (name: string, value: string) => invoke(page, 0, pap.STANDARD_VERBS.set_value, { value }, (await text(name))!.id);
  expect((await set("Text", "Rye\nOats <b>and nuts</b>")).status).toBe("done");
  await expect(frame.getByRole("textbox", { name: "Text" }).locator("li")).toHaveText(["Rye", "Oats <b>and nuts</b>"]);
  await expect.poll(() => says("Text")).toContain('"Rye\\nOats <b>and nuts</b>"');
  expect((await set("Title", "Breads")).status).toBe("done");
  await expect(frame.locator(".sorter-item")).toHaveAccessibleName("Slide 1: Breads");
  expect((await set("Notes", "Slowly")).status).toBe("done");
  await expect(frame.getByRole("textbox", { name: "Notes" })).toHaveValue("Slowly");
  // Each was one step, and typing on from what was set works.
  await frame.getByRole("textbox", { name: "Text" }).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("!");
  await expect.poll(() => says("Text")).toContain("nuts</b>!");
  for (let i = 0; i < 4; i++) await page.keyboard.press("Control+z");
  await expect(frame.getByRole("textbox", { name: "Text" })).toHaveText("");
  await expect(frame.getByRole("textbox", { name: "Title" })).toHaveText("Hello");
});

test("an inserted row moves the references below it, and never a format", () => {
  // Rows at or below the new row (3) move; text in quotes, functions with
  // digits, other sheets and rows above stay.
  expect(shiftRefs("=SUM(B2:B9)+$C$3*Marks!A5", 2, "Marks")).toBe("=SUM(B2:B10)+$C$4*Marks!A6");
  expect(shiftRefs('=IF(A3>0,"A3",LOG10(A4))', 2, "Sheet1")).toBe('=IF(A4>0,"A3",LOG10(A5))');
  expect(shiftRefs("=Other!A5+'My marks'!B7+b8", 2, "My marks")).toBe("=Other!A5+'My marks'!B8+b9");
  expect(shiftRefs("A5 is text", 0, "Sheet1")).toBe("A5 is text");
  expect(shiftRefs("=A1048576", 0, "Sheet1")).toBeNull();
  expect(parseA1("$b$7")).toEqual({ row: 6, col: 1 });
  expect(parseA1("B0")).toBeNull();
  expect(parseA1("Hello")).toBeNull();

  const plain = insertRowPlan(
    [
      { row: 0, col: 0, input: "Item" },
      { row: 1, col: 0, input: "Rent" },
      { row: 2, col: 1, input: "=SUM(A1:A2)" },
    ],
    1,
    "Sheet1",
  );
  expect(plain).toEqual({
    edits: [
      { row: 2, col: 0, input: "Rent" },
      { row: 3, col: 1, input: "=SUM(A1:A3)" },
      { row: 1, col: 0, input: "" },
      { row: 2, col: 1, input: "" },
    ],
    back: [
      { row: 2, col: 0, input: "" },
      { row: 3, col: 1, input: "" },
      { row: 1, col: 0, input: "Rent" },
      { row: 2, col: 1, input: "=SUM(A1:A2)" },
    ],
  });
  // A bold total moving onto a plain row would leave its bold behind.
  const bold = insertRowPlan(
    [
      { row: 1, col: 0, input: "Rent", style: "general" },
      { row: 2, col: 0, input: "Total", style: "general+bold" },
    ],
    1,
    "Sheet1",
  );
  expect(bold).toHaveProperty("error");
});

test("export_pdf_is_refused_for_a_file_without_its_token", async ({ page }) => {
  // A new workbook or document (or one saved under a new name) has no token,
  // so its PDF couldn't be undone: the verb says so and makes nothing.
  await mount(page);
  await newTab(page, "spreadsheet");
  await newTab(page, "document");
  const sheetPdf = await verb(page, 0, "sheet.export_pdf");
  const docPdf = await verb(page, 1, "doc.export_pdf");
  const s = await invoke(page, 0, sheetPdf, {});
  expect(s.status).toBe("refused");
  expect(s.message).toContain("opened from a file");
  expect((await invoke(page, 1, docPdf, {})).status).toBe("refused");
  expect(await page.evaluate(() => window.__mockApp!.made)).toEqual([]);
  expect((await appCalls(page)).filter((c) => c.call === "sheets_export" || c.call === "docs_export")).toEqual([]);
});

test("a_sheet_token_is_refused_once_another_workbook_is_shown", async ({ page }) => {
  await mount(page);
  await openBook(page);
  const insertRow = await verb(page, 0, "sheet.insert_row");
  const undo = await verb(page, 0, "sheet.undo");
  const r = await invoke(page, 0, insertRow, { above: 2 });
  expect(r.status).toBe("done");
  // The student opens another workbook in the same window.
  await page.evaluate(() => {
    window.__mockApp!.replies.sheets_pick_open = { token: "tok-other" };
  });
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await fileCommand(frame, "Open");
  await frame.getByRole("button", { name: "Don't save" }).click();
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "sheets_open" && c.args.token === "tok-other")).toBe(true);
  const before = await book(page);
  const u = await invoke(page, 0, undo, { token: r.undoToken! });
  expect(u.status).toBe("refused");
  expect(await book(page)).toEqual(before);
});

test("an_editor_refuses_an_undo_token_it_did_not_issue", async ({ page }) => {
  // Two tabs of each kind. The second one is offered what the first was given
  // (a tab number is used again, so agentd may ask the wrong tab): it says no
  // and changes nothing, and the first still takes its own change back.
  await mount(page);
  const kinds = [
    { kind: "document", namespace: "doc", verb: "doc.insert_text", params: { text: "Water" }, prefix: "doc" },
    { kind: "spreadsheet", namespace: "sheet", verb: "sheet.insert_row", params: { above: 2 }, prefix: "sheet" },
    { kind: "presentation", namespace: "slides", verb: "slides.add_slide", params: {}, prefix: "slides" },
  ] as const;
  for (const [i, k] of kinds.entries()) {
    const [first, second] = [2 * i, 2 * i + 1];
    await newTab(page, k.kind);
    const change = await verb(page, first, k.verb);
    const r = await invoke(page, first, change, k.params);
    expect(r.status, k.kind).toBe("done");
    // It can't be guessed, and no other page gives the same one.
    expect(r.undoToken, k.kind).toMatch(new RegExp(`^${k.prefix}-[0-9a-f]{32}-[0-9]+$`));
    await newTab(page, k.kind);
    const undo = await verb(page, second, `${k.namespace}.undo`);
    // The second has a change of its own that its first token would name.
    const own = await invoke(page, second, await verb(page, second, k.verb), k.params);
    expect(own.undoToken, k.kind).not.toBe(r.undoToken);
    const frames = page.locator("iframe.editor");
    const shown = async () => [
      await frames.nth(first).contentFrame().locator(".ProseMirror, .sorter-item").allTextContents(),
      await frames.nth(second).contentFrame().locator(".ProseMirror, .sorter-item").allTextContents(),
      await book(page),
    ];
    const before = await shown();
    const writes = async () => (await appCalls(page)).filter((c) => c.call === "sheets_apply").length;
    const wrote = await writes();
    for (const token of [r.undoToken!, `${k.prefix}-1`, `${k.prefix}-${"0".repeat(32)}-1`, ""]) {
      expect((await invoke(page, second, undo, { token })).status, `${k.kind} "${token}"`).toBe("refused");
    }
    expect(await shown(), k.kind).toEqual(before);
    expect(await writes(), k.kind).toBe(wrote);
    // The issuers still know their own. The mock's tabs share one workbook, so
    // the newer change goes back first.
    expect((await invoke(page, second, undo, { token: own.undoToken! })).status, k.kind).toBe("done");
    expect((await invoke(page, first, await verb(page, first, `${k.namespace}.undo`), { token: r.undoToken! })).status, k.kind).toBe("done");
  }
});

/** Opens another workbook in the same tab, over the unsaved one. */
async function openOver(page: Page) {
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await fileCommand(frame, "Open");
  await frame.getByRole("button", { name: "Don't save" }).click();
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "sheets_open" && c.args.token === "tok-other")).toBe(true);
}

test("a_row_insert_that_finds_a_newer_file_says_what_the_student_typed_is_gone", async ({ page }) => {
  await mount(page);
  await openBook(page);
  const insertRow = await verb(page, 0, "sheet.insert_row");
  // The page's own look has been answered "off", so the next one is the verb's.
  const looks = async () => (await appCalls(page)).filter((c) => c.call === "sheets_look").length;
  await expect.poll(looks).toBe(1);
  await page.evaluate(() => {
    const m = window.__mockApp!;
    m.replies.sheets_look = { state: "reloaded", open: true, book: 1, name: "Marks", saved: true, dirty: false, sheets: [{ name: "Sheet1", rows: 4, cols: 2 }] };
    m.delays.sheets_look = 1500;
  });
  const asked = await begin(page, 0, insertRow, { above: 2 });
  await expect.poll(looks).toBe(2);
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await frame.getByRole("grid").focus();
  await page.keyboard.type("7");
  await page.keyboard.press("Enter");
  expect((await answered(page, asked)).status).toBe("refused");
  await expect(frame.getByText("What you typed just now wasn't kept.")).toBeVisible();
});

for (const slow of ["sheets_window", "sheets_open"] as const) {
  for (const id of ["sheet.undo", "sheet.set_cell", "sheet.insert_row"] as const) {
    test(`a_sheet_verb_never_writes_into_a_workbook_opened_meanwhile (${id}, slow ${slow})`, async ({ page }) => {
      // The other workbook holds the same cells, so what they hold can't tell
      // the two apart. With slow reads it is opened while the verb reads; with
      // a slow answer the host has it open before the page shows it.
      await mount(page);
      await openBook(page);
      const action = await verb(page, 0, id);
      const r = await invoke(page, 0, await verb(page, 0, "sheet.insert_row"), { above: 2 });
      expect(r.status).toBe("done");
      const params: Record<string, string | number> =
        id === "sheet.undo" ? { token: r.undoToken! } : id === "sheet.set_cell" ? { cell: "B3", value: "99" } : { above: 2 };
      await page.evaluate((call) => {
        window.__mockApp!.replies.sheets_pick_open = { token: "tok-other" };
        window.__mockApp!.delays[call] = 3000;
      }, slow);
      const before = await book(page);
      let request: number;
      if (slow === "sheets_window") {
        request = await begin(page, 0, action, params);
        await openOver(page);
      } else {
        await openOver(page);
        request = await begin(page, 0, action, params);
      }
      const answer = await answered(page, request);
      expect(answer.status, answer.message).toBe("refused");
      expect(await book(page)).toEqual(before);
      // Nor is the workbook shown now called changed.
      await page.waitForTimeout(3100);
      await expect(page.getByRole("tab", { name: "Marks.pikkosheet", exact: true })).toBeVisible();
    });
  }
}

type Held = Window & { __letGo?: () => void };

/** Holds the next `call` until `letGo`: "asked" before the host does anything,
 * "done" once it has and the page hasn't heard. */
async function hold(page: Page, call: string, when: "asked" | "done") {
  await page.evaluate(
    ([name, at]) => {
      const pikko = (window as unknown as { webkit: { messageHandlers: { pikko: { postMessage(m: string): Promise<unknown> } } } }).webkit.messageHandlers.pikko;
      const send = pikko.postMessage.bind(pikko);
      const gate = () => new Promise<void>((ok) => ((window as Held).__letGo = ok));
      pikko.postMessage = async (m) => {
        if ((JSON.parse(m) as { body: { call: string } }).body.call !== name) return send(m);
        pikko.postMessage = send;
        if (at === "asked") await gate();
        const answer = await send(m);
        if (at === "done") await gate();
        return answer;
      };
    },
    [call, when] as const,
  );
}
const held = (page: Page) => page.waitForFunction(() => (window as Held).__letGo !== undefined);
const letGo = (page: Page) =>
  page.evaluate(() => {
    const w = window as Held;
    w.__letGo!();
    delete w.__letGo;
  });

for (const id of ["sheet.set_cell", "sheet.insert_row", "sheet.undo"] as const) {
  test(`a_sheet_verb_is_refused_while_the_host_still_reads_the_next_workbook (${id})`, async ({ page }) => {
    await mount(page);
    await openBook(page);
    const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
    const r = await invoke(page, 0, await verb(page, 0, "sheet.set_cell"), { cell: "B3", value: "36" });
    expect(r.status).toBe("done");
    await frame.getByRole("button", { name: "Save", exact: true }).click();
    await expect(frame.getByText("Saved.")).toBeVisible();
    // Nothing unsaved: nothing is asked. The host holds this one until it has read the next.
    await page.evaluate(() => (window.__mockApp!.replies.sheets_pick_open = { token: "tok-other" }));
    await hold(page, "sheets_open", "asked");
    await fileCommand(frame, "Open");
    await held(page);
    const before = await book(page);
    const params: Record<string, string | number> =
      id === "sheet.undo" ? { token: r.undoToken! } : id === "sheet.set_cell" ? { cell: "B2", value: "99" } : { above: 2 };
    const answer = await invoke(page, 0, await verb(page, 0, id), params);
    expect(answer.status, answer.message).toBe("refused");
    expect(await book(page)).toEqual(before);
    await letGo(page);
    await expect(frame.getByText("Opening…")).toHaveCount(0);
    // It takes verbs again.
    expect((await invoke(page, 0, await verb(page, 0, "sheet.set_cell"), { cell: "B2", value: "99" })).status).toBe("done");
  });
}

for (const k of [
  { id: "doc.set_style", params: { style: "heading1" } },
  { id: "doc.insert_text", params: { text: "Water" } },
]) {
  test(`a_doc_verb_is_not_done_before_the_first_document_shows (${k.id})`, async ({ page }) => {
    await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: `window.__pikkoDocsBody = ${JSON.stringify(doc("First"))};` }));
    await mount(page, null, { docs_new: { name: "Untitled", saved: false, body_url: "/__fixture/first.js" } });
    await hold(page, "docs_recover_find", "asked");
    await newTab(page, "document");
    await held(page);
    const action = await verb(page, 0, k.id);
    expect((await invoke(page, 0, action, k.params)).status).toBe("refused");
    await letGo(page);
    await expect(page.frameLocator('iframe[title^="Document"]').locator(".ProseMirror")).toHaveText("First");
    expect((await invoke(page, 0, action, k.params)).status).toBe("done");
  });
}

test("a_doc_verb_waits_for_a_look_that_may_reload_the_document", async ({ page }) => {
  for (const name of ["First", "Second"]) {
    await page.route(`**/__fixture/${name}.js`, (r) => r.fulfill({ contentType: "text/javascript", body: `window.__pikkoDocsBody = ${JSON.stringify(doc(name))};` }));
  }
  await mount(page, null, { docs_new: { name: "Untitled", saved: true, body_url: "/__fixture/First.js" }, docs_look: { state: "same" } });
  await newTab(page, "document");
  const text = page.frameLocator('iframe[title^="Document"]').locator(".ProseMirror");
  await expect(text).toHaveText("First");
  const insert = await verb(page, 0, "doc.insert_text");
  // The host has read the file's newer version; the page hasn't heard.
  await hold(page, "docs_look", "done");
  await page.evaluate(() => (window.__mockApp!.replies.docs_look = { state: "reloaded", name: "Untitled", saved: true, body_url: "/__fixture/Second.js" }));
  await held(page);
  await page.evaluate(() => (window.__mockApp!.replies.docs_look = { state: "same" }));
  const asked = await begin(page, 0, insert, { text: "Water" });
  await page.waitForTimeout(300);
  await letGo(page);
  // It waited for the look, and meant the version that went: it is never
  // called done, and nothing of it is in the one shown now (as in Sheets).
  expect((await answered(page, asked)).status).toBe("refused");
  await expect(text).toContainText("Second");
  await expect(text).not.toContainText("Water");
  // On the version shown now it goes through.
  expect((await invoke(page, 0, insert, { text: "Water" })).status).toBe("done");
  await expect(text).toContainText("Water");
});

test("a_change_under_way_is_asked_about_before_another_workbook_opens", async ({ page }) => {
  await mount(page);
  await openBook(page);
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  const setCell = await verb(page, 0, "sheet.set_cell");
  await page.evaluate(() => (window.__mockApp!.replies.sheets_pick_open = { token: "tok-other" }));
  await hold(page, "sheets_apply", "done");
  const asked = await begin(page, 0, setCell, { cell: "B2", value: "99" });
  await held(page);
  await fileCommand(frame, "Open");
  await page.waitForTimeout(300);
  await letGo(page);
  expect((await answered(page, asked)).status).toBe("done");
  await expect(frame.getByRole("alertdialog", { name: "Save your changes?" })).toBeVisible();
  expect((await appCalls(page)).filter((c) => c.call === "sheets_open")).toHaveLength(0);
});

test("a_change_to_a_version_that_went_meanwhile_is_never_called_done", async ({ page }) => {
  await mount(page, { ...marks(), look: "ask" });
  await openBook(page);
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  const setCell = await verb(page, 0, "sheet.set_cell");
  await hold(page, "sheets_apply", "done");
  const asked = await begin(page, 0, setCell, { cell: "B2", value: "99" });
  await held(page);
  await frame.getByRole("button", { name: "Use the other version" }).click();
  await expect(frame.getByText("Opened the other version.")).toBeVisible();
  await letGo(page);
  expect((await answered(page, asked)).status).toBe("refused");
});

test("a_change_a_reload_is_about_to_replace_is_never_called_done", async ({ page }) => {
  await mount(page, marks(), { sheets_look: { state: "same" } });
  await openBook(page);
  const setCell = await verb(page, 0, "sheet.set_cell");
  // The host is reading the file's newer version, and still holds this one.
  await hold(page, "sheets_look", "asked");
  await held(page);
  const asked = await begin(page, 0, setCell, { cell: "B2", value: "99" });
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_apply").length).toBe(1);
  await page.waitForTimeout(300);
  await page.evaluate(() => {
    window.__mockApp!.replies.sheets_look = { state: "reloaded", open: true, book: 99, name: "Marks", saved: true, dirty: false, sheets: [{ name: "Sheet1", rows: 4, cols: 2 }] };
  });
  await letGo(page);
  expect((await answered(page, asked)).status).toBe("refused");
  await expect(page.frameLocator('iframe[title^="Spreadsheet"]').getByText("What you typed just now wasn't kept.")).toBeVisible();
});

/** A run of plain text, and a document of one paragraph, as a body holds them. */
const SLOW_URL = "/__fixture/slow.js";
const doc = (text: string) => ({ format_version: 1, title: "", page: "A4", blocks: [{ type: "paragraph", align: "Left", runs: [run(text)] }] });

for (const k of [
  { kind: "document", frame: "Document", ns: "docs", change: "doc.insert_text", params: { text: "Water" }, undo: "doc.undo", global: "__pikkoDocsBody", body: doc("Second") },
  {
    kind: "presentation",
    frame: "Presentation",
    ns: "slides",
    change: "slides.add_slide",
    params: {},
    undo: "slides.undo",
    global: "__pikkoSlidesBody",
    body: { ...DECK, slides: [{ ...DECK.slides[0], title: [run("Second")] }] },
  },
] as const) {
  test(`a_verb_is_refused_while_another_${k.kind}_loads`, async ({ page }) => {
    // The host has the next file open; its body is still on its way here.
    let arrive = () => {};
    const gate = new Promise<void>((ok) => (arrive = ok));
    await page.route(`**${SLOW_URL}`, async (r) => {
      await gate;
      await r.fulfill({ contentType: "text/javascript", body: `window.${k.global} = ${JSON.stringify(k.body)};` });
    });
    await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: `window.__pikkoDocsBody = ${JSON.stringify(doc("First"))};` }));
    await mount(page);
    await page.evaluate(
      ([ns, url]) => {
        const replies = window.__mockApp!.replies;
        replies.docs_new = { name: "Untitled", saved: false, body_url: "/__fixture/first.js" };
        replies[`${ns}_pick_open`] = { token: "tok-next" };
        replies[`${ns}_open`] = { name: "Next", saved: true, body_url: url };
      },
      [k.ns, SLOW_URL],
    );
    await newTab(page, k.kind);
    const frame = page.frameLocator(`iframe[title^="${k.frame}"]`);
    const change = await verb(page, 0, k.change);
    const undo = await verb(page, 0, k.undo);
    const r = await invoke(page, 0, change, k.params);
    expect(r.status).toBe("done");
    await fileCommand(frame, "Open");
    await frame.getByRole("button", { name: "Don't save" }).click();
    await expect.poll(async () => (await appCalls(page)).some((c) => c.call === `${k.ns}_open`)).toBe(true);
    // Taken back on the old one it would be lost with it; nor is it changed.
    const asked = await begin(page, 0, undo, { token: r.undoToken! });
    // Said while the helper still listens: it waits 2 s for an answer.
    await page.waitForFunction((id) => window.__mockApp!.calls.some((c) => c.call === "pap_result" && c.args.result.requestId === id), asked, { timeout: 1700 });
    expect((await answered(page, asked)).status).toBe("refused");
    expect((await invoke(page, 0, change, k.params)).status).toBe("refused");
    // One asked just before the load ends isn't done to the next file.
    const late = await begin(page, 0, change, k.params);
    arrive();
    expect((await answered(page, late)).status).toBe("refused");
    await expect(page.getByRole("tab", { name: "Next", exact: true })).toBeVisible();
    await expect(frame.getByText("Water")).toHaveCount(0);
    // It takes verbs again.
    expect((await invoke(page, 0, change, k.params)).status).toBe("done");
  });
}

for (const k of [
  { kind: "document", frame: "Document", ns: "docs", change: "doc.insert_text", params: { text: "Water" }, undo: "doc.undo", first: `window.__pikkoDocsBody = ${JSON.stringify(doc("First"))};` },
  { kind: "presentation", frame: "Presentation", ns: "slides", change: "slides.add_slide", params: {}, undo: "slides.undo", first: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` },
] as const) {
  test(`a_verb_is_refused_when_the_${k.kind}_opened_cannot_be_shown`, async ({ page }) => {
    await page.route("**/__fixture/first.js", (r) => r.fulfill({ contentType: "text/javascript", body: k.first }));
    await page.route("**/__fixture/lost.js", (r) => r.fulfill({ status: 404, contentType: "text/plain", body: "" }));
    await mount(page);
    await page.evaluate((ns) => {
      const replies = window.__mockApp!.replies;
      replies[`${ns}_new`] = { name: "Untitled", saved: false, body_url: "/__fixture/first.js" };
      replies[`${ns}_pick_open`] = { token: "tok-next" };
      replies[`${ns}_open`] = { name: "Next", saved: true, body_url: "/__fixture/lost.js" };
    }, k.ns);
    await newTab(page, k.kind);
    const frame = page.frameLocator(`iframe[title^="${k.frame}"]`);
    const change = await verb(page, 0, k.change);
    const undo = await verb(page, 0, k.undo);
    const r = await invoke(page, 0, change, k.params);
    expect(r.status).toBe("done");
    await fileCommand(frame, "Open");
    await frame.getByRole("button", { name: "Don't save" }).click();
    await expect(frame.getByText(/isn't available any more/)).toBeVisible();
    expect((await invoke(page, 0, change, k.params)).status).toBe("refused");
    expect((await invoke(page, 0, undo, { token: r.undoToken! })).status).toBe("refused");
  });
}

for (const k of [
  { kind: "presentation", change: "slides.add_slide", params: {}, undo: "slides.undo", end: "slides_save_end", frame: "Presentation" },
  { kind: "spreadsheet", change: "sheet.set_cell", params: { cell: "C1", value: "x" }, undo: "sheet.undo", end: "sheets_save", frame: "Spreadsheet" },
] as const) {
  test(`an_undo_during_a_save_is_still_unsaved (${k.kind})`, async ({ page }) => {
    await mount(page);
    await page.evaluate((end) => {
      const m = window.__mockApp!;
      Object.assign(m.replies, { slides_save_as: { name: "Talk" }, slides_save_begin: { upload: 1 }, slides_save_end: { name: "Talk" } });
      m.delays[end] = 2000;
    }, k.end);
    await newTab(page, k.kind);
    const r = await invoke(page, 0, await verb(page, 0, k.change), k.params);
    expect(r.status).toBe("done");
    const undo = await verb(page, 0, k.undo);
    const frame = page.frameLocator(`iframe[title^="${k.frame}"]`);
    await frame.getByRole("button", { name: "Save", exact: true }).click();
    await expect.poll(async () => (await appCalls(page)).some((c) => c.call === k.end)).toBe(true);
    expect((await invoke(page, 0, undo, { token: r.undoToken! })).status).toBe("done");
    await expect(frame.getByText("Saved.")).toBeVisible();
    await expect(page.getByRole("tab", { name: /\(not saved\)/ })).toBeVisible();
  });
}

/** Marks, plus `more`. */
const marksWith = (more: Partial<MockBook>): MockBook => ({ ...marks(), ...more });

test("insert_row_refuses_what_it_cannot_move", async ({ page }) => {
  // Each case: the book, and what the refusal tells the agent.
  const cases: [string, MockBook, string][] = [
    ["chart", marksWith({ charts: 1 }), "This sheet has a chart, so I can't insert rows safely yet."],
    // The module sends a chart's numbers, not its ranges: one on another sheet may plot this one.
    [
      "chart on another sheet",
      marksWith({ others: [{ name: "Graphs", cells: {}, charts: 1 }] }),
      "Another sheet has a chart, which may use this sheet, so I can't insert rows safely yet.",
    ],
    ["3D reference", marksWith({ cells: { ...marks().cells, C1: "=SUM(Sheet1:Sheet2!B2)" } }), "names sheets in a way I can't read safely"],
    [
      "name past ASCII without quotes",
      marksWith({ cells: { ...marks().cells, C1: "=Fées!A1*2" }, others: [{ name: "Fées", cells: { A1: "5" } }] }),
      "names sheets in a way I can't read safely",
    ],
    [
      "3D reference on another sheet",
      marksWith({ others: [{ name: "Totals", cells: { A1: "=SUM(Sheet1:Sheet1!B2:B3)" } }] }),
      "names sheets in a way I can't read safely",
    ],
    [
      "other sheet",
      marksWith({ others: [{ name: "Totals", cells: { A1: "=Sheet1!B2*2" } }] }),
      "Another sheet's formulas use this sheet, so I can't insert rows safely yet.",
    ],
    [
      "whole rows",
      marksWith({ cells: { ...marks().cells, C1: "=SUM(2:3)" } }),
      "A formula in this sheet uses whole rows (like 5:7), so I can't insert rows safely yet.",
    ],
    // B4's total would move onto B5, an empty cell formatted as a percent.
    ["format of an empty cell", marksWith({ formats: { B5: "percent" } }), "format"],
  ];
  for (const [name, b, message] of cases) {
    await mount(page, b);
    await newTab(page, "spreadsheet");
    const insertRow = await verb(page, 0, "sheet.insert_row");
    const before = await book(page);
    const r = await invoke(page, 0, insertRow, { above: 3 });
    expect(r.status, name).toBe("refused");
    expect(r.message, name).toContain(message);
    expect(r.undoToken, name).toBeUndefined();
    expect(await book(page), name).toEqual(before);
    expect((await appCalls(page)).filter((c) => c.call === "sheets_apply"), name).toEqual([]);
  }
});

test("insert_row_is_refused_when_the_sheet_changed_while_it_was_read", async ({ page }) => {
  // Reading the sheet takes a while; the student commits a cell meanwhile,
  // so the plan made from what was read is not written over it.
  await mount(page, marksWith({ windowDelayMs: 1500 }));
  await newTab(page, "spreadsheet");
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await expect(frame.locator('[data-cell="A3"]')).toHaveText("Ravi");
  const insertRow = await verb(page, 0, "sheet.insert_row");
  const requestId = nextRequest++;
  await emitApp(page, { event: "pap_invoke", tab: 0, data: { requestId, action: insertRow, params: { above: 3 }, deadlineUnixMs: String(Date.now() + 20_000) } });
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_window").length).toBeGreaterThan(0);
  await frame.locator('[data-cell="C3"]').click();
  await page.keyboard.type("late");
  await page.keyboard.press("Enter");
  let result: PapPageResult | undefined;
  await expect
    .poll(async () => {
      const r = (await appCalls(page)).find((c) => c.call === "pap_result" && c.args.result.requestId === requestId);
      result = r?.call === "pap_result" ? r.args.result : undefined;
      return result !== undefined;
    }, { timeout: 15_000 })
    .toBe(true);
  expect(result!.status).toBe("refused");
  expect(result!.message).toContain("changed while I was reading it");
  expect(await book(page)).toEqual({ ...marks().cells, C3: "late" });
});

/** Starts insert_row above row 3 with every window read taking 1.5 s, runs
 * `meanwhile` while it reads, and returns its result. */
async function insertRowWhile(page: Page, meanwhile: () => Promise<void>): Promise<PapPageResult> {
  const insertRow = await verb(page, 0, "sheet.insert_row");
  const requestId = nextRequest++;
  await emitApp(page, { event: "pap_invoke", tab: 0, data: { requestId, action: insertRow, params: { above: 3 }, deadlineUnixMs: String(Date.now() + 20_000) } });
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_window").length).toBeGreaterThan(0);
  await meanwhile();
  let result: PapPageResult | undefined;
  await expect
    .poll(async () => {
      const r = (await appCalls(page)).find((c) => c.call === "pap_result" && c.args.result.requestId === requestId);
      result = r?.call === "pap_result" ? r.args.result : undefined;
      return result !== undefined;
    }, { timeout: 15_000 })
    .toBe(true);
  return result!;
}

test("insert_row_reads_again_before_writing", async ({ page }) => {
  // The workbook changed under the page (not by its own edits): the cells
  // the plan would write are read again and differ, so nothing is written.
  await mount(page, marksWith({ windowDelayMs: 1500 }));
  await newTab(page, "spreadsheet");
  const changed = await insertRowWhile(page, () =>
    page.evaluate(() => {
      window.__mockApp!.book!.cells.B3 = "36";
    }),
  );
  expect(changed.status).toBe("refused");
  expect(changed.message).toContain("changed while I was reading it");
  expect(await book(page)).toEqual({ ...marks().cells, B3: "36" });
  expect((await appCalls(page)).filter((c) => c.call === "sheets_apply")).toEqual([]);

  // Another window saved the file meanwhile: the host's look says so.
  const onDisk = await insertRowWhile(page, () =>
    page.evaluate(() => {
      window.__mockApp!.book!.look = "ask";
    }),
  );
  expect(onDisk.status).toBe("refused");
  expect(onDisk.message).toContain("changed on disk");
  expect((await appCalls(page)).filter((c) => c.call === "sheets_apply")).toEqual([]);
});

test("set_cell_refuses_a_value_longer_than_a_cell_holds", async ({ page }) => {
  await mount(page);
  await newTab(page, "spreadsheet");
  const setCell = await verb(page, 0, "sheet.set_cell");
  const r = await invoke(page, 0, setCell, { cell: "C1", value: "x".repeat(32_768) });
  expect(r.status).toBe("refused");
  expect(r.message).toContain("32,767");
  expect((await book(page)).C1).toBeUndefined();
  expect((await invoke(page, 0, setCell, { cell: "C1", value: "x".repeat(32_767) })).status).toBe("done");
});

test("names_past_the_last_column_and_other_refusal_checks", () => {
  // XYZ is past XFD, the last column, so XYZ2023 is a name and stays; TAX
  // is a real column, so TAX2023 is a cell and moves, as a spreadsheet reads it.
  expect(shiftRefs("=XYZ2023+A5", 2, "Sheet1")).toBe("=XYZ2023+A6");
  expect(shiftRefs("=TAX2023", 2, "Sheet1")).toBe("=TAX2024");
  expect(shiftRefs("=A9999999", 0, "Sheet1")).toBe("=A9999999");

  expect(namesSheet("=Sheet1!B2*2", "Sheet1")).toBe(true);
  expect(namesSheet("='My marks'!B2", "My marks")).toBe(true);
  expect(namesSheet("=sheet1!B2", "Sheet1")).toBe(true);
  expect(namesSheet('="Sheet1!B2"', "Sheet1")).toBe(false);
  expect(namesSheet("=Other!B2", "Sheet1")).toBe(false);
  expect(namesSheet("Sheet1!B2", "Sheet1")).toBe(false);

  // A 3D reference, or a name this reader can't read, is no name it can be sure of.
  expect(sheetNamesIn("=Sheet1!A1+'It''s'!B2")).toEqual(["Sheet1", "It's"]);
  expect(sheetNamesIn("=SUM(Sheet1:Sheet3!A1)")).toBeNull();
  expect(sheetNamesIn("=SUM('Sheet1:Sheet3'!A1)")).toBeNull();
  expect(sheetNamesIn("=Fées!A1")).toBeNull();
  expect(sheetNamesIn("='Fées'!A1")).toEqual(["Fées"]);
  expect(sheetNamesIn('="Fées!A1"')).toEqual([]);
  expect(namesSheet("=SUM(Other:Last!A1)", "Sheet1")).toBe(true);
  expect(insertRowPlan([{ row: 4, col: 0, input: "=SUM(Sheet1:Sheet2!A1)" }], 1, "Sheet1")).toHaveProperty("error");

  expect(hasRowRange("=SUM(5:7)")).toBe(true);
  expect(hasRowRange("=SUM($5:$7)")).toBe(true);
  expect(hasRowRange("=SUM(Other!5:7)")).toBe(true);
  expect(hasRowRange("=SUM(A5:B7)")).toBe(false);
  expect(hasRowRange('=IF(A1="5:7",1,0)')).toBe(false);
  expect(hasRowRange("5:7")).toBe(false);

  // A formatted cell is sent even when empty; a moved cell may not land on it.
  const onFormat = insertRowPlan(
    [
      { row: 1, col: 0, input: "Rent", style: "general" },
      { row: 2, col: 0, input: "", style: "percent" },
    ],
    1,
    "Sheet1",
  );
  expect(onFormat).toHaveProperty("error");
});

const STARTED_AGAIN = [
  {
    kind: "doc",
    held: {
      docs_recover_find: { found: false, own: true },
      docs_recover_take: { name: "Plan", saved: true, resumed: true, body_url: "/__fixture/plan.js" },
    },
    says: "docs_recover_take",
  },
  {
    kind: "sheet",
    held: { sheets_current: { open: true, book: 1, name: "Plan", saved: true, dirty: false, sheets: [{ name: "Sheet1", rows: 1, cols: 1 }] } },
    says: "sheets_current",
  },
] as const;

for (const e of STARTED_AGAIN) {
  for (const token of ["tok-held", undefined]) {
    test(`${e.kind}: a page that starts again names ${token ? "the file it holds" : "no file when it holds none"}`, async ({ page }) => {
      const body = { format_version: 1, title: "", page: "A4", blocks: [{ type: "paragraph", align: "Left", runs: [run("Kept")] }] };
      await page.route("**/__fixture/plan.js", (r) =>
        r.fulfill({ contentType: "text/javascript", body: `window.__pikkoDocsBody = ${JSON.stringify(body)};` }),
      );
      const held: Record<string, object> = e.held;
      await mount(page, null, { ...held, [e.says]: { ...held[e.says], ...(token ? { token } : {}) } });
      // Its window was started for another file than the one it had open last.
      await emitApp(page, { event: "office_open", data: { open: [{ kind: e.kind, token: "tok-launched", name: "First" }] } });
      await expect(page.getByRole("tab", { name: /Plan/ })).toBeVisible();
      await waitKeys(page, 0, ["save"]);
      await expect
        .poll(async () => {
          const last = (await framesOf(page, 0)).filter((f) => f.kind === "snapshot").at(-1);
          return last?.kind === "snapshot" ? (last.documents ?? []) : null;
        })
        .toEqual(token ? [token] : []);
    });
  }
}
