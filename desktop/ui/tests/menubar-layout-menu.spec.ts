// The menu bar's keyboard layout menu, with the mock bridge in place of the
// shell: the layout in use is a chosen radio item, so a screen reader says so,
// and its tick is drawn but not read out as part of its name.
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, clearCalls, mount } from "./harness";

const BAR: Event = {
  event: "menu_bar",
  data: {
    front_app: "Firefox",
    front_detail: "",
    clock: "Fri 27 Nov  10:42",
    wifi: { ssid: "Home", strength: 74 },
    network: "wifi",
    battery: { percent: 82, charging: false },
    looking: false,
  },
};

const LAYOUTS: Event = {
  event: "keyboard_layout",
  data: { names: ["us", "in", "ara"], labels: ["English", "Tamil", "Arabic"], current: 1 },
};

test("the layout menu says which layout is on, and picks another", async ({ page }) => {
  await mount(page, "menubar", [BAR, LAYOUTS]);
  await page.locator('[data-part="layout"]').click();
  const menu = page.getByRole("menu", { name: "Keyboard layout" });
  await expect(menu).toBeVisible();
  const items = menu.getByRole("menuitemradio");
  await expect(items).toHaveCount(3);
  // The names are the layouts' own, with no tick in them.
  for (const name of ["English", "Tamil", "Arabic"]) {
    await expect(menu.getByRole("menuitemradio", { name, exact: true })).toHaveCount(1);
  }
  await expect(menu.getByRole("menuitemradio", { name: "Tamil", exact: true })).toHaveAttribute("aria-checked", "true");
  await expect(menu.getByRole("menuitemradio", { name: "English", exact: true })).toHaveAttribute("aria-checked", "false");
  await expect(menu.getByRole("menuitemradio", { checked: true })).toHaveText("Tamil");
  // The tick is still drawn before the one in use, and only there.
  const tick = (name: string) =>
    menu
      .getByRole("menuitemradio", { name, exact: true })
      .evaluate((el) => getComputedStyle(el, "::before").content);
  expect(await tick("Tamil")).toContain("\u2713");
  expect(await tick("English")).not.toContain("\u2713");
  await clearCalls(page);
  await menu.getByRole("menuitemradio", { name: "Arabic", exact: true }).click();
  await expect.poll(() => calls(page)).toContainEqual({ call: "keyboard_layout_set", args: { index: 2 } });
});
