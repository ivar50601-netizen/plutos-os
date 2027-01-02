// Changing a cell's number format is a step Undo takes back (and Redo puts in
// again); it no longer skips to the last thing typed, in another cell.
import { expect, test } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const BOOK = { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] };
const cell = (row: number, input: string, fmt: string) => ({ sheet: 0, row, col: 0, shown: input, input, fmt, bold: false, kind: "num" });

test("Sheets: Undo after a format change takes the format back, not the typed text", async ({ page }) => {
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      sheets_current: { open: false },
      sheets_new: BOOK,
      sheets_set_cell: { cells: [cell(1, "42", "general")] },
      sheets_set_format: { cells: [cell(0, "", "percent")] },
      sheets_apply: { cells: [] },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New spreadsheet", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await expect(frame.getByText("Opening…")).toHaveCount(0);
  await frame.locator('[data-cell="A2"]').click();
  await page.keyboard.type("42");
  await page.keyboard.press("Enter");
  await frame.locator('[data-cell="A1"]').click();
  await frame.getByRole("combobox", { name: "Number format", exact: true }).click();
  await frame.getByRole("option", { name: "Percent", exact: true }).click();
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_set_format").length).toBe(1);
  await page.keyboard.press("Control+z");
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_set_format").length).toBe(2);
  const calls = await appCalls(page);
  const last = calls.filter((c) => c.call === "sheets_set_format").at(-1)!;
  expect(last.args).toMatchObject({ row: 0, col: 0, fmt: "general" });
  // The typed 42 in A2 stayed.
  expect(calls.filter((c) => c.call === "sheets_apply")).toHaveLength(0);
  // Redo puts the format in again.
  await page.keyboard.press("Control+y");
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "sheets_set_format").length).toBe(3);
  const again = (await appCalls(page)).filter((c) => c.call === "sheets_set_format").at(-1)!;
  expect(again.args).toMatchObject({ row: 0, col: 0, fmt: "percent" });
});
