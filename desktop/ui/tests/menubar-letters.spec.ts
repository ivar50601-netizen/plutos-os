// The letter tiles of apps with no icon, in the menu bar's background items
// and the overview's windows: a whole letter, vowel signs and all (#346).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import type { TrayView } from "../src/gen/TrayView";
import { mount } from "./harness";

const BAR: Event = {
  event: "menu_bar",
  data: {
    front_app: "Firefox",
    front_detail: null,
    clock: "Fri 27 Nov  10:42",
    wifi: { ssid: "Home", strength: 74 },
    network: "wifi",
    battery: { percent: 82, charging: false },
    looking: false,
  },
};

function tray(id: string, title: string): TrayView {
  return { id, title, tooltip: "", icon: null, attention: false, has_menu: true };
}

function bg(items: TrayView[]): Event {
  return { event: "background", data: { media: null, tray: items } };
}

const open = (page: Parameters<typeof mount>[0], view: Event) => mount(page, "menubar", [BAR, view]);

test("an item's letter is a whole letter, with its vowel sign", async ({ page }) => {
  // நிலா starts with ந and the vowel sign ி: one letter, two code points.
  await open(page, bg([tray("t1", "நிலா")]));
  await expect(page.getByRole("button", { name: "நிலா" }).locator(".bg-letter")).toHaveText("நி");
});

test("a window's letter in the overview is a whole letter, with its vowel sign", async ({ page }) => {
  await mount(page, "overview", [
    {
      event: "overview",
      data: {
        spaces: [{ id: 1, name: "Work", current: true, windows: [{ id: 11, app: "நிலா", title: "Moon" }] }],
        timeline: [],
        note: null,
        local_model: false,
        can_undo_sort: false,
      },
    },
  ]);
  await expect(page.locator('[data-window="11"] .icon')).toHaveText("நி");
});
