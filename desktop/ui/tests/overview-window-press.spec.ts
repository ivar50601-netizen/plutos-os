// Overview: pressing a window brings up that window, not the last one of
// its space, and leaves the space's other minimised windows as they are:
// the host is asked for that one window, not for its space (#419).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, mount } from "./harness";

const SPACES: Event = {
  event: "overview",
  data: {
    spaces: [
      {
        id: 1,
        name: "Work",
        current: true,
        windows: [
          { id: 11, app: "Text Editor", title: "First" },
          { id: 12, app: "Text Editor", title: "Second" },
          { id: 13, app: "Text Editor", title: "Third" },
        ],
      },
      { id: 2, name: "Home", current: false, windows: [{ id: 21, app: "Music", title: "Blue in Green" }] },
    ],
    timeline: [],
    note: null,
    local_model: false,
    can_undo_sort: false,
  },
};

const sent = async (page: Parameters<typeof mount>[0]) =>
  (await calls(page)).filter((c) => c.call === "windows_act" || c.call === "spaces_go");

test("pressing a window asks for that window, by click or by Enter", async ({ page }) => {
  await mount(page, "overview", [SPACES]);
  await page.locator('[data-window="11"]').click();
  await expect.poll(() => sent(page)).toEqual([{ call: "windows_act", args: { id: 11, action: "activate" } }]);
  // One in another space too: the host shows its space first.
  await page.locator('[data-window="21"]').focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page)).toEqual([
    { call: "windows_act", args: { id: 11, action: "activate" } },
    { call: "windows_act", args: { id: 21, action: "activate" } },
  ]);
});

test("pressing a space's own name still shows the whole space", async ({ page }) => {
  await mount(page, "overview", [SPACES]);
  await page.getByRole("button", { name: "Go to Home" }).click();
  await expect.poll(() => sent(page)).toEqual([{ call: "spaces_go", args: { id: 2 } }]);
});

test("a window that closed meanwhile says so in the host's words", async ({ page }) => {
  await mount(page, "overview", [SPACES], { replies: { windows_act: { err: "That window is closed." } } });
  await page.locator('[data-window="12"]').click();
  await expect(page.locator(".notice[role=status]")).toHaveText("That window is closed.");
});
