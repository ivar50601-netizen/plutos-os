// Files: a choice made with Shift (#477) grows and shrinks from where it
// began, with the arrow keys and with a click.
import { expect, test } from "@playwright/test";
import { filesView, NOW, showDocuments } from "./files-view";
import { mountApp } from "./harness";

test.use({ timezoneId: "UTC" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "files", { fs: filesView() });
  await expect(page.getByRole("option", { name: "Goa trip.zip," })).toBeVisible();
});

test("Shift and the arrow keys grow the choice from where it started, and shrink it back", async ({ page }) => {
  await showDocuments(page);
  const chosen = () => page.locator('[role="option"][aria-selected="true"] .name').allTextContents();
  await page.getByRole("option", { name: "Bakery,", exact: false }).first().click();
  for (let i = 0; i < 3; i++) await page.keyboard.press("Shift+ArrowDown");
  expect(await chosen()).toEqual(["Bakery", "Taxes 2026", "Bakery plan.docx", "Holiday budget 2027.xlsx"]);
  await page.keyboard.press("Shift+ArrowUp");
  expect(await chosen()).toEqual(["Bakery", "Taxes 2026", "Bakery plan.docx"]);
  // Shift and a click grow it from the same place.
  await page.getByRole("option", { name: "March orders.xlsx," }).click({ modifiers: ["Shift"] });
  expect(await chosen()).toEqual(["Bakery", "Taxes 2026", "Bakery plan.docx", "Holiday budget 2027.xlsx", "Letter to landlord.docx", "March orders.xlsx"]);
  // An arrow without Shift starts again from where the keyboard is.
  await page.keyboard.press("ArrowUp");
  expect(await chosen()).toEqual(["Letter to landlord.docx"]);
  await page.keyboard.press("Shift+ArrowDown");
  expect(await chosen()).toEqual(["Letter to landlord.docx", "March orders.xlsx"]);
});
