// Charts draw a negative number below the zero line, and a chart with only
// positive numbers looks as it did. The workbook is the mock host's
// (src/lib/mock-appbridge.ts), as in sheets-charts.spec.ts.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { MockBook, MockChart } from "../src/lib/mock-appbridge";
import { appCalls, emitApp, mountApp } from "./harness";

const TOKEN = "c".repeat(32);
const chart = (kind: "bar" | "line", title: string): MockChart => ({ id: 1, kind, title, anchor: [1, 3], size: [9, 4], values: "B2:B4", labels: "A2:A4" });
const book = (numbers: string[], c: MockChart): MockBook => ({
  name: "Swing.pikkosheet",
  cells: { A1: "Month", B1: "Sales", A2: "May", B2: numbers[0]!, A3: "June", B3: numbers[1]!, A4: "July", B4: numbers[2]! },
  charts: [c],
});

const sheet = (page: Page) => page.frameLocator('iframe[title^="Spreadsheet"]');
const picture = (page: Page) => sheet(page).locator('[data-chart="1"]').getByRole("img");

async function open(page: Page, b: MockBook) {
  await mountApp(page, "office", { book: b, replies: { office_recent: { files: [] }, sheets_current: { open: false } } });
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "office_dirty").length).toBeGreaterThan(0);
  await emitApp(page, { event: "office_open", data: { open: [{ token: TOKEN, name: "Swing", kind: "sheet" }], new: null } });
  await expect(sheet(page).locator('[data-cell="B2"]')).toHaveText(b.cells.B2!);
}

const box = async (rect: Locator) => ({
  y: Number(await rect.getAttribute("y")),
  h: Number(await rect.getAttribute("height")),
});

test("Bar chart: a negative number is drawn below the zero line", async ({ page }) => {
  await open(page, book(["50", "-50", "25"], chart("bar", "Swing")));
  const svg = picture(page);
  const zero = svg.locator('[data-part="zero"]');
  await expect(zero).toHaveCount(1);
  const zy = Number(await zero.getAttribute("y1"));
  const [up, down] = [await box(svg.locator("rect").nth(0)), await box(svg.locator("rect").nth(1))];
  expect(up.y + up.h).toBeCloseTo(zy, 1); // 50 stands on the line
  expect(down.y).toBeCloseTo(zy, 1); // -50 hangs from it
  expect(down.h).toBeCloseTo(up.h, 1); // as long as 50
  // Its number is under the bar, not over the line.
  expect(Number(await svg.getByText("-50", { exact: true }).getAttribute("y"))).toBeGreaterThan(down.y + down.h);
});

test("Line chart: a negative number is below the zero line", async ({ page }) => {
  await open(page, book(["50", "-50", "0"], chart("line", "Trend")));
  const svg = picture(page);
  const zy = Number(await svg.locator('[data-part="zero"]').getAttribute("y1"));
  const pts = ((await svg.locator("polyline").getAttribute("points")) ?? "").split(" ").map((p) => Number(p.split(",")[1]));
  expect(pts[0]).toBeLessThan(zy);
  expect(pts[1]).toBeGreaterThan(zy);
  expect(pts[2]).toBeCloseTo(zy, 1);
});

test("Bar chart: only positive numbers look as before, with no zero line", async ({ page }) => {
  await open(page, book(["10", "20", "40"], chart("bar", "Plain")));
  const svg = picture(page);
  await expect(svg.locator("rect")).toHaveCount(3);
  await expect(svg.locator('[data-part="zero"]')).toHaveCount(0);
  const bars = [await box(svg.locator("rect").nth(0)), await box(svg.locator("rect").nth(1)), await box(svg.locator("rect").nth(2))];
  // All stand on one floor, and 20 is twice as tall as 10.
  expect(bars[1]!.y + bars[1]!.h).toBeCloseTo(bars[0]!.y + bars[0]!.h, 1);
  expect(bars[2]!.y + bars[2]!.h).toBeCloseTo(bars[0]!.y + bars[0]!.h, 1);
  expect(bars[1]!.h).toBeCloseTo(bars[0]!.h * 2, 1);
  expect(bars[2]!.h).toBeCloseTo(bars[0]!.h * 4, 1);
});
