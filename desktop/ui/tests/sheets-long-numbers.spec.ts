// Sheets: a number too wide for its column keeps its first digits and its
// minus sign, and shows that it is cut, instead of losing its start.
import { expect, test } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const BOOK = { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] };
const num = (row: number, shown: string) => ({ sheet: 0, row, col: 0, shown, input: shown, fmt: "general", bold: false, kind: "num" });

test("Sheets: a long number keeps its start and shows it is cut", async ({ page }) => {
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      sheets_current: { open: false },
      sheets_new: BOOK,
      sheets_set_cell: { cells: [num(0, "5123456789012"), num(1, "-98765432101234"), num(2, "12")] },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New spreadsheet", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await expect(frame.getByText("Opening…")).toHaveCount(0);
  await frame.locator('[data-cell="C9"]').click();
  await page.keyboard.type("1");
  await page.keyboard.press("Enter");
  // The host's answer holds three numbers (A1 to A3).
  for (const [cell, text] of [["A1", "5123456789012"], ["A2", "-98765432101234"]] as const) {
    const c = frame.locator(`[data-cell="${cell}"]`);
    await expect(c).toHaveText(text);
    const start = await c.evaluate((el) => {
      const range = document.createRange();
      range.selectNodeContents(el);
      return { text: range.getBoundingClientRect().left, cell: el.getBoundingClientRect().left };
    });
    expect(start.text, `${cell}'s first digit is inside its cell`).toBeGreaterThanOrEqual(start.cell);
    expect(await c.evaluate((el) => getComputedStyle(el).textOverflow)).toBe("ellipsis");
  }
  // A short number still lines up at the right edge.
  const short = frame.locator('[data-cell="A3"]');
  await expect(short).toHaveText("12");
  const edge = await short.evaluate((el) => {
    const range = document.createRange();
    range.selectNodeContents(el);
    return el.getBoundingClientRect().right - range.getBoundingClientRect().right;
  });
  expect(edge).toBeLessThan(10);
});
