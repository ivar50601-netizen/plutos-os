// Settings' Power page: how a stored timer outside the list is named, with
// src/lib/mock-appbridge.ts in place of the app host.
import { expect, test } from "@playwright/test";
import { mountApp } from "./harness";

// Power's timers: a stored time that isn't one of the choices is named in
// seconds under a minute, and "minute" for exactly one. The mock answers every
// prefs_get alike, so each timer holds the same number: seconds for screen off
// and lock, minutes for sleep. A desktop computer: one row of each.
const DESKTOP_POWER = { battery: null, profile: null, profiles: [], windows_entry: false };

for (const [stored, screen, sleep] of [
  [1, "Custom: 1 second", "Custom: 1 minute"],
  [45, "Custom: 45 seconds", "Custom: 45 minutes"],
  [90, "Custom: 1.5 minutes", "Custom: 90 minutes"],
] as const) {
  test(`Power names a stored ${stored} as "${screen}" and "${sleep}"`, async ({ page }) => {
    await mountApp(page, "settings", { page: "power", replies: { power_info: DESKTOP_POWER, prefs_get: { int: stored } } });
    const screenOff = page.getByLabel("Turn the screen off after", { exact: true });
    await expect(screenOff).toHaveValue(String(stored));
    await expect(screenOff.locator("option:checked")).toHaveText(screen);
    await expect(page.getByLabel("Sleep after", { exact: true }).locator("option:checked")).toHaveText(sleep);
  });
}
