// Files' Connect to a server box (#336): it takes the keyboard once, when it
// opens, and Esc gives the keyboard back to the button that opened it.
import { expect, test } from "@playwright/test";
import { filesView, NOW } from "./files-view";
import { mountApp } from "./harness";

test.use({ timezoneId: "UTC" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "files", { fs: filesView() });
  await expect(page.getByRole("option", { name: "Goa trip.zip," })).toBeVisible();
});

test("the server address box takes the keyboard once, and Esc gives it back to its button", async ({ page }) => {
  const open = page.getByRole("button", { name: "Connect to a server…" });
  const address = page.getByRole("textbox", { name: "Server address" });
  await open.click();
  await expect(address).toBeFocused();
  // Another field keeps the keyboard while the box is open, as the page redraws.
  await page.getByRole("button", { name: "Search this folder" }).click();
  const field = page.getByRole("searchbox", { name: "Filter this folder" });
  await expect(field).toBeFocused();
  await page.keyboard.type("goa");
  await expect(field).toHaveValue("goa");
  await expect(field).toBeFocused();
  await expect(address).toHaveValue("");
  // Esc closes it and the keyboard is back on the button that opened it.
  await address.click();
  await page.keyboard.press("Escape");
  await expect(address).toHaveCount(0);
  await expect(open).toBeFocused();
});
