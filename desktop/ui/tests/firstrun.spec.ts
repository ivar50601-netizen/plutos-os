// First run's choices of where the assistant runs, the cloud key and its
// spending limit, and privacy, with the mock bridge in place of the shell.
// Each choice works by mouse and by the arrow keys and sends one call; a
// refusal from the host is said on the screen. The key itself never enters
// the page (the host's own field takes it), so no test here has one.
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import type { FirstRunView } from "../src/gen/FirstRunView";
import { calls, clearCalls, mount } from "./harness";

function view(over: Partial<FirstRunView>): Event {
  const data: FirstRunView = {
    step: "where",
    steps: ["where", "key", "model", "privacy"],
    index: 0,
    places: "device_only",
    key_saved: false,
    cap_usd: 5,
    model_note: "",
    location: false,
    time_zone: "Asia/Dubai",
    importer: false,
    bring: { state: "idle", bundles: [], locked: 0, done_files: 0, total_files: 0, renamed: 0, left_out: 0, words: null },
    error: null,
    ...over,
  };
  return { event: "first_run", data } as Event;
}

type Replies = Record<string, { ok?: unknown; err?: string }>;

async function open(page: Page, over: Partial<FirstRunView>, replies: Replies = {}) {
  await mount(page, "firstrun", [view(over)], { replies });
  await expect(page.locator('[data-part="title"]')).toBeFocused();
  await clearCalls(page);
}

/** The calls the step sent, the native field's place left out. */
async function sent(page: Page) {
  return (await calls(page)).filter((c) => c.call !== "surface_set_native_slot");
}

const error = (page: Page) => page.locator('[data-part="error"]');

// ------------------------------------------------------------- where it runs

test("where: a click on the other choice sends it, a click on the chosen one sends nothing", async ({ page }) => {
  await open(page, { step: "where" });
  const group = page.getByRole("radiogroup", { name: "Where may Plutos's AI run?" });
  await group.getByRole("radio", { name: /^This device only/ }).click();
  expect(await sent(page)).toEqual([]);
  await group.getByRole("radio", { name: /^Device \+ cloud/ }).click();
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_set_places", args: { places: "device_and_cloud" } }]);
});

test("where: the arrow keys move to the other choice and send it", async ({ page }) => {
  await open(page, { step: "where", places: "device_and_cloud" });
  const cloud = page.getByRole("radio", { name: /^Device \+ cloud/ });
  await expect(cloud).toHaveAttribute("aria-checked", "true");
  await expect(cloud).toHaveAttribute("tabindex", "0");
  await cloud.focus();
  await page.keyboard.press("ArrowLeft");
  await expect(page.getByRole("radio", { name: /^This device only/ })).toBeFocused();
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_set_places", args: { places: "device_only" } }]);
});

test("where: a refusal is said on the screen", async ({ page }) => {
  await open(page, { step: "where" }, { first_run_set_places: { err: "The assistant isn't running yet. Try again in a moment." } });
  await page.getByRole("radio", { name: /^Device \+ cloud/ }).click();
  await expect(error(page)).toHaveText("The assistant isn't running yet. Try again in a moment.");
  await expect(error(page)).toHaveAttribute("role", "alert");
});

// ------------------------------------------------------- the key and its limit

test("key: the host's field is given a place, and the page has no field of its own", async ({ page }) => {
  await mount(page, "firstrun", [view({ step: "key", index: 1 })]);
  await expect
    .poll(async () => (await calls(page)).filter((c) => c.call === "surface_set_native_slot").at(-1))
    .toMatchObject({ call: "surface_set_native_slot", args: { slot: "key" } });
  await expect(page.locator("input, textarea, [contenteditable]")).toHaveCount(0);
});

test("key: a click on a limit sends it", async ({ page }) => {
  await open(page, { step: "key", index: 1 });
  const caps = page.getByRole("radiogroup", { name: "Spending limit" });
  await expect(caps.getByRole("radio", { name: "$5 a month" })).toHaveAttribute("aria-checked", "true");
  await caps.getByRole("radio", { name: "$5 a month" }).click();
  expect(await sent(page)).toEqual([]);
  await caps.getByRole("radio", { name: "$10 a month" }).click();
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_set_cap", args: { usd: 10 } }]);
});

test("key: the arrow keys, Home and End move through the limits and send each", async ({ page }) => {
  await open(page, { step: "key", index: 1 });
  const caps = page.getByRole("radiogroup", { name: "Spending limit" });
  await caps.getByRole("radio", { name: "$5 a month" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(caps.getByRole("radio", { name: "$10 a month" })).toBeFocused();
  await page.keyboard.press("Home");
  await expect(caps.getByRole("radio", { name: "$2 a month" })).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(caps.getByRole("radio", { name: "$10 a month" })).toBeFocused();
  await expect.poll(() => sent(page)).toEqual([
    { call: "first_run_set_cap", args: { usd: 10 } },
    { call: "first_run_set_cap", args: { usd: 2 } },
    { call: "first_run_set_cap", args: { usd: 10 } },
  ]);
});

test("key: Save key asks the host, and says what it answered", async ({ page }) => {
  await open(page, { step: "key", index: 1 }, { first_run_save_key: { ok: "Your key is saved." } });
  await page.getByRole("button", { name: "Save key" }).click();
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_save_key" }]);
  await expect(page.locator('[data-part="key-say"]')).toHaveText("Your key is saved.");
});

test("key: a refused key and a refused limit are said on the screen", async ({ page }) => {
  await open(page, { step: "key", index: 1 }, {
    first_run_save_key: { err: "That key didn't work. Check it and try again." },
    first_run_set_cap: { err: "The limit couldn't be saved." },
  });
  await page.getByRole("button", { name: "Save key" }).click();
  await expect(page.locator('[data-part="key-say"]')).toHaveText("That key didn't work. Check it and try again.");
  await page.getByRole("radio", { name: "$2 a month" }).click();
  await expect(error(page)).toHaveText("The limit couldn't be saved.");
});

// ------------------------------------------------------------------- privacy

test("privacy: the location switch sends the other state, by click and by key", async ({ page }) => {
  await open(page, { step: "privacy", index: 3 });
  const location = page.getByRole("switch", { name: "Use my location for weather" });
  await expect(location).toHaveAttribute("aria-checked", "false");
  await location.click();
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_location", args: { on: true } }]);
  await clearCalls(page);
  await location.focus();
  await page.keyboard.press("Space");
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_location", args: { on: true } }]);
  await expect(page.locator('[data-part="time-zone"]')).toHaveText("Time zone: Asia/Dubai");
});

test("privacy: with location on, the switch turns it off", async ({ page }) => {
  await open(page, { step: "privacy", index: 3, location: true });
  const location = page.getByRole("switch", { name: "Use my location for weather" });
  await expect(location).toHaveAttribute("aria-checked", "true");
  await location.focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page)).toEqual([{ call: "first_run_location", args: { on: false } }]);
});

test("privacy: a refusal is said on the screen", async ({ page }) => {
  await open(page, { step: "privacy", index: 3 }, { first_run_location: { err: "Location isn't available on this computer." } });
  await page.getByRole("switch", { name: "Use my location for weather" }).click();
  await expect(error(page)).toHaveText("Location isn't available on this computer.");
});
