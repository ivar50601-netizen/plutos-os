// Every app's page follows the system's high contrast as its window tells it
// (`{"event":"contrast","data":{"high":true}}`, from app-host's window.rs),
// since WebKitGTK's GTK 4 build never matches `prefers-contrast`. The frame
// (startApp) listens, so an app needn't: the Calculator and Settings never
// did on their own.
import { expect, test } from "@playwright/test";
import { emitApp, mountApp } from "./harness";

const contrast = (high: boolean) => ({ event: "contrast", data: { high } });

for (const app of ["calculator", "settings", "notes"]) {
  test(`${app}: the window's contrast reaches the page`, async ({ page }) => {
    await mountApp(page, app);
    const html = page.locator("html");
    await expect(html).not.toHaveAttribute("data-hc");
    await emitApp(page, contrast(true));
    await expect(html).toHaveAttribute("data-hc", "");
    await emitApp(page, contrast(false));
    await expect(html).not.toHaveAttribute("data-hc");
  });
}

test("the system's own setting counts too, whatever the window said", async ({ page }) => {
  await mountApp(page, "calculator");
  const html = page.locator("html");
  await page.emulateMedia({ contrast: "more" });
  await expect(html).toHaveAttribute("data-hc", "");
  await emitApp(page, contrast(false));
  await expect(html).toHaveAttribute("data-hc", "");
  await page.emulateMedia({ contrast: "no-preference" });
  await expect(html).not.toHaveAttribute("data-hc");
});
