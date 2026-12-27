// Settings' Power page: its timers, with src/lib/mock-appbridge.ts in place of
// the app host (the real backend is pikko-settings' power and prefs modules,
// tested in Rust). The page shows minutes; screen off and lock are stored in
// seconds, sleep in minutes. Each setting gets its own `prefs_get` answer
// through the mock's "prefs_get:<key>" replies.
import { expect, test, type Page } from "@playwright/test";
import type { PowerReply } from "../src/gen/apps/PowerReply";
import { appCalls, mountApp } from "./harness";

const LAPTOP: PowerReply = {
  battery: { percent: 80, state: "discharging", health_percent: null },
  profile: null,
  profiles: [],
  windows_entry: false,
};

/** What the host has stored: two minutes, five minutes, right away, 30 and 60 minutes. */
const STORED = {
  "prefs_get:screen_off_battery": { int: 120 },
  "prefs_get:screen_off_power": { int: 300 },
  "prefs_get:lock_after_off": { int: 1 },
  "prefs_get:sleep_battery_minutes": { int: 30 },
  "prefs_get:sleep_ac_minutes": { int: 60 },
  "prefs_get:lid_close_action": { str: "sleep" },
  "prefs_get:battery_saver_auto": { bool: false },
};

async function openPower(page: Page, over: Record<string, unknown> = {}) {
  await mountApp(page, "settings", { page: "power", replies: { power_info: LAPTOP, prefs_set: null, ...STORED, ...over } });
}

const timer = (page: Page, label: string) => page.getByLabel(label, { exact: true });
const shown = (page: Page, label: string) => timer(page, label).locator("option:checked");

async function sets(page: Page) {
  return (await appCalls(page)).filter((c) => c.call === "prefs_set");
}

test("each power timer shows the time stored for it", async ({ page }) => {
  await openPower(page);
  await expect(shown(page, "Turn the screen off after, on battery")).toHaveText("2 minutes");
  await expect(shown(page, "Turn the screen off after, on power")).toHaveText("5 minutes");
  await expect(shown(page, "Lock after the screen is off")).toHaveText("Right away");
  await expect(shown(page, "Sleep after, on battery")).toHaveText("30 minutes");
  await expect(shown(page, "Sleep after, on power")).toHaveText("60 minutes");
  expect(await sets(page)).toEqual([]);
});

test("a new choice writes seconds for screen off and lock, minutes for sleep", async ({ page }) => {
  await openPower(page);
  await timer(page, "Turn the screen off after, on battery").selectOption({ label: "10 minutes" });
  await timer(page, "Lock after the screen is off").selectOption({ label: "15 minutes" });
  await timer(page, "Sleep after, on power").selectOption({ label: "Never" });
  await timer(page, "Sleep after, on battery").selectOption({ label: "10 minutes" });
  await expect.poll(() => sets(page)).toEqual([
    { call: "prefs_set", args: { pref: "screen_off_battery", value: { int: 600 } } },
    { call: "prefs_set", args: { pref: "lock_after_off", value: { int: 900 } } },
    { call: "prefs_set", args: { pref: "sleep_ac_minutes", value: { int: 0 } } },
    { call: "prefs_set", args: { pref: "sleep_battery_minutes", value: { int: 10 } } },
  ]);
  await expect(shown(page, "Sleep after, on battery")).toHaveText("10 minutes");
});

test("a stored time outside the choices stays as Custom until another is picked", async ({ page }) => {
  // Seven minutes, set from a terminal: not one of the screen-off choices.
  await openPower(page, { "prefs_get:screen_off_power": { int: 420 } });
  const screen = timer(page, "Turn the screen off after, on power");
  await expect(shown(page, "Turn the screen off after, on power")).toHaveText("Custom: 7 minutes");
  // The page asks for the power info again as it comes back into focus; the custom time stays.
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "power_info").length).toBeGreaterThan(1);
  await expect(shown(page, "Turn the screen off after, on power")).toHaveText("Custom: 7 minutes");
  expect(await sets(page)).toEqual([]);
  // Picking another choice writes it, and the custom time leaves the list.
  await screen.selectOption({ label: "5 minutes" });
  await expect.poll(() => sets(page)).toEqual([
    { call: "prefs_set", args: { pref: "screen_off_power", value: { int: 300 } } },
  ]);
  await expect(screen.locator("option", { hasText: "Custom" })).toHaveCount(0);
});

test("a refused write shows the host's words and the old time comes back", async ({ page }) => {
  await openPower(page, { prefs_set: { err: "Only someone who looks after this computer can change that." } });
  const sleep = timer(page, "Sleep after, on battery");
  await sleep.selectOption({ label: "120 minutes" });
  await expect(page.getByRole("alert")).toHaveText("Only someone who looks after this computer can change that.");
  await expect(shown(page, "Sleep after, on battery")).toHaveText("30 minutes");
  await expect(sleep).toHaveValue("30");
});
