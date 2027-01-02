// Groups of choices in a right-to-left layout, with the mock bridge in place
// of the shell.
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { mount } from "./harness";

// Groups of choices in a right-to-left layout: the next choice is on the
// left, so Left moves to it and Right goes back. Up, Down, Home and End are
// as they are left to right. The control centre's sound outputs, and first
// run's spending limit (three choices each, so next and back differ).
async function inDirection(page: Page, dir: "ltr" | "rtl") {
  await page.addInitScript((d) => {
    document.addEventListener("DOMContentLoaded", () => (document.documentElement.dir = d));
  }, dir);
}

const CONTROL_EVENT: Event = {
  event: "control",
  data: {
    opened: true,
    bluetooth: true,
    focus: false,
    night_light: false,
    brightness: 70,
    volume: 40,
    outputs: [
      { node: 57, name: "Speakers", default: true },
      { node: 61, name: "HDMI", default: false },
      { node: 64, name: "Headphones", default: false },
    ],
    device_only: false,
  },
};

const FIRST_RUN_KEY = {
  event: "first_run",
  data: {
    step: "key",
    steps: ["where", "key", "privacy"],
    index: 1,
    places: "device_and_cloud",
    key_saved: false,
    cap_usd: 5,
    model_note: "",
    location: false,
    time_zone: "Asia/Dubai",
    importer: false,
    bring: {
      state: "idle",
      bundles: [],
      locked: 0,
      done_files: 0,
      total_files: 0,
      renamed: 0,
      left_out: 0,
      words: null,
    },
    error: null,
  },
} as Event;

for (const [dir, next, back] of [
  ["rtl", "ArrowLeft", "ArrowRight"],
  ["ltr", "ArrowRight", "ArrowLeft"],
] as const) {
  test(`${dir}: in a group of choices ${next} moves to the next one, ${back} goes back`, async ({ page }) => {
    await inDirection(page, dir);
    await mount(page, "control", [CONTROL_EVENT], {
      replies: {
        net_wifi_list: { ok: { enabled: true, available: true, switched_off: false, networks: [] } },
        agent_tiers: { ok: [] },
      },
    });
    const group = page.getByRole("radiogroup", { name: "Sound output" });
    const [speakers, hdmi, phones] = ["Speakers", "HDMI", "Headphones"].map((name) => group.getByRole("radio", { name }));
    await expect(speakers!).toHaveAttribute("aria-checked", "true");
    expect(await group.evaluate((el) => getComputedStyle(el).direction)).toBe(dir);
    await speakers!.focus();
    await page.keyboard.press(next);
    await expect(hdmi!).toBeFocused();
    await page.keyboard.press(back);
    await expect(speakers!).toBeFocused();
    await page.keyboard.press(back);
    await expect(phones!).toBeFocused();
    // Up and Down, Home and End don't depend on the direction.
    await page.keyboard.press("ArrowDown");
    await expect(speakers!).toBeFocused();
    await page.keyboard.press("ArrowUp");
    await expect(phones!).toBeFocused();
    await page.keyboard.press("Home");
    await expect(speakers!).toBeFocused();
    await page.keyboard.press("End");
    await expect(phones!).toBeFocused();
  });

  test(`${dir}: first run's spending limit, ${next} moves to the next one`, async ({ page }) => {
    await inDirection(page, dir);
    await mount(page, "firstrun", [FIRST_RUN_KEY]);
    const group = page.getByRole("radiogroup", { name: "Spending limit" });
    const [two, five, ten] = ["$2 a month", "$5 a month", "$10 a month"].map((name) => group.getByRole("radio", { name }));
    await expect(five!).toHaveAttribute("aria-checked", "true");
    await five!.focus();
    await page.keyboard.press(next);
    await expect(ten!).toBeFocused();
    await page.keyboard.press(back);
    await page.keyboard.press(back);
    await expect(two!).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(five!).toBeFocused();
    await page.keyboard.press("End");
    await expect(ten!).toBeFocused();
  });
}
