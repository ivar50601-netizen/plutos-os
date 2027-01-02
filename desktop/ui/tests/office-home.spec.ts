// Office's Home: the Ask field, new files and templates, and the recent files
// with a picture of each. The pictures come from the host as shapes (Rust,
// desktop/apps/office/tests/preview.rs); here is what the page does with them,
// and with a file that has none.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp } from "./harness";

const NOW = Math.floor(Date.now() / 1000);
const DAY = 86_400;
const token = (n: number) => n.toString(16).padStart(32, "0");
const shown = (picture: unknown) => ({ state: "shown", picture });
const none = (why: string) => ({ state: "none", why });

const PLAN = shown({
  shape: "doc",
  rows: [["title", 35], ["text", 100], ["text", 92], ["text", 60], ["heading", 50], ["table", 4], ["text", 80]],
});
const ORDERS = shown({ shape: "chart", kind: "bar", values: [53, 66, 79, 100] });
const TALK = shown({ shape: "slide", theme: "Plain", layout: "Title", title: 37, body: [32], right: [], picture: false });
const CONTRACT = shown({ shape: "doc", rows: [["title", 47], ...[100, 97, 100, 94, 100, 98, 70].map((w) => ["text", w]), ["gap", 0], ["text", 45]] });
const SPEND = shown({ shape: "grid", rows: ["bbbb", "tnnn", "tnnn", "tnnn", "bnnn"] });
const LANDLORD = shown({ shape: "doc", rows: [["right", 24], ["right", 30], ["gap", 0], ["text", 46], ["text", 100], ["text", 95], ["text", 50]] });

interface File {
  name: string;
  kind: "doc" | "sheet" | "slides";
  ago: number;
  picture: unknown;
}
const FILES: File[] = [
  { name: "Bakery plan.pikkodoc", kind: "doc", ago: 1200, picture: PLAN },
  { name: "March orders.pikkosheet", kind: "sheet", ago: 7200, picture: ORDERS },
  { name: "Opening day.pikkoslides", kind: "slides", ago: DAY + 3600, picture: TALK },
  { name: "Rental contract.pikkodoc", kind: "doc", ago: DAY + 7200, picture: CONTRACT },
  { name: "Holiday budget.pikkosheet", kind: "sheet", ago: DAY + 9000, picture: SPEND },
  { name: "Letter to landlord.pikkodoc", kind: "doc", ago: DAY + 9900, picture: LANDLORD },
];

const recent = (files: File[]) => ({
  office_recent: { files: files.map((f, i) => ({ token: token(i), name: f.name, kind: f.kind, modified: NOW - f.ago })) },
  office_preview: Object.fromEntries(files.map((f, i) => [token(i), f.picture])),
});

async function mount(page: Page, files: File[] = FILES, extra: Record<string, unknown> = {}) {
  await mountApp(page, "office", {
    replies: {
      ...recent(files),
      docs_new: { name: "Untitled", saved: false },
      docs_new_from_template: { name: "Template", saved: false },
      docs_open: { name: "Bakery plan.pikkodoc", saved: true },
      sheets_current: { open: false },
      sheets_new: { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] },
      sheets_new_from_template: { name: "Template", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] },
      slides_new: { name: "Untitled", saved: false },
      slides_new_from_template: { name: "Template", saved: false },
      ...extra,
    },
  });
  await expect.poll(async () => (await called(page, "office_dirty")).length).toBeGreaterThan(0);
}

const called = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name) as unknown as { args: Record<string, unknown> }[];
const tiles = (page: Page) => page.locator(".recent-list .tile");
const tile = (page: Page, name: string) => tiles(page).filter({ hasText: name });
const fresh = (page: Page) => page.getByRole("region", { name: "Start something new" });
const more = (page: Page) => fresh(page).getByRole("button", { name: /(More|Fewer) templates/ });

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

/** The recent files have their pictures, or their reasons. */
const drawn = (page: Page, n = FILES.length) => expect.poll(async () => (await called(page, "office_preview")).length).toBe(n);

test("Home: the Ask field, new files, and recent files with filters", async ({ page }) => {
  await mount(page);
  await expect(page.getByRole("heading", { name: "What are you making?" })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Ask for something to make" })).toBeVisible();
  for (const name of ["New document", "New spreadsheet", "New presentation"]) {
    await expect(page.getByRole("button", { name, exact: true })).toBeVisible();
  }
  await expect(tiles(page).locator(".tile-name")).toHaveText(["Bakery plan", "March orders", "Opening day", "Rental contract", "Holiday budget", "Letter to landlord"]);
  await expect(tiles(page).nth(0)).toContainText("20 minutes ago");
  await expect(tiles(page).nth(2)).toContainText("Yesterday");
  // The kind is in the name, for who can't see the picture.
  await expect(page.getByRole("button", { name: /^March orders Spreadsheet, edited 2 hours ago$/ })).toBeVisible();
  await page.getByRole("radio", { name: "Spreadsheets" }).click();
  await expect(tiles(page)).toHaveCount(2);
  await page.getByRole("radio", { name: "Presentations" }).click();
  await expect(tiles(page)).toHaveCount(1);
  await page.getByRole("radio", { name: "All" }).click();
  await expect(tiles(page)).toHaveCount(6);
  expect(await serious(page)).toEqual([]);
});

test("Home with nothing made yet says so", async ({ page }) => {
  await mount(page, []);
  await expect(page.getByText("Nothing here yet. Make something above.")).toBeVisible();
});

test("all six templates: three beside the empty files, three under More templates", async ({ page }) => {
  await mount(page);
  const names = fresh(page).locator(".tile-name");
  await expect(names).toHaveText(["Document", "Spreadsheet", "Presentation", "Letter", "Budget", "Invoice"]);
  await expect(more(page)).toHaveAttribute("aria-expanded", "false");
  await more(page).press("Enter");
  await expect(more(page)).toHaveAttribute("aria-expanded", "true");
  await expect(more(page)).toBeFocused();
  await expect(names).toHaveText(["Document", "Spreadsheet", "Presentation", "Letter", "Budget", "Invoice", "CV", "Presentation", "Essay"]);
  // Every one is drawn as something: no template is a blank page.
  await expect(fresh(page).locator('[data-template] :is(i[class], i[data-cell], b)').first()).toBeAttached();
  expect(await serious(page)).toEqual([]);
  await more(page).click();
  await expect(names).toHaveCount(6);
});

test("a template opens a new untitled file in the right editor", async ({ page }) => {
  await mount(page);
  await more(page).click();
  const cases: [string, string, string, string][] = [
    ["letter", "doc", "docs_new_from_template", "letter"],
    ["CV", "doc", "docs_new_from_template", "cv"],
    ["invoice", "sheet", "sheets_new_from_template", "invoice"],
    ["budget", "sheet", "sheets_new_from_template", "budget"],
    ["presentation", "slides", "slides_new_from_template", "presentation"],
    ["essay", "doc", "docs_new_from_template", "essay"],
  ];
  let opened = 1;
  for (const [name, kind, call, id] of cases) {
    await page.getByRole("tab", { name: "Home" }).click();
    await page.getByRole("button", { name: `New ${name}, from a template`, exact: true }).click();
    opened += 1;
    await expect(page.getByRole("tab")).toHaveCount(opened);
    await expect(page.locator(`.tab[data-kind="${kind}"]`).last()).toContainText(/\S/);
    await expect.poll(async () => (await called(page, call)).filter((c) => c.args.template === id).length).toBe(1);
  }
  // None of them is the blank new file, and none was already saved: no token.
  const calls = (await appCalls(page)).map((c) => c.call);
  expect(calls.filter((c) => /^(docs|sheets|slides)_(new|open)$/.test(c))).toEqual([]);
});

test("each recent file is drawn from what the host says is in it, as shapes and not as text", async ({ page }) => {
  await mount(page);
  await drawn(page);
  const inside = (name: string) => tile(page, name).locator(".mini");
  await expect(inside("Bakery plan").locator("i.title")).toHaveCount(1);
  await expect(inside("Bakery plan").locator(".table i")).toHaveCount(4);
  await expect(inside("March orders").locator("i")).toHaveCount(4);
  await expect(inside("Opening day")).toHaveAttribute("data-layout", "Title");
  await expect(inside("Holiday budget").locator('[data-cell="n"]')).toHaveCount(12);
  // Nothing in a picture is text, and it is hidden from screen readers.
  expect(await page.locator(".art").evaluateAll((all) => all.map((a) => [a.textContent, a.getAttribute("aria-hidden")]))).toEqual(
    Array.from({ length: 12 }, () => ["", "true"]),
  );
  // The slide has its theme's own colours, whatever the app's are.
  await expect(inside("Opening day")).toHaveCSS("background-color", "rgb(255, 255, 255)");
});

test("line and pie charts, a two column slide and a slide with a picture are drawn", async ({ page }) => {
  const slide = { shape: "slide", theme: "Dark", title: 50, body: [40, 60], right: [30], picture: false };
  await mount(page, [
    { ...FILES[1]!, name: "Line.pikkosheet", picture: shown({ shape: "chart", kind: "line", values: [10, 100, 50] }) },
    { ...FILES[1]!, name: "Pie.pikkosheet", picture: shown({ shape: "chart", kind: "pie", values: [50, 100, 50] }) },
    { ...FILES[2]!, name: "Two.pikkoslides", picture: shown({ ...slide, layout: "TwoColumn" }) },
    { ...FILES[2]!, name: "Photo.pikkoslides", picture: shown({ ...slide, layout: "Picture", picture: true }) },
  ]);
  await drawn(page, 4);
  await expect(tile(page, "Line").locator("polyline")).toHaveAttribute("points", /^0,.* 50,.* 100,/);
  await expect(tile(page, "Pie").locator("circle")).toHaveCount(3);
  await expect(tile(page, "Two").locator(".columns .lines")).toHaveCount(2);
  await expect(tile(page, "Photo").locator(".box")).toHaveCount(1);
});

const NO_PICTURE: [string, string, unknown][] = [
  ["a large file", "Too big to show", none("big")],
  ["a password protected file", "Has a password", none("locked")],
  ["a damaged file", "Can't be shown", none("broken")],
  ["an answer the page doesn't know", "Can't be shown", { state: "shown", picture: { shape: "<img src=x>", rows: "no" } }],
];
for (const [what, words, picture] of NO_PICTURE) {
  test(`${what} shows a plain page and why, and still opens`, async ({ page }) => {
    await mount(page, [{ ...FILES[0]!, picture }]);
    const t = tile(page, "Bakery plan");
    await expect(t).toContainText(words);
    await expect(t.locator(".mini-doc")).toBeVisible();
    await expect(t.locator(".mini-doc i")).toHaveCount(0);
    expect(await serious(page)).toEqual([]);
    await t.click();
    await expect.poll(async () => (await called(page, "docs_open")).map((c) => c.args)).toEqual([{ token: token(0) }]);
  });
}

test("a file moved or deleted since says so, opens no tab, and leaves the list", async ({ page }) => {
  await mount(page, [{ ...FILES[0]!, picture: none("gone") }, FILES[1]!]);
  await expect(tile(page, "Bakery plan")).toContainText("Moved or deleted");
  // The host no longer finds it.
  await page.evaluate((r) => Object.assign(window.__mockApp!.replies, r), { office_recent: { files: recent([FILES[0]!, FILES[1]!]).office_recent.files.slice(1) } });
  await tile(page, "Bakery plan").click();
  await expect(page.getByRole("status").filter({ hasText: "Bakery plan.pikkodoc was moved or deleted." })).toBeVisible();
  await expect(tiles(page).locator(".tile-name")).toHaveText(["March orders"]);
  await expect(page.getByRole("tab")).toHaveCount(1);
});

test("the list doesn't wait for the pictures, and few are asked for at once", async ({ page }) => {
  await mountApp(page, "office", { replies: { office_recent: { files: [] } } });
  await expect(page.getByText("Nothing here yet.")).toBeVisible();
  const files = Array.from({ length: 24 }, (_, i): File => ({ ...FILES[i % 6]!, name: `File ${i}.pikkodoc`, kind: "doc", picture: PLAN }));
  await page.evaluate((r) => {
    Object.assign(window.__mockApp!.replies, r);
    window.__mockApp!.delays.office_preview = 60_000;
  }, recent(files));
  // Home is shown again.
  await page.getByRole("button", { name: "New document" }).click();
  await page.getByRole("tab", { name: "Home" }).click();
  await expect(tiles(page)).toHaveCount(24);
  await expect(tiles(page).first().locator(".mini-doc")).toBeVisible();
  await expect(page.locator(".tile-why")).toHaveCount(0);
  await expect.poll(async () => (await called(page, "office_preview")).map((c) => c.args.token)).toEqual([token(0), token(1), token(2)]);
});

test("Home shown again keeps the pictures it has while it asks for new ones", async ({ page }) => {
  await mount(page);
  await drawn(page);
  await expect(tile(page, "Bakery plan").locator("i.title")).toHaveCount(1);
  await page.evaluate(() => (window.__mockApp!.delays.office_preview = 60_000));
  await page.getByRole("button", { name: "New document" }).click();
  await page.getByRole("tab", { name: "Home" }).click();
  await expect.poll(async () => (await called(page, "office_recent")).length).toBe(2);
  await expect(tile(page, "Bakery plan").locator("i.title")).toHaveCount(1);
});

test("Make it makes a document from the words, and is honest about the other kinds", async ({ page }) => {
  await mount(page, FILES, { docs_make_from_prompt: { state: "waiting", message: "Waiting for your OK in the dock" } });
  const ask = page.getByRole("textbox", { name: "Ask for something to make" });
  await ask.fill("a letter to my landlord");
  await ask.press("Enter");
  await expect(page.getByText("Waiting for your OK in the dock")).toBeVisible();
  expect((await called(page, "docs_make_from_prompt")).map((c) => c.args)).toEqual([{ prompt: "a letter to my landlord", sources: [] }]);
  await emitApp(page, { event: "made", data: { ok: false, message: "Not made." } });
  await ask.fill("slides about bread");
  await page.getByRole("button", { name: "Make it" }).click();
  await expect(page.locator('.tab[data-kind="slides"]')).toHaveCount(1);
  await page.getByRole("tab", { name: "Home" }).click();
  await expect(page.getByText("Plutos can't fill in slides from here yet.")).toBeVisible();
});

test("names can be read and nothing runs over, in a small window, from right to left and with big text", async ({ page }) => {
  await mount(page, [{ ...FILES[0]!, picture: none("gone") }, ...FILES.slice(1)]);
  await drawn(page);
  await more(page).click();
  const cut = () =>
    page.locator(".office-home").evaluate((home) => {
      const out: string[] = [];
      if (home.scrollWidth > home.clientWidth) out.push("Home is wider than the window");
      for (const t of home.querySelectorAll<HTMLElement>(".tile")) {
        const edge = t.getBoundingClientRect();
        for (const e of t.querySelectorAll<HTMLElement>(".tile-name, .tile-small, .tile-why, .mini")) {
          const b = e.getBoundingClientRect();
          if (b.left < edge.left - 1 || b.right > edge.right + 1 || e.scrollWidth > e.clientWidth + 1) out.push(`${t.textContent}: ${e.className}`);
        }
      }
      return out;
    });
  // Office's window opens at 960 by 640 on a 1440 by 900 screen.
  for (const width of [1200, 960, 700]) {
    await page.setViewportSize({ width, height: 640 });
    expect(await cut(), `${width} wide`).toEqual([]);
  }
  await page.setViewportSize({ width: 960, height: 640 });
  await page.evaluate(() => document.documentElement.setAttribute("dir", "rtl"));
  expect(await cut(), "right to left").toEqual([]);
  await page.evaluate(() => {
    document.documentElement.removeAttribute("dir");
    document.documentElement.style.fontSize = "24px";
  });
  expect(await cut(), "big text").toEqual([]);
});

// Goldens are made on Linux (the pikko-ui image), see tools/remote-test.sh.
test("golden: office-home", async ({ page }) => {
  await mount(page);
  await drawn(page);
  await expect(tile(page, "Letter to landlord").locator("i.right")).toHaveCount(2);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("office-home.png");
});

test("golden: office-home-no-picture", async ({ page }) => {
  await mount(page, [
    { ...FILES[0]!, picture: none("big") },
    { ...FILES[1]!, picture: none("locked") },
    { ...FILES[2]!, picture: none("gone") },
    { ...FILES[3]!, picture: none("broken") },
  ]);
  await expect(page.locator(".tile-why")).toHaveCount(4);
  await page.mouse.move(0, 0);
  // The reason takes no more room than a picture: the names stay on one line.
  const tops = await tiles(page).locator(".tile-name").evaluateAll((all) => all.map((e) => Math.round(e.getBoundingClientRect().top)));
  expect(new Set(tops).size).toBe(1);
  await expect(page.getByRole("region", { name: "Recent files" })).toHaveScreenshot("office-home-no-picture.png");
});

test("golden: office-home-templates", async ({ page }) => {
  await mount(page);
  await more(page).click();
  await page.mouse.move(0, 0);
  await expect(fresh(page)).toHaveScreenshot("office-home-templates.png");
});
