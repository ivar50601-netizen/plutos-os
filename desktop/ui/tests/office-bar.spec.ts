// The one toolbar Docs, Sheets and Slides share: the same buttons in the same
// order, one tab stop, everything else under Export or More, and nothing an
// editor could do before is gone. The three windows are drawn with files that
// hold something, as in the design. The host is src/lib/mock-appbridge.ts.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, fileCommand, mountApp, pickFrom } from "./harness";
import { PALETTE } from "../src/apps/slides/types";

const run = (text: string, bold = false) => ({ text, bold, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const para = (text: string) => ({ type: "paragraph", align: "Left", runs: [run(text)] });
const PLAN = {
  format_version: 1,
  title: "",
  page: "A4",
  blocks: [
    { type: "heading", level: 1, runs: [run("Bakery plan")] },
    para("We open on Saturday 6 March with six breads and two cakes. The first month is about learning what sells, so we bake small batches twice a day."),
    { type: "heading", level: 2, runs: [run("What we bake first")] },
    para("Sourdough, seeded rye and focaccia."),
  ],
};
const DECK = {
  format_version: 1,
  title: "",
  theme: "Plain",
  slides: [
    { layout: "Title", title: [run("Opening day")], body: [[run("Saturday 6 March")]], right: [], image: null, notes: "" },
    {
      layout: "TitleBody",
      title: [run("What we bake first")],
      body: [[run("Sourdough, 24 loaves a day")], [run("Seeded rye, 12 loaves a day")], [run("Focaccia, 10 trays a day")]],
      right: [],
      image: null,
      notes: "Say why we start small.",
    },
  ],
};
const ROWS = [
  ["Bread", "January", "February", "March"],
  ["Sourdough", "420", "510", "640"],
  ["Seeded rye", "180", "240", "260"],
  ["Focaccia", "150", "190", "230"],
  ["Buns", "300", "340", "410"],
];
const CELLS = ROWS.flatMap((r, row) =>
  r.map((input, col) => ({ sheet: 0, row, col, shown: input, input, fmt: "general", bold: row === 0, kind: row > 0 && col > 0 ? "num" : "text" })),
);

const FILES = {
  doc: { name: "Bakery plan", token: "a".repeat(32), title: "Document", bar: "Document" },
  sheet: { name: "March orders", token: "b".repeat(32), title: "Spreadsheet", bar: "Workbook" },
  slides: { name: "Opening day", token: "c".repeat(32), title: "Presentation", bar: "Deck" },
} as const;
type Kind = keyof typeof FILES;
const KINDS = Object.keys(FILES) as Kind[];

const editor = (page: Page, kind: Kind) => page.frameLocator(`iframe[title^="${FILES[kind].title}"]`);
const bar = (page: Page, kind: Kind) => editor(page, kind).getByRole("toolbar", { name: FILES[kind].bar, exact: true });
const key = (page: Page, kind: Kind, name: string) => bar(page, kind).getByRole("button", { name, exact: true });
const calls = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name) as unknown as { args: Record<string, unknown> }[];

/** Office with one file open, drawn. */
async function open(page: Page, kind: Kind, extra: Record<string, unknown> = {}) {
  const body = (name: string, what: unknown) => ({ contentType: "text/javascript", body: `window.${name} = ${JSON.stringify(what)};` });
  await page.route("**/__fixture/plan.js", (r) => r.fulfill(body("__pikkoDocsBody", PLAN)));
  await page.route("**/__fixture/deck.js", (r) => r.fulfill(body("__pikkoSlidesBody", DECK)));
  const f = FILES[kind];
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      docs_open: { name: f.name, saved: true, body_url: "/__fixture/plan.js" },
      sheets_current: { open: false },
      sheets_open: { open: true, book: 1, name: f.name, saved: true, dirty: false, sheets: [{ name: "Sheet1", rows: 5, cols: 4 }] },
      sheets_window: { cells: CELLS },
      sheets_charts: { charts: [] },
      slides_open: { name: f.name, saved: true, body_url: "/__fixture/deck.js" },
      ...extra,
    },
  });
  await expect.poll(async () => (await calls(page, "office_dirty")).length).toBeGreaterThan(0);
  await emitApp(page, { event: "office_open", data: { open: [{ token: f.token, name: f.name, kind }], new: null } });
  await expect(editor(page, kind).locator(".edbar-name")).toHaveText(f.name);
  if (kind === "doc") await expect(editor(page, kind).locator(".ProseMirror")).toContainText("six breads");
  if (kind === "sheet") await expect(editor(page, kind).locator('[data-cell="B2"]')).toHaveText("420");
  if (kind === "slides") await expect(editor(page, kind).locator(".sorter-item")).toHaveCount(2);
}

const serious = async (page: Page, kind: Kind) =>
  (await new AxeBuilder({ page }).include({ fromFrames: [`iframe[title^="${FILES[kind].title}"]`, ".edbar"] }).analyze()).violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => v.id);

const NAMES: Record<Kind, string[]> = {
  doc: ["Undo", "Redo", "Bold", "Italic", "Underline", "Align", "Bulleted list", "Insert table", "Insert picture", "Export", "Ask Plutos", "Save", "More"],
  sheet: ["Undo", "Redo", "Sum", "Charts", "Export", "Ask Plutos", "Save", "More"],
  slides: ["Undo", "Redo", "Present", "Export", "Save", "More"],
};
const MORE: Record<Kind, string[]> = {
  doc: ["New", "Open", "Save as", "Edit in OnlyOffice", "Link", "Font", "Text size", "Text colour", "Numbered list", "Page break", "Close"],
  sheet: ["New", "Open", "Save as", "Edit in OnlyOffice", "Close"],
  slides: ["New", "Open", "From a document", "Edit in OnlyOffice", "Present from here"],
};
const OFFERED = { docs_edit_in_only_office: { available: true }, sheets_edit_in_only_office: { available: true }, slides_edit_in_only_office: { available: true } };

for (const kind of KINDS) {
  test(`${kind}: the bar has the shared buttons in order, and the rest under Export and More`, async ({ page }) => {
    await open(page, kind, OFFERED);
    const names = await bar(page, kind).getByRole("button").evaluateAll((all) => all.map((b) => b.getAttribute("aria-label") ?? b.textContent?.trim()));
    expect(names).toEqual(NAMES[kind]);
    // Save is the one blue button.
    const blue = await bar(page, kind).getByRole("button").evaluateAll((all) =>
      all.filter((b) => getComputedStyle(b).backgroundColor === "rgb(31, 79, 196)").map((b) => b.textContent?.trim()),
    );
    expect(blue).toEqual(["Save"]);
    expect(await serious(page, kind)).toEqual([]);
    // One row in the window's usual size, and at the smallest it opens at.
    for (const width of [1200, 960]) {
      await page.setViewportSize({ width, height: 640 });
      expect((await editor(page, kind).locator(".edbar").boundingBox())!.height, `${width} wide`).toBeLessThan(56);
    }
    await key(page, kind, "More").click();
    const more = editor(page, kind).getByRole("menu", { name: "More" });
    await expect.poll(() => more.getByRole("menuitem").evaluateAll((all) => all.map((b) => (b.querySelector(".menu-label") ?? b).textContent))).toEqual(MORE[kind]);
    expect(await serious(page, kind)).toEqual([]);
    await page.keyboard.press("Escape");
    await expect(key(page, kind, "More")).toBeFocused();
    await key(page, kind, "Export").click();
    await expect(editor(page, kind).getByRole("menu", { name: "Export" }).getByRole("menuitem")).toHaveCount(2);
    // A press anywhere else closes it.
    await editor(page, kind).locator(".edfoot").click();
    await expect(editor(page, kind).getByRole("menu")).toHaveCount(0);
  });

  test(`${kind}: the bar is one tab stop, and the arrow keys move along it`, async ({ page }) => {
    await open(page, kind);
    const stops = () =>
      bar(page, kind).locator('button[tabindex="0"], select[tabindex="0"]').evaluateAll((all) => all.map((b) => b.getAttribute("aria-label") ?? b.textContent?.trim()));
    expect(await stops()).toEqual(["Undo"]);
    const here = () => editor(page, kind).locator(":focus").evaluate((b) => b.getAttribute("aria-label") ?? b.textContent?.trim());
    await key(page, kind, "Undo").focus();
    await page.keyboard.press("End");
    expect(await here()).toBe("More");
    await page.keyboard.press("ArrowLeft");
    expect(await here()).toBe("Save");
    expect(await stops()).toEqual(["Save"]);
    await page.keyboard.press("Home");
    expect(await here()).toBe("Undo");
    // Through a choice as through a button: it isn't changed on the way.
    const count = await bar(page, kind).locator("button, select").count();
    const seen = new Set<string | null | undefined>();
    for (let i = 0; i < count; i++) {
      seen.add(await here());
      await page.keyboard.press("ArrowRight");
    }
    expect(seen.size).toBe(count);
    expect(await here()).toBe("Undo");
    await expect(page.getByRole("tab", { name: /not saved/ })).toHaveCount(0);
    // Right to left, the next one is to the left.
    await editor(page, kind).locator("html").evaluate((h) => h.setAttribute("dir", "rtl"));
    await page.keyboard.press("ArrowLeft");
    expect(await here()).toBe("Redo");
    // Esc gives the keyboard back to what is being edited.
    await page.keyboard.press("Escape");
    expect(await editor(page, kind).locator(":focus").evaluate((e) => e.closest(".edbar") !== null)).toBe(false);
  });

  test(`${kind}: the bar in high contrast, with large text and right to left`, async ({ page }) => {
    await open(page, kind);
    const html = editor(page, kind).locator("html");
    // What a11y.ts sets in the editor's page when the host says so.
    await html.evaluate((h) => {
      h.setAttribute("data-hc", "");
      h.style.setProperty("--text-scale", "1.5");
    });
    expect(await serious(page, kind)).toEqual([]);
    const outside = () =>
      editor(page, kind).locator(".edbar").evaluate((el) => {
        const w = el.getBoundingClientRect();
        return [...el.querySelectorAll("button, select, h1")].flatMap((b) => {
          const r = b.getBoundingClientRect();
          return r.left < w.left - 1 || r.right > w.right + 1 || r.bottom > w.bottom + 1 ? [b.getAttribute("aria-label") ?? b.textContent] : [];
        });
      });
    expect(await outside()).toEqual([]);
    await html.evaluate((h) => h.setAttribute("dir", "rtl"));
    expect(await outside()).toEqual([]);
    await key(page, kind, "More").click();
    const box = (await editor(page, kind).getByRole("menu").boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(1200);
  });

  test(`${kind}: Edit in OnlyOffice asks first, under the bar`, async ({ page }) => {
    await open(page, kind, OFFERED);
    await fileCommand(editor(page, kind), "Edit in OnlyOffice");
    const ask = editor(page, kind).getByRole("group", { name: "Edit in OnlyOffice" });
    await expect(ask).toContainText("This opens a copy in OnlyOffice.");
    await expect(ask.getByRole("button", { name: "Open a copy" })).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(ask).toHaveCount(0);
    await fileCommand(editor(page, kind), "Edit in OnlyOffice");
    await ask.getByRole("button", { name: "Open a copy" }).click();
    await expect(editor(page, kind).getByText("Opened a copy in OnlyOffice.")).toBeVisible();
  });
}

// ---- A choice in the bar (Pick.tsx) ----------------------------------------------------

/** The choice the keyboard is at, as a screen reader is told; null while closed. */
const atChoice = (page: Page, kind: Kind) =>
  editor(page, kind).locator(":focus").evaluate((b) => document.getElementById(b.getAttribute("aria-activedescendant") ?? "")?.textContent ?? null);

test("a choice: the keyboard opens it, moves in it, takes one and leaves it", async ({ page }) => {
  await open(page, "sheet");
  const pick = bar(page, "sheet").getByRole("combobox", { name: "Number format", exact: true });
  const list = editor(page, "sheet").getByRole("listbox", { name: "Number format", exact: true });
  const formats = async () => (await calls(page, "sheets_set_format")).length;
  const before = await formats();
  const press = async (key: string, at: string | null) => {
    await page.keyboard.press(key);
    await expect.poll(() => atChoice(page, "sheet"), key).toBe(at);
    await expect(pick).toBeFocused();
    await expect(pick).toHaveAttribute("aria-expanded", String(at !== null));
  };
  await pick.focus();
  for (const key of ["ArrowDown", "ArrowUp", "Enter", "Space"]) {
    await press(key, "General");
    await expect(list.getByRole("option")).toHaveCount(6);
    await press("Escape", null);
  }
  await press("ArrowDown", "General");
  await press("ArrowUp", "General");
  await press("ArrowDown", "Number (2 places)");
  await press("End", "Date");
  await press("ArrowDown", "Date");
  await press("ArrowLeft", "Date");
  await press("Home", "General");
  // A letter goes to the next choice that starts with it; more make a word.
  await press("r", "Rupees");
  await press("r", "Rupees (lakh grouping)");
  await press("r", "Rupees");
  await page.waitForTimeout(900);
  for (const letter of "rupees ") await page.keyboard.press(letter === " " ? "Space" : letter);
  await press("(", "Rupees (lakh grouping)");
  await page.waitForTimeout(900);
  await press("p", "Percent");
  // Esc changes nothing, and so does going on with Tab.
  await press("Escape", null);
  await expect(pick).toHaveText("General");
  await press("d", "Date");
  await page.keyboard.press("Tab");
  await expect(list).toHaveCount(0);
  await expect(pick).toHaveText("General");
  expect(await formats()).toBe(before);
  await pick.focus();
  await press("p", "Percent");
  await page.keyboard.press("Enter");
  await expect.poll(formats).toBe(before + 1);
  await expect(list).toHaveCount(0);
  // The format is the cell's: the keyboard goes back to the grid.
  await expect(editor(page, "sheet").getByRole("grid")).toBeFocused();
});

for (const [kind, name] of [["doc", "Paragraph style"], ["sheet", "Number format"], ["slides", "Theme"]] as const) {
  test(`${kind}: ${name} says what it is, and its list fits, in high contrast, large text and right to left`, async ({ page }) => {
    await open(page, kind);
    const pick = bar(page, kind).getByRole("combobox", { name, exact: true });
    const list = editor(page, kind).getByRole("listbox", { name, exact: true });
    // No <select>: its <option>s can end the page's process when the tab closes.
    await expect(editor(page, kind).locator("select")).toHaveCount(0);
    await pick.click();
    await expect(list.getByRole("option", { selected: true })).toHaveText((await pick.textContent())!);
    expect(await atChoice(page, kind)).toBe(await pick.textContent());
    expect(await serious(page, kind)).toEqual([]);
    // A press anywhere else closes it.
    await editor(page, kind).locator(".edfoot").click();
    await expect(list).toHaveCount(0);
    await editor(page, kind).locator("html").evaluate((h) => {
      h.setAttribute("data-hc", "");
      h.setAttribute("dir", "rtl");
      h.style.setProperty("--text-scale", "1.5");
    });
    await pick.click();
    expect(await serious(page, kind)).toEqual([]);
    const box = (await list.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(1200);
    // It starts where its button does: at the right.
    const button = (await pick.boundingBox())!;
    expect(Math.abs(box.x + box.width - (button.x + button.width))).toBeLessThan(2);
  });
}

// ---- Docs ------------------------------------------------------------------------------

const text = (page: Page) => editor(page, "doc").locator(".ProseMirror");
/** Selects a whole line by its first words. */
async function selectLine(page: Page, start: string) {
  await text(page).locator("p", { hasText: start }).click();
  await page.keyboard.press("Home");
  await page.keyboard.press("Shift+End");
}
const more = async (page: Page, name: string) => {
  await key(page, "doc", "More").click();
  await editor(page, "doc").getByRole("menuitem", { name, exact: true }).click();
};
const choose = (page: Page, name: string) => editor(page, "doc").getByRole("menuitemradio", { name, exact: true });

test("Docs: a picture's width is a choice in the row under the bar", async ({ page }) => {
  await open(page, "doc", { docs_add_image: { asset: "a".repeat(64), url: "/__fixture/none.png" } });
  await selectLine(page, "Sourdough");
  await page.keyboard.press("End");
  await key(page, "doc", "Insert picture").click();
  const picture = text(page).locator("img[data-asset]");
  await expect(picture).toHaveCount(1);
  const row = editor(page, "doc").getByRole("group", { name: "Picture", exact: true });
  // The picture is what the keyboard is at once it is stepped back to.
  for (let i = 0; i < 3 && (await row.count()) === 0; i++) await page.keyboard.press("ArrowLeft");
  const width = row.getByRole("combobox", { name: "Picture width" });
  await expect(width).toHaveText("100%");
  await width.press("ArrowDown");
  await expect(row.getByRole("option")).toHaveText(["25%", "50%", "75%", "100%"]);
  // Esc shuts the list and stays in the row; once more goes back to the text.
  await page.keyboard.press("Escape");
  await expect(width).toBeFocused();
  await width.press("ArrowDown");
  await page.keyboard.press("5");
  await page.keyboard.press("Enter");
  await expect(picture).toHaveAttribute("style", /width:\s*50%/);
  await expect(width).toHaveText("50%");
  await expect(editor(page, "doc").locator("select")).toHaveCount(0);
});

test("Docs: the font, its size and colour are under More, and say what they are now", async ({ page }) => {
  await open(page, "doc");
  await selectLine(page, "Sourdough");
  await more(page, "Font");
  await expect(choose(page, "Default font")).toHaveAttribute("aria-checked", "true");
  await expect(choose(page, "Default font")).toBeFocused();
  await choose(page, "Arial").click();
  await expect(text(page).locator('[data-font="Arial"]')).toHaveText("Sourdough, seeded rye and focaccia.");
  await more(page, "Text size");
  await choose(page, "18").click();
  await more(page, "Text colour");
  await choose(page, "Blue").click();
  await key(page, "doc", "More").click();
  await expect(editor(page, "doc").locator(".menu-key")).toHaveText(["Arial", "18", "Blue"]);
  // Esc goes up one, then out.
  await editor(page, "doc").getByRole("menuitem", { name: "Text colour" }).click();
  await expect(choose(page, "Blue")).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");
  await expect(editor(page, "doc").getByRole("menu", { name: "More" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(editor(page, "doc").getByRole("menu")).toHaveCount(0);
});

test("Docs: a link, lists, alignment, a page break and a table all still work", async ({ page }) => {
  await open(page, "doc");
  await selectLine(page, "Sourdough");
  await more(page, "Link");
  const address = editor(page, "doc").getByRole("textbox", { name: "Link address" });
  await expect(address).toBeFocused();
  await address.fill("https://example.org/bread");
  await page.keyboard.press("Enter");
  await expect(text(page).locator("a")).toHaveText("Sourdough, seeded rye and focaccia.");
  await expect(address).toHaveCount(0);
  await more(page, "Link");
  await editor(page, "doc").getByRole("button", { name: "Remove link" }).click();
  await expect(text(page).locator("a")).toHaveCount(0);

  await key(page, "doc", "Align").click();
  await expect(choose(page, "Align left")).toHaveAttribute("aria-checked", "true");
  await choose(page, "Align center").click();
  await expect(text(page).locator("p", { hasText: "Sourdough" })).toHaveCSS("text-align", "center");
  await key(page, "doc", "Bulleted list").click();
  await expect(text(page).locator("ul li")).toHaveCount(1);
  await expect(key(page, "doc", "Bulleted list")).toHaveAttribute("aria-pressed", "true");
  await more(page, "Numbered list");
  await expect(text(page).locator("ol li")).toHaveCount(1);
  await more(page, "Numbered list");
  await expect(text(page).locator("ol li")).toHaveCount(0);
  await more(page, "Page break");
  await expect(text(page).locator("hr.page-break")).toHaveCount(1);

  await key(page, "doc", "Insert table").click();
  const rows = text(page).locator("table tr");
  await text(page).locator("td").first().click();
  const before = await rows.count();
  await key(page, "doc", "Table").click();
  await editor(page, "doc").getByRole("menuitem", { name: "Add row below" }).click();
  await expect(rows).toHaveCount(before + 1);
  await key(page, "doc", "Table").click();
  await editor(page, "doc").getByRole("menuitem", { name: "Delete table" }).click();
  await expect(rows).toHaveCount(0);
});

test("Docs: Esc in the text goes to the bar, and Esc in the bar goes back", async ({ page }) => {
  await open(page, "doc");
  await text(page).locator("p").first().click();
  await page.keyboard.press("Escape");
  await expect(key(page, "doc", "Undo")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(text(page)).toBeFocused();
});

// ---- Sheets -----------------------------------------------------------------------------

const cell = (page: Page, name: string) => editor(page, "sheet").locator(`[data-cell="${name}"]`);

test("Sheets: Undo and Redo take a step back and put it in again", async ({ page }) => {
  await mountApp(page, "office", { replies: { office_recent: { files: [] } }, book: { name: "Marks.pikkosheet", cells: { A1: "1" } } });
  await page.getByRole("button", { name: "New spreadsheet" }).click();
  await expect(cell(page, "A1")).toHaveText("1");
  await expect(key(page, "sheet", "Undo")).toHaveAttribute("aria-disabled", "true");
  await editor(page, "sheet").getByRole("grid").focus();
  await page.keyboard.type("5");
  await page.keyboard.press("Enter");
  await expect(cell(page, "A1")).toHaveText("5");
  await key(page, "sheet", "Undo").click();
  await expect(cell(page, "A1")).toHaveText("1");
  await key(page, "sheet", "Redo").click();
  await expect(cell(page, "A1")).toHaveText("5");
  await editor(page, "sheet").getByRole("grid").focus();
  await page.keyboard.press("Control+z");
  await expect(cell(page, "A1")).toHaveText("1");
  await page.keyboard.press("Control+y");
  await expect(cell(page, "A1")).toHaveText("5");
  // Something else typed: there is nothing to put in again.
  await page.keyboard.press("Control+z");
  await expect(cell(page, "A1")).toHaveText("1");
  await page.keyboard.type("7");
  await page.keyboard.press("Enter");
  await expect(key(page, "sheet", "Redo")).toHaveAttribute("aria-disabled", "true");
});

test("Sheets: Sum starts a sum of the numbers above the cell, or before it", async ({ page }) => {
  await open(page, "sheet");
  const formula = editor(page, "sheet").getByRole("textbox", { name: "Formula" });
  await cell(page, "D6").click();
  await key(page, "sheet", "Sum").click();
  await expect(formula).toHaveValue("=SUM(D2:D5)");
  await expect(formula).toBeFocused();
  // Nothing is in the cell until Enter.
  expect(await calls(page, "sheets_set_cell")).toEqual([]);
  await page.keyboard.press("Escape");
  await cell(page, "E3").click();
  await key(page, "sheet", "Sum").click();
  await expect(formula).toHaveValue("=SUM(B3:D3)");
  await page.keyboard.press("Escape");
  await cell(page, "G9").click();
  await key(page, "sheet", "Sum").click();
  await expect(formula).toHaveValue("=SUM(");
});

// ---- Slides -----------------------------------------------------------------------------

test("Slides: the layout and theme are in the bar, and a picture where the layout has one", async ({ page }) => {
  await open(page, "slides", { slides_add_image: { cancelled: true } });
  const pick = (name: string) => bar(page, "slides").getByRole("combobox", { name });
  await expect(pick("Layout")).toHaveText("Title");
  await expect(key(page, "slides", "Add a picture")).toHaveCount(0);
  await pickFrom(editor(page, "slides"), "Layout", "Picture");
  await key(page, "slides", "Add a picture").click();
  await expect.poll(async () => (await calls(page, "slides_add_image")).length).toBe(1);
  await key(page, "slides", "Undo").click();
  await expect(pick("Layout")).toHaveText("Title");
  await key(page, "slides", "Redo").click();
  await expect(pick("Layout")).toHaveText("Picture");
  await pickFrom(editor(page, "slides"), "Theme", "Dark");
  await expect(editor(page, "slides").locator(".edfoot")).toContainText("Not saved yet");
  // The slide's own colour, not one of the app's.
  const [r, g, b] = PALETTE.Dark.bg.match(/[0-9a-f]{2}/gi)!.map((v) => parseInt(v, 16));
  await expect(editor(page, "slides").locator(".stage .slide")).toHaveCSS("background-color", `rgb(${r}, ${g}, ${b})`);
});

test("Slides: Present from here is under More and starts at the slide shown", async ({ page }) => {
  await open(page, "slides", { slides_present: { mode: "show" } });
  await editor(page, "slides").locator(".sorter-item").nth(1).click();
  await fileCommand(editor(page, "slides"), "Present from here");
  await expect.poll(async () => (await calls(page, "slides_present")).map((c) => c.args)).toEqual([{ from: 1 }]);
});

// ---- as drawn ---------------------------------------------------------------------------
// Goldens are made on Linux (the pikko-ui image), see tools/remote-test.sh.
for (const kind of KINDS) {
  test(`golden: office-${kind}`, async ({ page }) => {
    await open(page, kind);
    if (kind === "slides") await editor(page, kind).locator(".sorter-item").nth(1).click();
    if (kind === "sheet") await cell(page, "D6").click();
    // Drawn at rest: no focus ring, nothing hovered.
    await editor(page, kind).locator("body").evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await page.mouse.move(0, 0);
    await expect(page).toHaveScreenshot(`office-${kind}.png`);
  });
}

test("golden: office-doc-more", async ({ page }) => {
  await open(page, "doc", OFFERED);
  await key(page, "doc", "More").click();
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("office-doc-more.png");
});
