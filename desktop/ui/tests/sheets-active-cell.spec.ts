// Sheets: the grid names the selected cell to a screen reader, as the arrow
// keys move, by pointing at it (aria-activedescendant) with a name that has
// its place and what it holds.
import { expect, test } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const BOOK = { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] };

test("Sheets: the grid points at the selected cell, and the cell says where it is", async ({ page }) => {
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      sheets_current: { open: false },
      sheets_new: BOOK,
      sheets_set_cell: { cells: [{ sheet: 0, row: 2, col: 2, shown: "7", input: "7", fmt: "general", bold: false, kind: "num" }] },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New spreadsheet", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Spreadsheet"]');
  await expect(frame.getByText("Opening…")).toHaveCount(0);
  const grid = frame.getByRole("grid");
  const selected = frame.locator('[role="gridcell"][aria-selected="true"]');
  await frame.locator('[data-cell="C3"]').click();
  await page.keyboard.type("7");
  await page.keyboard.press("Enter");
  await page.keyboard.press("ArrowUp");
  await expect(selected).toHaveAttribute("data-cell", "C3");
  const id = await selected.getAttribute("id");
  expect(id).toBeTruthy();
  await expect(grid).toHaveAttribute("aria-activedescendant", id!);
  // A cell with something in it says its place and its contents.
  await expect(selected).toHaveAttribute("aria-label", "C3, 7");
  // Moving on points at the next cell, and an empty cell says only its place.
  await page.keyboard.press("ArrowRight");
  await expect(selected).toHaveAttribute("data-cell", "D3");
  await expect(grid).toHaveAttribute("aria-activedescendant", (await selected.getAttribute("id"))!);
  await expect(selected).toHaveAttribute("aria-label", "D3");
});
