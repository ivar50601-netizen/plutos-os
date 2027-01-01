// Menu bar: a mark for a question the home asks while windows cover it.
// Pressing it, by pointer or keyboard, opens the question (#410).
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, clearCalls, emit, mount } from "./harness";

const BAR: Event = {
  event: "menu_bar",
  data: {
    front_app: "Firefox",
    front_detail: "firefox_firefox · Plutos OS",
    clock: "Fri 27 Nov  10:42",
    wifi: { ssid: "Home", strength: 74 },
    network: "wifi",
    battery: { percent: 82, charging: false },
    looking: false,
  },
};

const waiting = (n: number): Event => ({ event: "home_questions", data: { waiting: n } });
const mark = (page: Page) => page.locator('[data-part="question"]');
const opened = async (page: Page) =>
  (await calls(page)).filter((c) => c.call === "shell_open" && (c.args as { target: string }).target === "question");

test("a covered question shows a mark that opens it", async ({ page }) => {
  await mount(page, "menubar", [BAR]);
  await expect(mark(page)).toHaveCount(0);
  await emit(page, waiting(1));
  const button = page.getByRole("button", { name: "Needs your OK: show the question", exact: true });
  await expect(button).toBeVisible();
  await expect(button).toHaveText("Needs your OK");
  await clearCalls(page);
  await button.click();
  await expect.poll(() => opened(page)).toHaveLength(1);
});

test("the mark says how many wait, and goes when none does", async ({ page }) => {
  await mount(page, "menubar", [BAR, waiting(3)]);
  const button = page.getByRole("button", { name: "3 need your OK: show the questions", exact: true });
  await expect(button).toHaveText("3 need your OK");
  await emit(page, waiting(0));
  await expect(mark(page)).toHaveCount(0);
});

test("the mark is reached and pressed from the keyboard", async ({ page }) => {
  await mount(page, "menubar", [BAR, waiting(1)]);
  const button = page.getByRole("button", { name: "Needs your OK: show the question", exact: true });
  await button.focus();
  await expect(button).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => opened(page)).toHaveLength(1);
});

test("the mark's name starts with the words it shows", async ({ page }) => {
  // Label in Name: a person who says what they see ("Needs your OK") reaches it.
  await mount(page, "menubar", [BAR, waiting(1)]);
  for (const n of [1, 2]) {
    await emit(page, waiting(n));
    const shown = (await mark(page).innerText()).trim();
    const name = await mark(page).getAttribute("aria-label");
    expect(name?.startsWith(shown), `${name} / ${shown}`).toBe(true);
  }
});

test("pressed while the bar holds the keyboard, the mark gives it back first", async ({ page }) => {
  // The question takes the keyboard, as anything the bar opens does.
  await mount(page, "menubar", [BAR, waiting(1)]);
  await emit(page, { event: "keyboard_focus" });
  const button = page.getByRole("button", { name: "Needs your OK: show the question", exact: true });
  await button.focus();
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect
    .poll(async () =>
      (await calls(page)).map((c) => c.call).filter((c) => c === "surface_release_keyboard" || c === "shell_open"),
    )
    .toEqual(["surface_release_keyboard", "shell_open"]);
  expect(await opened(page)).toHaveLength(1);
});
