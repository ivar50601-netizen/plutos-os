// Weather. The host's answers are canned; the real host is Rust (desktop/apps/weather/backend).
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, emitApp, mountApp, setReply } from "../../../ui/tests/harness";
import type { WeatherView } from "../ui/gen/WeatherView";
import { DEVICE_ONLY, LONDON, MUMBAI, NO_ANSWER, NOWHERE, OSLO, UNKNOWN, weather } from "./weather-view";

/** What each `call` asked for. */
const made = async (page: Page, call: string): Promise<unknown[]> =>
  (await appCalls(page)).filter((c) => c.call === call).map((c) => ("args" in c ? c.args : null));

async function open(page: Page, view: WeatherView) {
  await mountApp(page, "weather", {
    replies: { weather_view: view, weather_refresh: view, weather_find: { places: [OSLO, LONDON] }, weather_open: null },
  });
  await expect.poll(async () => (await made(page, "weather_refresh")).length).toBeGreaterThan(0);
}

/** What the host says from now on, to `call` and to the look for a newer forecast that follows. */
async function then(page: Page, call: string, view: WeatherView) {
  await setReply(page, call, view);
  await setReply(page, "weather_refresh", view);
}

const now = (page: Page) => page.getByRole("region", { name: "Now" });
const title = (page: Page) => page.getByRole("heading", { level: 1 });
const field = (page: Page) => page.getByRole("combobox", { name: "Add a city" });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

test("the first city: found by its name, added and asked for", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-23T14:00:00") });
  await open(page, NOWHERE);
  await expect(title(page)).toHaveText("Weather");
  await expect(field(page)).toBeFocused();
  await expect(field(page)).toHaveAccessibleDescription(/^The forecast comes from MET Norway\. .* never where you are\. .* sees and keeps your internet address/);
  await page.keyboard.insertText("lo");
  const found = page.getByRole("option");
  await expect(found).toHaveText(["Oslo, Norway", "London, Canada"]);
  expect((await made(page, "weather_find")).at(-1)).toEqual({ text: "lo" });
  await page.keyboard.press("ArrowDown");
  await expect(found.nth(1)).toHaveAttribute("aria-selected", "true");
  await expect(field(page)).toHaveAttribute("aria-activedescendant", "found-1");

  await setReply(page, "weather_add", weather({ ...UNKNOWN, places: [LONDON], shown: LONDON.id }));
  await setReply(page, "weather_refresh", weather({ places: [LONDON], shown: LONDON.id }));
  await page.clock.pauseAt(new Date("2026-12-23T14:30:00"));
  await page.evaluate(() => void (window.__mockApp!.delays.weather_refresh = 1000));
  await page.keyboard.press("Enter");
  await expect(page.getByText("Getting the forecast…")).toBeVisible();
  expect(await made(page, "weather_add")).toEqual([{ id: LONDON.id, at: null }]);
  await expect(now(page)).toHaveCount(0);
  await page.clock.runFor(1000);
  await expect(now(page)).toContainText("−3°");
  await expect(page.getByText("Getting the forecast…")).toHaveCount(0);
  await expect(field(page)).toHaveValue("");
  await expect(field(page)).toBeFocused();
});

test("now, the next hours, the next days, and where they come from", async ({ page }) => {
  await open(page, weather({ zone: "The times below are those in Oslo: 4 hours 30 minutes behind you." }));
  await expect(title(page)).toHaveText("Oslo");
  await expect(page.getByRole("main")).toContainText("Updated today at 14:05");
  await expect(page.getByRole("main")).toContainText("The times below are those in Oslo: 4 hours 30 minutes behind you.");
  await expect(now(page)).toContainText("−3°");
  await expect(now(page)).toContainText("Light snow");
  await expect(now(page).getByRole("term")).toHaveText(["Rain or snow", "Wind", "Humidity"]);
  await expect(now(page).getByRole("definition")).toHaveText(["0.4 mm until 15:00", "3 m/s from the south-west", "81%"]);
  const hours = page.getByRole("region", { name: "Next hours" }).getByRole("listitem");
  await expect(hours).toHaveCount(24);
  await expect(hours.nth(2)).toHaveText("17:00 Light snow −2° 0.2 mm");
  const days = page.getByRole("region", { name: "Next days" }).getByRole("row");
  await expect(days).toHaveCount(10);
  await expect(days.nth(0).getByRole("columnheader")).toHaveText(["Day", "Sky", "Rain or snow", "Wind", "Low", "High"]);
  await expect(days.nth(2).getByRole("rowheader")).toHaveText("Tomorrow");
  await expect(days.nth(2).getByRole("cell")).toHaveText(["Cloudy", "1.4 mm", "3 m/s", "−5°", "1°"]);

  await button(page, "Based on data from MET Norway").click();
  await button(page, "Licence: CC BY 4.0").click();
  expect(await made(page, "weather_open")).toEqual([{ what: "source" }, { what: "licence" }]);
});

test("another city, then one removed and put back, by the keyboard", async ({ page }) => {
  await open(page, weather());
  const cities = page.getByRole("radiogroup", { name: "Cities" }).getByRole("radio");
  await expect(cities).toHaveText(["Oslo", "Mumbai", "London, Canada"]);
  await then(page, "weather_show", weather({ shown: MUMBAI.id }));
  await cities.first().focus();
  await page.keyboard.press("ArrowRight");
  await expect(title(page)).toHaveText("Mumbai");
  expect(await made(page, "weather_show")).toEqual([{ id: MUMBAI.id }]);
  await expect(page.getByRole("status").last()).toHaveText("Mumbai, −3°, Light snow");

  await then(page, "weather_remove", weather({ places: [OSLO, LONDON], shown: LONDON.id }));
  await button(page, "Remove Mumbai").focus();
  await page.keyboard.press("Enter");
  // Not on what removes the next one.
  await expect(button(page, "Undo: Mumbai was removed")).toBeFocused();
  await expect(cities).toHaveText(["Oslo", "London, Canada"]);
  expect(await made(page, "weather_remove")).toEqual([{ id: MUMBAI.id }]);

  await then(page, "weather_add", weather({ shown: MUMBAI.id }));
  await page.keyboard.press("Enter");
  await expect(title(page)).toHaveText("Mumbai");
  await expect(title(page)).toBeFocused();
  expect(await made(page, "weather_add")).toEqual([{ id: MUMBAI.id, at: 1 }]);
  await expect(page.getByText("was removed")).toHaveCount(0);
});

test("no answer is said beside the last forecast, and asked for again when the person wants it", async ({ page }) => {
  await open(page, weather({ trouble: NO_ANSWER }));
  await expect(page.getByRole("status").first()).toHaveText(NO_ANSWER.words);
  await expect(now(page)).toBeVisible();
  expect(await made(page, "weather_refresh")).not.toContainEqual({ again: true });
  await setReply(page, "weather_refresh", weather());
  await button(page, "Try again").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText(NO_ANSWER.words)).toHaveCount(0);
  await expect(title(page)).toBeFocused();
  expect(await made(page, "weather_refresh")).toContainEqual({ again: true });
});

test("This device only: why there is no forecast, and the way to Settings", async ({ page }) => {
  await open(page, weather({ ...UNKNOWN, updated: "Updated Sunday 13 December at 9:12", stale: "That forecast is too old to show.", trouble: DEVICE_ONLY }));
  await expect(page.getByRole("status").first()).toHaveText(DEVICE_ONLY.words);
  await expect(page.getByText("That forecast is too old to show.")).toBeVisible();
  await expect(button(page, "Try again")).toHaveCount(0);
  await button(page, "Open Settings").click();
  expect(await made(page, "weather_open")).toEqual([{ what: "settings" }]);
  // It was turned off there, and the person comes back.
  await setReply(page, "weather_refresh", weather());
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(now(page)).toBeVisible();
  await expect(page.getByText(DEVICE_ONLY.words)).toHaveCount(0);
});

test("it looks again when there is something new to show, and never while hidden", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-23T14:00:00") });
  await open(page, weather());
  await expect(now(page)).toBeVisible();
  await page.clock.pauseAt(new Date("2026-12-23T14:05:00"));
  const looks = async () => (await made(page, "weather_refresh")).length;
  const start = await looks();
  await page.clock.runFor(4 * 60_000);
  expect(await looks()).toBe(start);
  await page.clock.runFor(2 * 60_000);
  expect(await looks()).toBe(start + 1);

  const hide = (hidden: boolean) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
      document.dispatchEvent(new Event("visibilitychange"));
    }, hidden);
  await hide(true);
  await page.clock.runFor(1000);
  await emitApp(page, { event: "online" });
  await page.clock.fastForward(2 * 3_600_000);
  expect(await looks()).toBe(start + 1);
  await hide(false);
  await expect.poll(looks).toBe(start + 2);
  await emitApp(page, { event: "online" });
  await expect.poll(looks).toBe(start + 3);
});

test("a press counts at once, also one that takes back the last", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-23T14:00:00") });
  await open(page, weather());
  await expect(now(page)).toBeVisible();
  await page.clock.pauseAt(new Date("2026-12-23T14:05:00"));
  await page.evaluate(() => Object.assign(window.__mockApp!.delays, { weather_show: 1000, weather_set_units: 1000 }));
  const chosen = (group: string) => page.getByRole("radiogroup", { name: group }).getByRole("radio", { checked: true });
  const press = async (call: string, name: string, view: WeatherView) => {
    await then(page, call, view);
    await page.getByRole("radio", { name, exact: true }).click();
  };

  await press("weather_show", "Mumbai", weather({ shown: MUMBAI.id }));
  await expect(chosen("Cities")).toHaveText("Mumbai");
  await expect(title(page)).toHaveText("Oslo");
  await page.clock.runFor(500);
  await setReply(page, "weather_show", weather());
  await page.getByRole("radio", { name: "Oslo", exact: true }).click();
  await expect(chosen("Cities")).toHaveText("Oslo");
  expect(await made(page, "weather_show")).toEqual([{ id: MUMBAI.id }, { id: OSLO.id }]);
  // The first answer is there: the second press still counts.
  await page.clock.runFor(600);
  await expect(title(page)).toHaveText("Mumbai");
  await expect(chosen("Cities")).toHaveText("Oslo");
  await setReply(page, "weather_refresh", weather());
  await page.clock.runFor(600);
  await expect(title(page)).toHaveText("Oslo");

  await press("weather_set_units", "°F, mph", weather({ units: "fahrenheit" }));
  await expect(chosen("Units")).toHaveText("°F, mph");
  await press("weather_set_units", "°C, m/s", weather());
  await expect(chosen("Units")).toHaveText("°C, m/s");
  expect(await made(page, "weather_set_units")).toEqual([{ units: "fahrenheit" }, { units: "ms" }]);
  // One that is refused goes back to what is so.
  await page.clock.runFor(1100);
  await setReply(page, "weather_show", { err: "Not now." });
  await page.getByRole("radio", { name: "Mumbai" }).click();
  await expect(chosen("Cities")).toHaveText("Mumbai");
  await page.clock.runFor(1100);
  await expect(page.getByRole("alert").filter({ hasText: "Not now." })).toBeVisible();
  await expect(chosen("Cities")).toHaveText("Oslo");
});

test("what can't be done is said, and what was typed stays", async ({ page }) => {
  await open(page, weather());
  const full = "That's 12 places, the most Weather can keep. Remove one first.";
  await setReply(page, "weather_add", { err: full });
  await field(page).fill("lo");
  await page.getByRole("option", { name: "London, Canada" }).click();
  await expect(page.getByRole("alert").filter({ hasText: full })).toBeVisible();
  await expect(field(page)).toHaveValue("lo");
  await setReply(page, "weather_find", { places: [] });
  await field(page).fill("zz");
  await expect(page.getByRole("alert").filter({ hasText: "No city by that name. Try a bigger one nearby." })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(field(page)).toHaveValue("");
  await expect(page.getByText("No city by that name. Try a bigger one nearby.")).toHaveCount(0);
});

test("other units", async ({ page }) => {
  await open(page, weather());
  const units = page.getByRole("radiogroup", { name: "Units" });
  await expect(units.getByRole("radio", { checked: true })).toHaveText("°C, m/s");
  await then(page, "weather_set_units", weather({ units: "fahrenheit" }));
  await units.getByRole("radio", { name: "°F, mph" }).click();
  await expect(units.getByRole("radio", { checked: true })).toHaveText("°F, mph");
  expect(await made(page, "weather_set_units")).toEqual([{ units: "fahrenheit" }]);
});

test("it fits a narrow window, which text of twice the size makes of a wide one", async ({ page }) => {
  await open(page, weather());
  await page.setViewportSize({ width: 380, height: 352 });
  await expect(now(page)).toBeVisible();
  expect(await page.getByRole("main").evaluate((main) => main.scrollWidth - main.clientWidth)).toBe(0);
  // No number or heading is broken in the middle of a word.
  const broken = await page.locator("td:nth-child(n + 3), thead th").evaluateAll((cells) =>
    cells.filter((cell) => {
      const range = document.createRange();
      range.selectNodeContents(cell);
      const lines = new Set([...range.getClientRects()].map((r) => r.top)).size;
      return lines > (cell.matches("th") ? cell.textContent!.split(" ").length : 1);
    }).length,
  );
  expect(broken).toBe(0);
});

const serious = async (page: Page, axe: AxeBuilder) =>
  (await axe.analyze()).violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => `${v.id}: ${v.nodes.map((n) => n.target).join()}`);

for (const [name, view] of Object.entries({ "a forecast": weather(), "no city yet": NOWHERE, "no answer": weather({ trouble: NO_ANSWER }) })) {
  test(`${name}: axe, high contrast and no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await open(page, view);
    await field(page).fill("lo");
    await expect(page.getByRole("option")).toHaveCount(2);
    expect(await serious(page, new AxeBuilder({ page }))).toEqual([]);
    const moving = () =>
      [...document.querySelectorAll("*")].filter((el) => getComputedStyle(el).transitionDuration.split(",").some((d) => parseFloat(d) > 0)).length;
    expect(await page.evaluate(moving)).toBe(0);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page, new AxeBuilder({ page }))).toEqual([]);
    expect(await serious(page, new AxeBuilder({ page }).withRules(["color-contrast-enhanced"]))).toEqual([]);
  });
}
