// Charts on the grid in Sheets: moved, resized and deleted there by mouse and
// by keyboard, one step each to undo, and drawn from what the cells hold. The
// workbook is the mock host's (src/lib/mock-appbridge.ts), whose charts change
// as the module's do.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { MockBook, MockChart } from "../src/lib/mock-appbridge";
import { COL_W, HEAD_H, HEAD_W, ROW_H } from "../src/apps/sheets/types";
import { appCalls, emitApp, mountApp, pickFrom } from "./harness";

const TOKEN = "b".repeat(32);
const CELLS: Record<string, string> = {
  A1: "Month", B1: "Loaves",
  A2: "January", B2: "1050",
  A3: "February", B3: "1280",
  A4: "March", B4: "1540",
};
const LOAVES: MockChart = { id: 1, kind: "bar", title: "Loaves sold each month", anchor: [1, 3], size: [9, 4], values: "B2:B4", labels: "A2:A4" };
const book = (charts: MockChart[] = [LOAVES], more: Partial<MockBook> = {}): MockBook => ({ name: "March orders.pikkosheet", cells: { ...CELLS }, charts, ...more });

const sheet = (page: Page) => page.frameLocator('iframe[title^="Spreadsheet"]');
const card = (page: Page, id = 1) => sheet(page).locator(`[data-chart="${id}"]`);
const calls = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name) as unknown as { args: Record<string, unknown> }[];
/** The charts the host has now: place and size. */
const places = (page: Page) => page.evaluate(() => (window.__mockApp!.book!.charts as { id: number; anchor: number[]; size: number[] }[]).map((c) => [c.id, ...c.anchor, ...c.size]));

async function open(page: Page, b: MockBook = book(), replies: Record<string, unknown> = {}) {
  await mountApp(page, "office", { book: b, replies: { office_recent: { files: [] }, sheets_current: { open: false }, ...replies } });
  await expect.poll(async () => (await calls(page, "office_dirty")).length).toBeGreaterThan(0);
  await emitApp(page, { event: "office_open", data: { open: [{ token: TOKEN, name: "March orders", kind: "sheet" }], new: null } });
  await expect(sheet(page).locator('[data-cell="B2"]')).toHaveText("1050");
}

/** Drags from a point of the chart by whole cells. */
async function drag(page: Page, from: { x: number; y: number }, right: number, down: number, drop = true) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x + 5, from.y + 5);
  await page.mouse.move(from.x + right * COL_W, from.y + down * ROW_H, { steps: 4 });
  if (drop) await page.mouse.up();
}
const middle = async (page: Page, id = 1) => {
  const b = (await card(page, id).boundingBox())!;
  return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
};
/** Where the chart is over the cells, in rows and columns. */
async function drawn(page: Page, id = 1) {
  const g = (await sheet(page).getByRole("grid").boundingBox())!;
  const c = (await card(page, id).boundingBox())!;
  return [(c.y - g.y - HEAD_H) / ROW_H, (c.x - g.x - HEAD_W) / COL_W, c.height / ROW_H, c.width / COL_W].map((n) => Math.round(n * 100) / 100);
}
const undo = (page: Page) => sheet(page).getByRole("button", { name: "Undo", exact: true });
const redo = (page: Page) => sheet(page).getByRole("button", { name: "Redo", exact: true });

test("a chart sits on the grid, drawn from its cells", async ({ page }) => {
  await open(page);
  await expect(card(page)).toHaveAccessibleName("Loaves sold each month, bar chart, D2 to G10");
  expect(await drawn(page)).toEqual([1, 3, 9, 4]);
  await expect(card(page).getByRole("img")).toHaveAccessibleName("January: 1,050, February: 1,280, March: 1,540");
  await expect(card(page).locator("rect")).toHaveCount(3);
  // The handles and the delete button come when it is chosen.
  await expect(card(page).locator("[data-corner]")).toHaveCount(0);
  const at = await middle(page);
  await page.mouse.click(at.x, at.y);
  await expect(card(page)).toBeFocused();
  await expect(card(page).locator("[data-corner]")).toHaveCount(4);
  await expect(card(page).getByRole("button", { name: "Delete chart" })).toBeVisible();
  // A press alone changes nothing.
  expect(await calls(page, "sheets_chart_place")).toEqual([]);
  await expect(page.getByRole("tab", { name: /not saved/ })).toHaveCount(0);
  const found = await new AxeBuilder({ page }).include({ fromFrames: ['iframe[title^="Spreadsheet"]', "body"] }).analyze();
  expect(found.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id)).toEqual([]);
  await expect(page).toHaveScreenshot("office-sheet-chart.png");
});

test("dragging moves it by whole cells, as one step to undo and redo", async ({ page }) => {
  await open(page);
  await drag(page, await middle(page), 2, 3);
  await expect.poll(() => places(page)).toEqual([[1, 4, 5, 9, 4]]);
  expect(await drawn(page)).toEqual([4, 5, 9, 4]);
  expect(await calls(page, "sheets_chart_place")).toHaveLength(1);
  await expect(sheet(page).locator(".edfoot")).toContainText("Not saved yet");
  await undo(page).click();
  await expect.poll(() => places(page)).toEqual([[1, 1, 3, 9, 4]]);
  expect(await drawn(page)).toEqual([1, 3, 9, 4]);
  await redo(page).click();
  await expect.poll(() => places(page)).toEqual([[1, 4, 5, 9, 4]]);
  await expect(redo(page)).toHaveAttribute("aria-disabled", "true");
});

test("a corner resizes it, the corner across stays, and it never gets too small", async ({ page }) => {
  await open(page);
  const corner = async (k: string) => {
    await card(page).focus();
    const b = (await card(page).locator(`[data-corner="${k}"]`).boundingBox())!;
    return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
  };
  await drag(page, await corner("br"), 1, 2);
  await expect.poll(() => places(page)).toEqual([[1, 1, 3, 11, 5]]);
  await drag(page, await corner("tl"), 1, 1);
  await expect.poll(() => places(page)).toEqual([[1, 2, 4, 10, 4]]);
  await drag(page, await corner("br"), -4, -9);
  await expect.poll(() => places(page)).toEqual([[1, 2, 4, 4, 2]]);
  for (let i = 0; i < 3; i++) await undo(page).click();
  await expect.poll(() => places(page)).toEqual([[1, 1, 3, 9, 4]]);
});

test("Esc while dragging leaves it where it was", async ({ page }) => {
  await open(page);
  await drag(page, await middle(page), 2, 2, false);
  expect(await drawn(page)).toEqual([3, 5, 9, 4]);
  await page.keyboard.press("Escape");
  expect(await drawn(page)).toEqual([1, 3, 9, 4]);
  await page.mouse.up();
  expect(await calls(page, "sheets_chart_place")).toEqual([]);
});

test("the keyboard moves, resizes and deletes it, and undoes each", async ({ page }) => {
  await open(page);
  // From the panel, which is how the keyboard gets to a chart.
  await sheet(page).getByRole("button", { name: "Charts", exact: true }).press("Enter");
  await sheet(page).getByRole("button", { name: /^Go to Loaves sold each month/ }).press("Enter");
  await expect(card(page)).toBeFocused();
  // One hold of a key is one step, however far it goes.
  for (let i = 0; i < 3; i++) await page.keyboard.down("ArrowDown");
  expect(await calls(page, "sheets_chart_place")).toEqual([]);
  await page.keyboard.up("ArrowDown");
  await expect.poll(() => places(page)).toEqual([[1, 4, 3, 9, 4]]);
  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => places(page)).toEqual([[1, 4, 2, 9, 4]]);
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Shift+ArrowUp");
  await expect.poll(() => places(page)).toEqual([[1, 4, 2, 8, 5]]);
  await expect(card(page)).toHaveAccessibleName("Loaves sold each month, bar chart, C5 to G12");
  await expect(sheet(page).locator(".chart-layer [aria-live]")).toHaveText("Loaves sold each month: C5 to G12");
  for (let i = 0; i < 3; i++) await page.keyboard.press("Control+z");
  await expect.poll(() => places(page)).toEqual([[1, 4, 3, 9, 4]]);
  await page.keyboard.press("Control+y");
  await expect.poll(() => places(page)).toEqual([[1, 4, 2, 9, 4]]);
  await page.keyboard.press("Delete");
  await expect(card(page)).toHaveCount(0);
  // The keyboard is on the cells, where Ctrl+Z brings it back as it was.
  await expect(sheet(page).getByRole("grid")).toBeFocused();
  await expect(sheet(page).locator(".edfoot")).toContainText("Chart deleted. Press Ctrl+Z to bring it back.");
  await page.keyboard.press("Control+z");
  await expect(card(page)).toBeVisible();
  expect(await places(page)).toEqual([[1, 4, 2, 9, 4]]);
  await page.keyboard.press("Control+Shift+Z");
  await expect(card(page)).toHaveCount(0);
  await page.keyboard.press("Control+z");
  await card(page).focus();
  await page.keyboard.press("Escape");
  await expect(sheet(page).getByRole("grid")).toBeFocused();
});

test("the button deletes it, between other charts, and undo puts it back between them", async ({ page }) => {
  const three = [1, 2, 3].map((id): MockChart => ({ ...LOAVES, id, title: `Chart ${id}`, anchor: [6 * (id - 1), 3], size: [6, 3] }));
  await open(page, book(three));
  await card(page, 2).focus();
  await card(page, 2).getByRole("button", { name: "Delete chart" }).click();
  await expect.poll(async () => (await places(page)).map((c) => c[0])).toEqual([1, 3]);
  await undo(page).click();
  await expect.poll(async () => (await places(page)).map((c) => c[0])).toEqual([1, 2, 3]);
  await expect(sheet(page).locator(".onchart")).toHaveCount(3);
});

test("undo goes back through cells and charts in the order they were changed", async ({ page }) => {
  await open(page);
  await sheet(page).locator('[data-cell="B4"]').click();
  await page.keyboard.type("2000");
  await page.keyboard.press("Enter");
  await expect(card(page).getByRole("img")).toHaveAccessibleName(/March: 2,000/);
  await card(page).focus();
  await page.keyboard.press("ArrowDown");
  await expect.poll(() => places(page)).toEqual([[1, 2, 3, 9, 4]]);
  await undo(page).click();
  await expect.poll(() => places(page)).toEqual([[1, 1, 3, 9, 4]]);
  await expect(card(page).getByRole("img")).toHaveAccessibleName(/March: 2,000/);
  await undo(page).click();
  await expect(card(page).getByRole("img")).toHaveAccessibleName(/March: 1,540/);
});

test("the panel still adds a chart, shows it, and undo takes it off", async ({ page }) => {
  await open(page, book([]));
  await sheet(page).getByRole("button", { name: "Charts", exact: true }).click();
  await expect(sheet(page).getByText("No charts on this sheet yet.")).toBeVisible();
  await expect(sheet(page).locator("select")).toHaveCount(0);
  await pickFrom(sheet(page), "Kind", "Line");
  await sheet(page).getByLabel("Title").fill("Loaves");
  await sheet(page).getByLabel(/^Numbers/).fill("B2:B4");
  await sheet(page).getByLabel(/^Labels/).fill("A2:A4");
  await sheet(page).getByRole("button", { name: "Add chart" }).click();
  // It is far down: the sheet goes there.
  await expect(card(page, 100)).toBeInViewport();
  await expect(card(page, 100).locator("polyline")).toHaveCount(1);
  await expect(sheet(page).getByLabel("Title")).toHaveValue("");
  await expect(sheet(page).getByRole("button", { name: /^Go to Loaves, line chart/ })).toBeVisible();
  await undo(page).click();
  await expect(card(page, 100)).toHaveCount(0);
  await redo(page).click();
  await expect(card(page, 100)).toHaveCount(1);
});

test("a chart whose numbers were deleted says so, and can still be moved and deleted", async ({ page }) => {
  await open(page, book([LOAVES], { cells: { ...CELLS, B2: "1050", B3: "", B4: "" } }));
  await expect(card(page).locator("rect")).toHaveCount(3);
  await sheet(page).locator('[data-cell="B2"]').click();
  await page.keyboard.press("Delete");
  await expect(card(page)).toContainText("There are no numbers to draw in B2:B4.");
  await card(page).focus();
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => places(page)).toEqual([[1, 1, 4, 9, 4]]);
  await page.keyboard.press("Delete");
  await expect(card(page)).toHaveCount(0);
});

test("fifty charts: only those in view are in the page, and one far away can be found", async ({ page }) => {
  const many = Array.from({ length: 50 }, (_, i): MockChart => ({ ...LOAVES, id: i + 1, title: `Chart ${i + 1}`, anchor: [i * 10, 3] }));
  await open(page, book(many));
  await expect(card(page, 1)).toBeVisible();
  expect(await sheet(page).locator(".onchart").count()).toBeLessThan(5);
  await sheet(page).getByRole("button", { name: "Charts", exact: true }).click();
  await sheet(page).getByRole("button", { name: /^Go to Chart 50,/ }).click();
  await expect(card(page, 50)).toBeFocused();
  await expect(card(page, 50)).toBeInViewport();
  // The sheet is long enough to move it further.
  await page.keyboard.press("ArrowDown");
  await expect.poll(async () => (await places(page))[49]).toEqual([50, 491, 3, 9, 4]);
});

test("the wheel over a chart scrolls the sheet, and a drag at its edge does too", async ({ page }) => {
  await open(page);
  const at = await middle(page);
  await page.mouse.move(at.x, at.y);
  await page.mouse.wheel(0, ROW_H * 2);
  await expect.poll(() => drawn(page)).toEqual([-1, 3, 9, 4]);
  const grid = (await sheet(page).getByRole("grid").boundingBox())!;
  const from = await middle(page);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(from.x, grid.y + grid.height - 6, { steps: 5 });
  await expect.poll(() => sheet(page).getByRole("grid").evaluate((g) => g.scrollTop)).toBeGreaterThan(ROW_H * 6);
  await page.mouse.up();
  await expect.poll(async () => (await places(page))[0]![1]).toBeGreaterThan(8);
});

test("right to left, with large text and in high contrast", async ({ page }) => {
  await open(page);
  await sheet(page).locator("html").evaluate((h) => {
    h.setAttribute("dir", "rtl");
    h.setAttribute("data-hc", "");
    h.style.setProperty("--text-scale", "1.5");
  });
  // The columns keep their order, and so do the arrow keys.
  expect(await drawn(page)).toEqual([1, 3, 9, 4]);
  await card(page).focus();
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => places(page)).toEqual([[1, 1, 4, 9, 4]]);
  await drag(page, await middle(page), -2, 0);
  await expect.poll(() => places(page)).toEqual([[1, 1, 2, 9, 4]]);
  // Scrolled sideways, the cells and the chart move together.
  await sheet(page).getByRole("grid").evaluate((g) => { g.scrollLeft = 96; });
  await expect.poll(() => drawn(page)).toEqual([1, 1, 9, 4]);
  await expect(sheet(page).getByRole("columnheader", { name: "B", exact: true })).toBeVisible();
  // No word of the chart is outside it.
  const out = await card(page).evaluate((el) => {
    const w = el.getBoundingClientRect();
    return [...el.querySelectorAll("text")].filter((t) => {
      const r = t.getBoundingClientRect();
      return r.left < w.left || r.right > w.right || r.bottom > w.bottom || r.top < w.top;
    }).length;
  });
  expect(out).toBe(0);
  await expect(page).toHaveScreenshot("office-sheet-chart-rtl.png");
});

test("when the host can't move it, it goes back and the step is forgotten", async ({ page }) => {
  await open(page, book(), { sheets_chart_place: { err: "That chart isn't there any more." } });
  await drag(page, await middle(page), 2, 2);
  await expect(sheet(page).getByRole("alert")).toContainText("That chart isn't there any more.");
  await expect.poll(() => drawn(page)).toEqual([1, 3, 9, 4]);
  await expect(undo(page)).toHaveAttribute("aria-disabled", "true");
});

test("a PDF copy says that the charts are not in it", async ({ page }) => {
  await open(page, book(), { sheets_export: { name: "March orders.pdf", charts_left_out: true } });
  await sheet(page).getByRole("button", { name: "Export", exact: true }).click();
  await sheet(page).getByRole("menuitem", { name: "Export PDF" }).click();
  await expect(sheet(page).locator(".edfoot")).toContainText("Made March orders.pdf next to your workbook. The charts are not in it");
});
