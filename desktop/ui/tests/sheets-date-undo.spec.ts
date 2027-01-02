// Typing a date gives a cell with no format of its own the Date format. Undo
// puts the cell back as it was, its format too (the module says what it was),
// so a number typed there next is not shown as a date in 1900.
import { expect, test } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const BOOK = { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] };
const DATE = { sheet: 0, row: 1, col: 0, shown: "2026-01-05", input: "2026-01-05", fmt: "date", bold: false, kind: "num" };

test("Sheets: Undo of a typed date takes its Date format back too", async ({ page }) => {
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      sheets_current: { open: false },
      sheets_new: BOOK,
      sheets_set_cell: { cells: [DATE], was: [{ row: 1, col: 0, input: "", fmt: "general" }] },
      sheets_apply: { cells: [], was: [] },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New spreadsheet", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await expect(frame.getByText("Opening…")).toHaveCount(0);
  await frame.locator('[data-cell="A2"]').click();
  await page.keyboard.type("5/1/2026");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_set_cell").length).toBe(1);
  await page.keyboard.press("Control+z");
  const applied = async () => (await appCalls(page)).filter((c) => c.call === "sheets_apply");
  await expect.poll(async () => (await applied()).length).toBe(1);
  expect((await applied())[0]!.args).toMatchObject({ edits: [{ row: 1, col: 0, input: "", fmt: "general" }] });
  // Redo types the date again; the module gives it the Date format as when it was typed.
  await page.keyboard.press("Control+y");
  await expect.poll(async () => (await applied()).length).toBe(2);
  expect((await applied())[1]!.args).toMatchObject({ edits: [{ row: 1, col: 0, input: "5/1/2026" }] });
});
