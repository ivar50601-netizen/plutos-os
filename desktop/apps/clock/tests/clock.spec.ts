// Clock's window below its bar: its three pages,
// the box an alarm or a timer is made in, and the line at the bottom. The host is the pretend one in
// desktop/ui/src/lib/mock-appbridge.ts (the real one is desktop/apps/clock/backend). axe, contrast
// and motion are in desktop/ui/tests/a11y.spec.ts, the assistant's verbs in pap-apps.spec.ts.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { AppCall } from "../../../ui/src/gen/apps/AppCall";
import { clockWith, twelve } from "../../../ui/tests/clock-view";
import { appCalls, emitApp, mountApp, setReply, tokenRgb, type MountAppOptions } from "../../../ui/tests/harness";
import { inHour, leftText, readDays, readTime, step, timeText, watchText } from "../ui/entry";
import type { ClockCall } from "../ui/gen/ClockCall";
import type { ClockView } from "../ui/gen/ClockView";

const GONE = "Alarms aren't working right now.";

const open = (page: Page, clock = clockWith(), more: MountAppOptions = {}) => mountApp(page, "clock", { clock, ...more });
const items = (page: Page, list: string) => page.getByRole("list", { name: list, exact: true }).getByRole("listitem");
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const box = (page: Page) => page.getByRole("form");
const field = (page: Page, name: string) => box(page).getByRole("textbox", { name, exact: true });
const line = (page: Page) => page.getByRole("textbox", { name: "An alarm or a timer, in your own words" });
const search = (page: Page) => page.getByRole("combobox", { name: "Add a city" });
const words = (page: Page) => page.getByRole("alert");
const menu = (page: Page, item: string) => emitApp(page, { event: "menu", data: { item } });
const tell = (page: Page, view: ClockView) => emitApp(page, { event: "clock", data: view });

/** What was asked of the host with `call`, in order. */
async function asked(page: Page, call: (ClockCall | AppCall)["call"]) {
  return (await appCalls(page)).filter((c) => c.call === call).map((c) => ("args" in c ? c.args : null));
}

/** Whether all of it is in sight: inside the window, and inside what scrolls. */
const inSight = (target: Locator) =>
  target.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const view = el.closest(".shown")?.getBoundingClientRect() ?? new DOMRect(0, 0, innerWidth, innerHeight);
    return r.top >= Math.max(0, view.top) - 0.5 && r.bottom <= Math.min(innerHeight, view.bottom) + 0.5;
  });

/** From now on the answer to a call comes after the event with what it changed, not before it. */
const answerLate = (page: Page) =>
  page.evaluate(() => {
    for (const call of ["say", "set_alarm", "delete_alarm", "start_timer", "stop_timer", "put_back", "add_city", "remove_city"]) {
      window.__mockApp!.delays[`clock_${call}`] = 60;
    }
  });

/** What Tab reaches from here on, in its order: its name, and how far the window, or what scrolls,
 * cuts into the ring around it. */
async function tabThrough(page: Page) {
  const stops: { name: string; cut: number }[] = [];
  for (;;) {
    await page.keyboard.press("Tab");
    const stop = await page.evaluate(async () => {
      // What scrolls has a frame to bring the ring into sight.
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const el = document.activeElement;
      if (!el || el === document.body) return null;
      const name = (el.getAttribute("aria-label") ?? el.textContent ?? "").trim();
      // The line at the bottom has the ring around all of it.
      const ringed = (el.matches("input") && el.closest(".ask")) || el;
      const { outlineStyle, outlineWidth, outlineOffset, boxShadow } = getComputedStyle(ringed);
      // A field's ring is its border, which is inside it.
      const border = /\binset$/.test(boxShadow);
      if (outlineStyle === "none" && !border) return { name, cut: Infinity };
      const by = border ? 0 : Number.parseFloat(outlineWidth) + Number.parseFloat(outlineOffset);
      const r = ringed.getBoundingClientRect();
      const within = ringed.parentElement!.closest(".shown")?.getBoundingClientRect() ?? new DOMRect(0, 0, innerWidth, innerHeight);
      const cut = Math.max(within.left - r.left, within.top - r.top, r.right - within.right, r.bottom - within.bottom) + by;
      return { name, cut: Math.max(0, Math.round(cut * 10) / 10) };
    });
    if (!stop || stops.some((s) => s.name === stop.name)) return stops;
    stops.push(stop);
  }
}
const tabOrder = async (page: Page) => (await tabThrough(page)).map((stop) => stop.name);

// ---- how it looks ---------------------------------------------------------------------------

test("golden: alarms", async ({ page }) => {
  await page.clock.setFixedTime(0);
  await open(page);
  await expect(page).toHaveScreenshot("clock-alarms.png");
});

test("golden: an alarm that is changed", async ({ page }) => {
  await open(page, clockWith({ timers: [] }));
  await button(page, "7:00 Wake up Weekdays").click();
  await expect(box(page)).toBeVisible();
  // The drawing has neither the keyboard nor the pointer in it.
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.mouse.move(1, 1);
  await expect(page).toHaveScreenshot("clock-change.png");
});

test("golden: stopwatch and world clock", async ({ page }) => {
  await page.clock.setFixedTime(0);
  // Their drawings are of a lower window.
  await open(page, clockWith(), { size: { width: 560, height: 580 } });
  await menu(page, "view.stopwatch");
  await expect(items(page, "Laps")).toHaveCount(3);
  await expect(page).toHaveScreenshot("clock-stopwatch.png");
  await menu(page, "view.world");
  await expect(items(page, "Cities")).toHaveCount(3);
  await expect(page).toHaveScreenshot("clock-world.png");
});

// ---- the keyboard ---------------------------------------------------------------------------

test("Clock opens with the keyboard in its line, where a ring shows once Tab is used", async ({ page }) => {
  await open(page);
  const ask = page.locator(".ask");
  await expect(line(page)).toBeFocused();
  await expect(ask).toHaveCSS("outline-style", "none");
  await page.keyboard.press("Shift+Tab");
  await expect(button(page, "New timer")).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(line(page)).toBeFocused();
  await expect(ask).toHaveCSS("outline-style", "solid");
  await line(page).click();
  await expect(ask).toHaveCSS("outline-style", "none");
  await page.keyboard.type("10 minutes for tea");
  await page.keyboard.press("Enter");
  await expect(button(page, "Pause tea")).toBeVisible();
});

test("a field with a border has 2 px of blue while it has the keyboard, also after a click", async ({ page }) => {
  await open(page);
  await button(page, "New alarm").click();
  const name = field(page, "Name");
  const blue = tokenRgb("brand");
  await expect(name).toHaveCSS("box-shadow", "none");
  const at = await name.boundingBox();
  await name.click();
  for (const how of ["a click", "Tab"]) {
    await expect(name, how).toBeFocused();
    await expect(name, how).toHaveCSS("border-top", `1px solid ${blue}`);
    await expect(name, how).toHaveCSS("box-shadow", `${blue} 0px 0px 0px 1px inset`);
    await expect(name, how).toHaveCSS("outline-style", "none");
    await page.keyboard.press("Tab");
    await page.keyboard.press("Shift+Tab");
  }
  expect(await name.boundingBox()).toEqual(at);
});

test("the keyboard reaches everything, in reading order", async ({ page }) => {
  await open(page);
  await page.getByRole("heading", { name: "Alarms" }).focus();
  expect(await tabOrder(page)).toEqual([
    "Pause Rice",
    "Stop Rice",
    "7:00 Wake up Weekdays",
    "7:00 Wake up",
    "8:30 Yoga Saturday and Sunday",
    "8:30 Yoga",
    "13:45 Call the bank Tomorrow",
    "13:45 Call the bank",
    "17:00 Water the plants Monday and Thursday",
    "17:00 Water the plants",
    "New alarm",
    "New timer",
    "An alarm or a timer, in your own words",
    "Set it",
  ]);
  await menu(page, "view.stopwatch");
  await expect(items(page, "Laps")).toHaveCount(3);
  expect(await tabOrder(page)).toEqual(["Stop", "Lap"]);
  await menu(page, "view.world");
  await expect(items(page, "Cities")).toHaveCount(3);
  expect(await tabOrder(page)).toEqual(["Remove London", "Remove New York", "Remove Sydney", "Add a city"]);
});

test("an alarm is changed in its place by keyboard alone, which comes back to its row", async ({ page }) => {
  await open(page);
  await button(page, "8:30 Yoga Saturday and Sunday").focus();
  await page.keyboard.press("Enter");
  await expect(items(page, "Alarms")).toHaveCount(4);
  await expect(items(page, "Alarms").nth(1).getByRole("form", { name: "Change this alarm" })).toBeVisible();
  await expect(field(page, "Time")).toBeFocused();
  // While it is open there is nothing else to fill in.
  await expect(line(page)).toHaveCount(0);
  await expect(button(page, "New alarm")).toHaveCount(0);
  await expect(button(page, "New timer")).toHaveCount(0);
  await expect(button(page, "Cancel")).toHaveCount(0);

  const days = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
  expect((await tabOrder(page)).slice(0, 12)).toEqual(["Alarm", "Name", ...days, "Save", "Hear it", "Delete"]);

  await field(page, "Time").focus();
  await field(page, "Time").selectText();
  await page.keyboard.type("915");
  await page.keyboard.press("Tab");
  await expect(field(page, "Time")).toHaveValue("9:15");
  await page.keyboard.press("Space");
  await expect(box(page).getByRole("switch", { name: "Alarm" })).not.toBeChecked();
  await button(page, "Sunday").focus();
  await page.keyboard.press("Space");
  await expect(button(page, "Sunday")).toHaveAttribute("aria-pressed", "false");
  await field(page, "Name").focus();
  await page.keyboard.press("End");
  await page.keyboard.type(" at home");
  await page.keyboard.press("Enter");
  await expect(button(page, "9:15 Yoga at home Saturday")).toBeFocused();
  await expect(box(page)).toHaveCount(0);
  expect(await asked(page, "clock_set_alarm")).toEqual([{ id: 2, hour: 9, minute: 15, days: 0b010_0000, name: "Yoga at home", on: false }]);
  // It isn't a new one.
  await expect(button(page, "Undo")).toHaveCount(0);
});

test("Esc closes the box and changes nothing, wherever the keyboard is", async ({ page }) => {
  await open(page);
  const row = button(page, "7:00 Wake up Weekdays");
  await row.click();
  await field(page, "Name").fill("Early");
  await page.keyboard.press("Escape");
  await expect(row).toBeFocused();
  await row.click();
  await expect(field(page, "Name")).toHaveValue("Wake up");
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.keyboard.press("Escape");
  await expect(row).toBeFocused();
  // Nothing was changed, so Save has nothing to ask for either.
  await row.click();
  await button(page, "Save").click();
  await expect(row).toBeFocused();
  await page.keyboard.press("Control+n");
  await expect(page.getByRole("form", { name: "New alarm" })).toBeVisible();
  await button(page, "Cancel").click();
  await expect(button(page, "New alarm")).toBeFocused();
  expect(await asked(page, "clock_set_alarm")).toEqual([]);
});

test("the ring around what has the keyboard is never cut off", async ({ page }) => {
  // More laps than fit, so that the list of them has the keyboard too.
  const stopwatch = { runs: false, elapsed_ms: 990_000, laps: Array.from({ length: 99 }, () => 10_000) };
  for (const size of [
    { width: 560, height: 664 },
    { width: 280, height: 332 },
  ]) {
    await open(page, clockWith({ stopwatch }), { size });
    for (const item of ["view.stopwatch", "view.world", "view.alarms", "file.new_timer"]) {
      await menu(page, item);
      const stops = await tabThrough(page);
      expect(stops.length, item).toBeGreaterThan(2);
      expect(stops.filter((s) => s.cut > 0), `${item} in ${size.width} px`).toEqual([]);
    }
  }
});

test("a box opens in sight with its buttons, also low in the list", async ({ page }) => {
  await open(page);
  for (const [name, go] of [
    ["New alarm", "Save"],
    ["New timer", "Start"],
  ] as const) {
    await button(page, name).click();
    await expect(field(page, name === "New alarm" ? "Time" : "Minutes")).toBeFocused();
    await expect.poll(() => inSight(button(page, go)), name).toBe(true);
    await page.keyboard.press("Escape");
  }
  await open(page, clockWith(), { size: { width: 560, height: 480 } });
  await button(page, "17:00 Water the plants Monday and Thursday").click();
  await expect(field(page, "Time")).toBeFocused();
  await expect.poll(() => inSight(button(page, "Save"))).toBe(true);
  await expect.poll(() => inSight(field(page, "Time"))).toBe(true);
});

// ---- alarms ---------------------------------------------------------------------------------

test("a time is typed, or changed with the arrow keys", async ({ page }) => {
  await open(page);
  await button(page, "7:00 Wake up Weekdays").click();
  const time = field(page, "Time");
  await expect(time).toBeFocused();
  // All of it is selected, which begins with the hour. What was changed stays selected.
  await page.keyboard.press("ArrowUp");
  await expect(time).toHaveValue("8:00");
  await page.keyboard.press("ArrowUp");
  await expect(time).toHaveValue("9:00");
  await page.keyboard.press("End");
  await page.keyboard.press("ArrowDown");
  await expect(time).toHaveValue("8:59");
  await expect(page.getByRole("status")).toHaveText("8:59");
  await page.keyboard.type("05");
  await expect(time).toHaveValue("8:05");

  await time.fill("7:5");
  await page.keyboard.press("Tab");
  await expect(words(page)).toHaveText("That isn't a time. Try 7:30.");
  await expect(time).toHaveAttribute("aria-invalid", "true");
  await expect(time).toHaveValue("7:5");
  await button(page, "Save").click();
  await expect(time).toBeFocused();
  expect(await asked(page, "clock_set_alarm")).toEqual([]);
  await page.keyboard.type("1930");
  await expect(words(page)).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(button(page, "19:30 Wake up Weekdays")).toBeFocused();
});

test("on a 12-hour clock the half of the day is chosen beside the time", async ({ page }) => {
  await open(page, twelve());
  await button(page, "1:45 PM Call the bank Tomorrow").click();
  const time = field(page, "Time");
  const half = (name: string) => page.getByRole("radio", { name, exact: true });
  await expect(time).toHaveValue("1:45");
  await expect(half("PM")).toBeChecked();
  // "1", "13" and "130" are times as well on the way to this one, and none of them decides the half.
  await half("AM").click();
  await time.selectText();
  await page.keyboard.type("130");
  await expect(half("AM")).toBeChecked();
  await half("PM").click();
  await expect(time).toHaveValue("1:30");
  await time.selectText();
  await page.keyboard.type("7 am");
  await page.keyboard.press("Tab");
  await expect(time).toHaveValue("7:00");
  await expect(half("AM")).toBeChecked();
  await button(page, "Save").click();
  await expect(box(page)).toHaveCount(0);
  expect(await asked(page, "clock_set_alarm")).toEqual([{ id: 3, hour: 7, minute: 0, days: 0, name: "Call the bank", on: true }]);
});

test("the box says that an alarm without days rings once, and when the ringer knows it", async ({ page }) => {
  await open(page);
  await button(page, "13:45 Call the bank Tomorrow").click();
  await expect(box(page)).toContainText("Rings once, tomorrow.");
  await expect(box(page)).toContainText("Rings while you're signed in, even when the screen is locked.");
  await button(page, "Monday").click();
  await expect(box(page)).not.toContainText("Rings once");
  await button(page, "Monday").click();
  await expect(box(page)).toContainText("Rings once, tomorrow.");
  const view = clockWith().view;
  await tell(page, { ...view, alarms: view.alarms.map((a) => (a.id === 3 ? { ...a, date: "Friday 25 December" } : a)) });
  await expect(box(page)).toContainText("Rings once, on Friday 25 December.");
  await button(page, "Hear it").click();
  expect(await asked(page, "clock_hear")).toHaveLength(1);
});

test("a one-time alarm's day is named only while its time stays, as another time may ring on another day", async ({ page }) => {
  const { view } = clockWith();
  const today = { ...view.alarms[2]!, hour: 22, minute: 30, time: "22:30", when: "Today", date: "Today" };
  await open(page, clockWith({ alarms: [view.alarms[0]!, view.alarms[1]!, view.alarms[3]!, today] }));
  await button(page, "22:30 Call the bank Today").click();
  await expect(box(page)).toContainText("Rings once, today.");
  await field(page, "Time").fill("7:00");
  await expect(box(page)).toContainText("Rings once.");
  await expect(box(page)).not.toContainText("today");
  await field(page, "Time").fill("22:30");
  await expect(box(page)).toContainText("Rings once, today.");
  await field(page, "Time").fill("7:00");
  await page.keyboard.press("Enter");
  // It is 21:48, so the ringer gives it the next 7:00.
  await expect(button(page, "7:00 Call the bank Tomorrow")).toBeFocused();
});

test("an alarm that is off rings again when it gets another time", async ({ page }) => {
  await open(page);
  await button(page, "17:00 Water the plants Monday and Thursday").click();
  const on = box(page).getByRole("switch", { name: "Alarm" });
  await expect(on).not.toBeChecked();
  await field(page, "Name").fill("Water them");
  await expect(on).not.toBeChecked();
  await button(page, "Friday").click();
  await expect(on).toBeChecked();
  // Unless the person says otherwise.
  await on.click();
  await button(page, "Friday").click();
  await expect(on).not.toBeChecked();
});

test("a switch in the list asks the ringer, and what it refuses is said in that row", async ({ page }) => {
  await open(page);
  const yoga = page.getByRole("switch", { name: "8:30 Yoga" });
  await yoga.click();
  await expect(yoga).not.toBeChecked();
  expect(await asked(page, "clock_switch_alarm")).toEqual([{ id: 2, on: false }]);
  await setReply(page, "clock_switch_alarm", { err: "That can't be done while it rings." });
  await yoga.click();
  await expect(items(page, "Alarms").nth(1)).toContainText("That can't be done while it rings.");
  await expect(yoga).not.toBeChecked();
  await button(page, "Pause Rice").click();
  await expect(words(page)).toHaveCount(0);
});

for (const late of [false, true]) {
  const order = late ? "the event comes first" : "the answer comes first";

  test(`a new alarm is marked in the list and can be taken back (${order})`, async ({ page }) => {
    await open(page);
    if (late) await answerLate(page);
    await button(page, "New alarm").click();
    await expect(page.getByRole("form", { name: "New alarm" })).toBeVisible();
    await expect(field(page, "Time")).toHaveValue("7:00");
    await expect(box(page)).toContainText("Rings once.");
    await page.keyboard.type("6:15");
    await field(page, "Name").fill("Gym");
    await button(page, "Monday").click();
    await button(page, "Save").click();
    const row = items(page, "Alarms").first();
    await expect(button(page, "6:15 Gym Monday")).toBeFocused();
    await expect(row).toHaveClass(/added/);
    expect(await asked(page, "clock_set_alarm")).toEqual([{ id: null, hour: 6, minute: 15, days: 1, name: "Gym", on: true }]);
    await row.getByRole("button", { name: "Undo", exact: true }).click();
    await expect(button(page, "New alarm")).toBeFocused();
    await expect(items(page, "Alarms")).toHaveCount(4);
    await expect(line(page)).toHaveValue("");
  });

  test(`a sentence makes an alarm or a timer, and Undo gives it back (${order})`, async ({ page }) => {
    await open(page);
    if (late) await answerLate(page);
    await line(page).fill("Make me a sandwich");
    await page.keyboard.press("Enter");
    await expect(words(page)).toHaveText("I didn't get that. Try “Wake me at 8 tomorrow” or “10 minutes for rice”.");
    await expect(line(page)).toHaveValue("Make me a sandwich");
    await expect(line(page)).toBeFocused();

    await line(page).selectText();
    await page.keyboard.type("Wake me at 8 tomorrow");
    await expect(words(page)).toHaveCount(0);
    await page.keyboard.press("Enter");
    await expect(items(page, "Alarms")).toHaveCount(5);
    await expect(items(page, "Alarms").nth(1)).toHaveClass(/added/);
    await expect(line(page)).toHaveValue("");
    await expect(line(page)).toBeFocused();
    await expect(page.getByRole("status")).toHaveText("Added: 8:00, Tomorrow");
    await button(page, "Undo").click();
    await expect(items(page, "Alarms")).toHaveCount(4);
    await expect(line(page)).toHaveValue("Wake me at 8 tomorrow");
    await expect(line(page)).toBeFocused();

    await line(page).fill("10 minutes for tea");
    await button(page, "Set it").click();
    await expect(items(page, "Timers").nth(1)).toHaveClass(/added/);
    await expect(items(page, "Timers").nth(1)).toContainText("tea");
    expect(await asked(page, "clock_say")).toEqual([
      { text: "Make me a sandwich" },
      { text: "Wake me at 8 tomorrow" },
      { text: "10 minutes for tea" },
    ]);
  });

  test(`what is deleted, stopped or removed can come back to its place (${order})`, async ({ page }) => {
    await open(page);
    if (late) await answerLate(page);
    await button(page, "8:30 Yoga Saturday and Sunday").click();
    await button(page, "Delete").click();
    await expect(button(page, "Undo: Yoga, Deleted")).toBeFocused();
    await expect(items(page, "Alarms").nth(1)).toContainText("8:30 Yoga Deleted");
    await expect(items(page, "Alarms")).toHaveCount(4);
    await page.keyboard.press("Enter");
    await expect(button(page, "8:30 Yoga Saturday and Sunday")).toBeFocused();
    expect(await asked(page, "clock_put_back")).toEqual([{ id: 2 }]);

    await button(page, "Stop Rice").click();
    await expect(button(page, "Undo: Rice, Stopped")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(button(page, "Pause Rice")).toBeFocused();

    await menu(page, "view.world");
    await button(page, "Remove New York").click();
    await expect(button(page, "Undo: New York, Removed")).toBeFocused();
    await expect(items(page, "Cities").nth(1)).toContainText("New York Removed");
    await page.keyboard.press("Enter");
    await expect(button(page, "Remove New York")).toBeFocused();
    await expect(items(page, "Cities").nth(1)).toContainText("New York");
    expect(await asked(page, "clock_add_city")).toEqual([{ id: 12, at: 1 }]);
  });
}

test("what can't come back any more says so where it was", async ({ page }) => {
  await open(page);
  await button(page, "7:00 Wake up Weekdays").click();
  await button(page, "Delete").click();
  await setReply(page, "clock_put_back", { err: "That one isn't there any more." });
  await button(page, "Undo: Wake up, Deleted").click();
  await expect(items(page, "Alarms").first()).toContainText("That one isn't there any more.");
  // It stands there until the next change.
  await button(page, "New timer").click();
  await expect(items(page, "Alarms")).toHaveCount(4);
  await page.keyboard.press("Escape");
  await page.getByRole("switch", { name: "8:30 Yoga" }).click();
  await expect(items(page, "Alarms")).toHaveCount(3);
});

test("Undo stays when something is opened, as the second click of a double click on Delete does", async ({ page }) => {
  await open(page);
  await button(page, "8:30 Yoga Saturday and Sunday").click();
  await button(page, "Delete").click();
  const undo = button(page, "Undo: Yoga, Deleted");
  await expect(undo).toBeFocused();
  await button(page, "New timer").click();
  await expect(undo).toBeVisible();
  await page.keyboard.press("Escape");
  await button(page, "13:45 Call the bank Tomorrow").click();
  await expect(undo).toBeVisible();
  await menu(page, "view.world");
  await menu(page, "view.alarms");
  await expect(undo).toBeVisible();
});

test("a late answer closes only the box that asked, and leaves the keyboard where the person is", async ({ page }) => {
  await open(page);
  const late = (call: string) => page.evaluate((call) => void (window.__mockApp!.delays[call] = 500), call);
  await late("clock_set_alarm");
  await button(page, "7:00 Wake up Weekdays").click();
  await field(page, "Name").fill("Early");
  await button(page, "Save").click();
  await page.keyboard.press("Escape");
  await button(page, "8:30 Yoga Saturday and Sunday").click();
  await expect(field(page, "Time")).toBeFocused();
  await expect.poll(async () => (await asked(page, "clock_set_alarm")).length).toBe(1);
  await page.waitForTimeout(700);
  await expect(field(page, "Name")).toHaveValue("Yoga");
  await expect(field(page, "Time")).toBeFocused();

  await late("clock_delete_alarm");
  await button(page, "Delete").click();
  await button(page, "Pause Rice").click();
  await expect(button(page, "Undo: Yoga, Deleted")).toBeVisible();
  await expect(box(page)).toHaveCount(0);
  await expect(button(page, "Resume Rice")).toBeFocused();
});

test("an open alarm follows what another window does, but for what was typed here", async ({ page }) => {
  await open(page);
  const { view } = clockWith();
  await button(page, "7:00 Wake up Weekdays").click();
  await field(page, "Name").fill("Early");
  await tell(page, { ...view, alarms: view.alarms.map((a) => (a.id === 1 ? { ...a, hour: 6, minute: 45, time: "6:45" } : a)) });
  await expect(field(page, "Time")).toHaveValue("6:45");
  await expect(field(page, "Name")).toHaveValue("Early");

  await tell(page, { ...view, alarms: view.alarms.slice(1) });
  await expect(words(page)).toHaveText("This alarm was deleted. Save makes it again.");
  await expect(items(page, "Alarms").first().getByRole("form")).toBeVisible();
  await expect(button(page, "Delete")).toHaveCount(0);
  await expect(field(page, "Name")).toHaveValue("Early");
  await button(page, "Save").click();
  await expect(box(page)).toHaveCount(0);
  expect(await asked(page, "clock_set_alarm")).toEqual([{ id: null, hour: 6, minute: 45, days: 0b001_1111, name: "Early", on: true }]);
});

test("what is typed in a box isn't lost because something else is opened", async ({ page }) => {
  await open(page);
  await button(page, "7:00 Wake up Weekdays").click();
  // Nothing was changed here, so another one can be opened at once.
  await button(page, "8:30 Yoga Saturday and Sunday").click();
  await expect(field(page, "Name")).toHaveValue("Yoga");
  await field(page, "Name").fill("Stretching");
  await button(page, "7:00 Wake up Weekdays").click();
  await expect(words(page)).toHaveText("Save or cancel this one first.");
  await expect(button(page, "Save")).toBeFocused();
  await expect(field(page, "Name")).toHaveValue("Stretching");
  await menu(page, "file.new_alarm");
  await expect(field(page, "Name")).toHaveValue("Stretching");
  await button(page, "Cancel").click();
  await expect(button(page, "8:30 Yoga Saturday and Sunday")).toBeFocused();
  expect(await asked(page, "clock_set_alarm")).toEqual([]);
});

// ---- timers ---------------------------------------------------------------------------------

test("a timer counts on between two views without drifting, and a paused one stands", async ({ page }) => {
  await page.clock.setFixedTime(0);
  const rice = clockWith().view.timers[0]!;
  await open(page, clockWith({ timers: [rice, { ...rice, id: 6, name: "", when: "Paused", paused: true, left_ms: 5_400_000, length_s: 7200 }] }));
  const left = (n: number) => items(page, "Timers").nth(n).getByRole("timer");
  await expect(left(0)).toHaveText("7:42");
  await expect(left(1)).toHaveText("1:30:00");
  // Without a name it is called by its length.
  await expect(button(page, "Resume 10 minute timer")).toBeVisible();
  await page.clock.setFixedTime(61_400);
  await expect(left(0)).toHaveText("6:41");
  await expect(left(1)).toHaveText("1:30:00");
  await page.clock.setFixedTime(461_500);
  await expect(left(0)).toHaveText("0:01");
  // It rings: it can only be stopped, and there is nothing to come back to.
  await page.clock.setFixedTime(470_000);
  await expect(left(0)).toHaveText("0:00");
  await expect(button(page, "Pause Rice")).toHaveCount(0);
  await button(page, "Stop Rice").click();
  await expect(items(page, "Timers")).toHaveCount(1);
  await expect(button(page, "New timer")).toBeFocused();
});

test("a timer is paused and goes on", async ({ page }) => {
  await open(page);
  await button(page, "Pause Rice").click();
  await expect(button(page, "Resume Rice")).toBeFocused();
  await expect(items(page, "Timers").first()).toContainText("Paused");
  await button(page, "Resume Rice").click();
  await expect(button(page, "Pause Rice")).toBeVisible();
  expect(await asked(page, "clock_pause_timer")).toEqual([{ id: 5 }]);
  expect(await asked(page, "clock_resume_timer")).toEqual([{ id: 5 }]);
});

test("a new timer has a length that is chosen, or any up to a day, and a name", async ({ page }) => {
  await open(page);
  await button(page, "New timer").click();
  const minutes = field(page, "Minutes");
  await expect(minutes).toBeFocused();
  await expect(minutes).toHaveValue("10");
  await expect(button(page, "10 min")).toHaveAttribute("aria-pressed", "true");
  await button(page, "60 min").click();
  await expect(field(page, "Hours")).toHaveValue("1");
  await expect(minutes).toHaveValue("0");
  await expect(button(page, "60 min")).toHaveAttribute("aria-pressed", "true");

  await field(page, "Hours").click();
  await page.keyboard.type("25x");
  await expect(field(page, "Hours")).toHaveValue("25");
  await page.keyboard.press("Enter");
  await expect(words(page)).toHaveText("A timer can be 24 hours at most.");
  await field(page, "Hours").fill("0");
  await expect(words(page)).toHaveCount(0);
  await button(page, "Start").click();
  await expect(words(page)).toHaveText("How long? Type it or choose one.");
  expect(await asked(page, "clock_start_timer")).toEqual([]);

  // Down from more than is offered goes one down, and the new length is said.
  await minutes.fill("90");
  await page.keyboard.press("ArrowDown");
  await expect(minutes).toHaveValue("89");
  await expect(page.getByRole("status")).toHaveText("89 minutes");
  await minutes.fill("3");
  await field(page, "Seconds").focus();
  await page.keyboard.press("ArrowUp");
  await field(page, "Name").fill("Eggs");
  await page.keyboard.press("Enter");
  await expect(button(page, "Pause Eggs")).toBeFocused();
  await expect(items(page, "Timers").nth(1)).toHaveClass(/added/);
  expect(await asked(page, "clock_start_timer")).toEqual([{ seconds: 181, name: "Eggs" }]);
});

// ---- the ringer, and the sentence -------------------------------------------------------------

test("without the ringer the alarms can be read but not changed, and what is typed stays", async ({ page }) => {
  await open(page, clockWith({ ringer: "gone", sentence: GONE, timers: [] }));
  await expect(page.locator(".sentence")).toContainText(GONE);
  await expect(page.locator(".dot")).toHaveCSS("background-color", tokenRgb("needs-you"));
  await expect(page.getByRole("status")).toHaveText(GONE);
  await expect(items(page, "Alarms")).toHaveCount(4);
  await page.getByRole("switch", { name: "7:00 Wake up" }).click({ force: true });
  await button(page, "7:00 Wake up Weekdays").click({ force: true });
  await button(page, "New alarm").click({ force: true });
  await menu(page, "file.new_timer");
  await expect(box(page)).toHaveCount(0);
  expect(await asked(page, "clock_switch_alarm")).toEqual([]);

  await line(page).fill("Wake me at 8 tomorrow");
  await page.keyboard.press("Enter");
  await expect(words(page)).toHaveText(GONE);
  await expect(line(page)).toHaveValue("Wake me at 8 tomorrow");

  await button(page, "Try again").click();
  await expect(button(page, "Try again")).toHaveCount(0);
  await expect(page.locator(".sentence")).toContainText("Next alarm in");
  expect(await asked(page, "clock_try_again")).toHaveLength(1);
  await page.getByRole("switch", { name: "7:00 Wake up" }).click();
  expect(await asked(page, "clock_switch_alarm")).toEqual([{ id: 1, on: false }]);
});

test("Try again is heard when the ringer still isn't there, and gives the keyboard to the line when it is", async ({ page }) => {
  await open(page, { ...clockWith({ ringer: "gone", sentence: GONE, timers: [] }), back: false });
  const again = button(page, "Try again");
  const status = page.getByRole("status");
  await expect(status).toHaveText(GONE);
  await status.locator("span").evaluate((el) => el.setAttribute("data-heard", ""));
  await again.focus();
  await page.keyboard.press("Enter");
  await expect(status.locator("span:not([data-heard])")).toHaveText(GONE);
  await expect(again).toBeFocused();
  await page.evaluate(() => void (window.__mockApp!.clock!.back = true));
  await page.keyboard.press("Enter");
  await expect(again).toHaveCount(0);
  await expect(line(page)).toBeFocused();
  await expect(status).toHaveText("Next alarm in 9 hours 12 minutes. Keep the lid open.");
});

test("what is open when the ringer goes stays as it was typed", async ({ page }) => {
  await open(page);
  await button(page, "7:00 Wake up Weekdays").click();
  await field(page, "Name").fill("Early");
  await tell(page, { ...clockWith().view, ringer: "gone", sentence: GONE });
  await setReply(page, "clock_set_alarm", { err: GONE });
  await button(page, "Save").click();
  await expect(words(page)).toHaveText(GONE);
  await expect(field(page, "Name")).toHaveValue("Early");
});

test("the sentence is read out when it becomes a warning, and not with every minute", async ({ page }) => {
  await open(page);
  const { view } = clockWith();
  const sentence = "Plug this computer in, or it may be asleep at 7:00.";
  await tell(page, { ...view, time: "21:49", sentence: "Next alarm in 9 hours 11 minutes. Keep the lid open." });
  await expect(page.locator(".sentence")).toHaveText("Next alarm in 9 hours 11 minutes. Keep the lid open.");
  await expect(page.locator(".figures")).toHaveText("21:49");
  await expect(page.getByRole("status")).toHaveText("");
  await expect(page.locator(".dot")).toHaveCount(0);
  await tell(page, { ...view, warn: true, sentence });
  await expect(page.getByRole("status")).toHaveText(sentence);
  await expect(page.locator(".dot")).toBeVisible();
});

test("until the ringer has answered there is the time and nothing to press", async ({ page }) => {
  await open(page, clockWith({ ringer: "asked", sentence: "", alarms: [], timers: [] }));
  await expect(page.locator(".figures")).toHaveText("21:48");
  await expect(button(page, "New alarm")).toHaveCount(0);
  await tell(page, clockWith({ sentence: "No alarm is on.", alarms: [], timers: [] }).view);
  await expect(page.locator(".sentence")).toHaveText("No alarm is on.");
  await expect(button(page, "New alarm")).toBeVisible();
});

test("a host that can't say what it has is told about, not a blank page", async ({ page }) => {
  await open(page, clockWith(), { replies: { clock_state: { err: "Clock can't show anything right now." } } });
  await expect(page.locator(".sentence")).toContainText("Clock can't show anything right now.");
  await expect(button(page, "Try again")).toBeVisible();
});

// ---- the stopwatch ----------------------------------------------------------------------------

test("the stopwatch counts on from the host, with the lap that runs first", async ({ page }) => {
  await page.clock.setFixedTime(0);
  await open(page);
  await menu(page, "view.stopwatch");
  const laps = items(page, "Laps");
  await expect(page.locator(".figures")).toHaveText("1:07.4");
  await expect(laps).toHaveText([/^0:21\.0 Lap 3/, /^0:24\.1 Lap 2/, /^0:22\.3 Lap 1/]);
  await page.clock.setFixedTime(12_340);
  await expect(page.locator(".figures")).toHaveText("1:19.7");
  await expect(laps.first()).toHaveText(/^0:33\.3 Lap 3/);

  await button(page, "Lap").click();
  await expect(laps).toHaveText([/^0:00\.0 Lap 4/, /^0:33\.3 Lap 3/, /^0:24\.1 Lap 2/, /^0:22\.3 Lap 1/]);
  await expect(page.getByRole("status")).toHaveText("Lap 3: 0:33.3");
  await button(page, "Stop").click();
  await expect(button(page, "Start")).toBeFocused();
  await expect(page.getByRole("status")).toHaveText("Stopped at 1:19.7");
  await page.clock.setFixedTime(60_000);
  await button(page, "Start").click();
  await expect(page.locator(".figures")).toHaveText("1:19.7");
  await button(page, "Stop").click();
  await button(page, "Reset").click();
  await expect(page.locator(".figures")).toHaveText("0:00.0");
  await expect(button(page, "Start")).toBeFocused();
  await expect(button(page, "Reset")).toHaveCount(0);
  await expect(page.getByRole("list")).toHaveCount(0);
  expect((await asked(page, "clock_stopwatch")).map((a) => (a as { press: string }).press)).toEqual(["lap", "stop", "start", "stop", "reset"]);
});

test("the 100th lap is refused in the host's words, and the keyboard scrolls through the laps", async ({ page }) => {
  await open(page, clockWith({ stopwatch: { runs: false, elapsed_ms: 990_000, laps: Array.from({ length: 99 }, () => 10_000) } }));
  await menu(page, "view.stopwatch");
  await expect(items(page, "Laps")).toHaveCount(100);
  await page.keyboard.press("Tab");
  const list = page.getByRole("group", { name: "Stopwatch" });
  await expect(list).toBeFocused();
  await page.keyboard.press("End");
  await expect.poll(() => list.evaluate((el) => el.scrollTop)).toBeGreaterThan(1000);
  await button(page, "Start").click();
  await button(page, "Lap").click();
  await expect(words(page)).toHaveText("That's 99 laps, the most Clock can keep.");
  await expect(items(page, "Laps")).toHaveCount(100);
});

// ---- the world clock --------------------------------------------------------------------------

test("a city is found and added by keyboard, and one that is there isn't added twice", async ({ page }) => {
  await open(page);
  await menu(page, "view.world");
  await expect(page.locator(".sentence")).toHaveText("Thursday 17 December, where you are.");
  await search(page).focus();
  await page.keyboard.type("Lo");
  const found = page.getByRole("option");
  await expect(found).toHaveText(["London United Kingdom, in your list already", "London Canada"]);
  await expect(search(page)).toHaveAttribute("aria-expanded", "true");
  await expect(search(page)).toHaveAttribute("aria-activedescendant", "found-0");
  await page.keyboard.press("Enter");
  expect(await asked(page, "clock_add_city")).toEqual([]);
  await page.keyboard.press("ArrowDown");
  await expect(found.nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(items(page, "Cities")).toHaveCount(4);
  await expect(items(page, "Cities").last()).toHaveClass(/added/);
  await expect(page.getByRole("status")).toHaveText("Added: London, 21:48, The same time as you");
  await expect(search(page)).toHaveValue("");
  await expect(search(page)).toBeFocused();
  await expect(found).toHaveCount(0);
  expect(await asked(page, "clock_add_city")).toEqual([{ id: 14, at: null }]);

  await button(page, "Undo").click();
  await expect(items(page, "Cities")).toHaveCount(3);
  await expect(search(page)).toBeFocused();
  expect(await asked(page, "clock_remove_city")).toEqual([{ id: 14 }]);

  await page.keyboard.type("Lis");
  await found.filter({ hasText: "Lisbon" }).click();
  await expect(items(page, "Cities").last()).toContainText("Lisbon");
});

test("only the answer for what is typed now counts", async ({ page }) => {
  await open(page);
  await menu(page, "view.world");
  const wait = (ms: number) => page.evaluate((ms) => void (window.__mockApp!.delays.clock_find_city = ms), ms);
  await search(page).focus();
  await wait(300);
  await page.keyboard.type("L");
  await wait(0);
  await page.keyboard.type("im");
  await expect(page.getByRole("option")).toHaveText(["Lima Peru"]);
  await page.waitForTimeout(400);
  await expect(page.getByRole("option")).toHaveText(["Lima Peru"]);
  await page.keyboard.press("Escape");
  await expect(search(page)).toHaveValue("");
  await expect(page.getByRole("option")).toHaveCount(0);

  // Enter before the answer takes the likeliest one of it, not of the one before.
  await page.keyboard.type("Lo");
  await expect(page.getByRole("option")).toHaveCount(2);
  await wait(200);
  await search(page).fill("Lisb");
  await page.keyboard.press("Enter");
  await expect(items(page, "Cities").last()).toContainText("Lisbon");

  await wait(0);
  await page.keyboard.type("Atlantis");
  await expect(words(page)).toHaveText("No city by that name.");
  // It stays while the answer to the next key is on its way, and goes with one that finds a city.
  await wait(300);
  await page.keyboard.type("x");
  await page.waitForTimeout(100);
  expect(await words(page).isVisible()).toBe(true);
  await wait(0);
  await search(page).fill("Li");
  // Lisbon was added above.
  await expect(page.getByRole("option")).toHaveText(["Lisbon Portugal, in your list already", "Lima Peru"]);
  await expect(words(page)).toHaveCount(0);
});

test("a city is added while the host still writes down another, and what it couldn't save is said where it was asked", async ({ page }) => {
  const NOT_SAVED = "Plutos couldn't save that. The disk may be full.";
  await open(page);
  await menu(page, "view.world");
  await page.evaluate(() => void (window.__mockApp!.delays.clock_add_city = 2000));
  const found = page.getByRole("option");
  await search(page).focus();
  await page.keyboard.type("Lis");
  await expect(found).toHaveText(["Lisbon Portugal"]);
  await page.keyboard.press("Enter");
  await search(page).fill("Lim");
  await expect(found).toHaveText(["Lima Peru"]);
  await page.keyboard.press("Enter");
  // Neither answer is there yet.
  expect(await asked(page, "clock_add_city")).toEqual([
    { id: 15, at: null },
    { id: 16, at: null },
  ]);
  expect(await page.locator(".added").count()).toBe(0);
  // What is typed when they come stays.
  await search(page).fill("Lo");
  await expect(items(page, "Cities").last()).toHaveClass(/added/);
  await expect(page.getByRole("status")).toHaveText("Added: Lima, 21:48, The same time as you");
  await expect(search(page)).toHaveValue("Lo");
  await expect(items(page, "Cities")).toHaveCount(5);

  await setReply(page, "clock_add_city", { err: NOT_SAVED });
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.locator(".foot").getByRole("alert")).toHaveText(NOT_SAVED);
  await tell(page, await page.evaluate(() => window.__mockApp!.clock!.view));
  await expect(search(page)).toHaveValue("Lo");
  await expect(search(page)).toBeFocused();

  await setReply(page, "clock_remove_city", { err: NOT_SAVED });
  await button(page, "Remove London").focus();
  await page.keyboard.press("Enter");
  await expect(items(page, "Cities").first().getByRole("alert")).toHaveText(NOT_SAVED);
  await expect(button(page, "Remove London")).toBeFocused();
  await expect(items(page, "Cities")).toHaveCount(5);
});

test("the 31st city is refused in the host's words", async ({ page }) => {
  const cities = Array.from({ length: 30 }, (_, i) => ({ id: 100 + i, name: `Town ${i + 1}`, time: "21:48", apart: "The same time as you" }));
  await open(page, clockWith({ cities }));
  await menu(page, "view.world");
  await search(page).focus();
  await page.keyboard.type("Lis");
  await expect(page.getByRole("option")).toHaveText(["Lisbon Portugal"]);
  await page.keyboard.press("Enter");
  await expect(words(page)).toHaveText("That's 30 cities, the most Clock can keep. Remove one first.");
  await expect(search(page)).toHaveValue("Lis");
  await expect(items(page, "Cities")).toHaveCount(30);
});

test("a city whose time this computer doesn't know has a dash where its time would be", async ({ page }) => {
  const NO_ZONE = "This computer doesn't know the time there.";
  await open(page);
  await menu(page, "view.world");
  // The host tells the new city before its answer comes.
  await page.evaluate(() => {
    window.__mockApp!.replies.clock_add_city = null;
    window.__mockApp!.delays.clock_add_city = 300;
  });
  await search(page).focus();
  await page.keyboard.type("Lim");
  await expect(page.getByRole("option")).toHaveText(["Lima Peru"]);
  await page.keyboard.press("Enter");
  const { view } = clockWith();
  await tell(page, { ...view, cities: [...view.cities, { id: 16, name: "Lima", time: "", apart: NO_ZONE }] });
  const lima = items(page, "Cities").last();
  await expect(lima).toHaveClass(/added/);
  await expect(page.getByRole("status")).toHaveText(`Added: Lima, ${NO_ZONE}`);
  await expect(lima.locator(".row-time")).toHaveText("—");
  await expect(lima.locator(".row-time > span")).toHaveAttribute("aria-hidden", "true");
  const left = (row: Locator) => row.locator(".row-name").evaluate((el) => el.getBoundingClientRect().left);
  expect(await left(lima)).toBe(await left(items(page, "Cities").first()));
});

// ---- what is kept, and how pages are reached --------------------------------------------------

test("the window's bar and its menu choose the page, and the host knows which one shows", async ({ page }) => {
  await open(page);
  const title = (name: string) => page.getByRole("heading", { name, exact: true });
  await expect(title("Alarms")).toHaveCount(1);
  await emitApp(page, { event: "tab", data: { tab: 1 } });
  await expect(title("Stopwatch")).toBeFocused();
  await emitApp(page, { event: "tab", data: { tab: 2 } });
  await expect(title("World clock")).toBeFocused();
  await menu(page, "view.alarms");
  await expect(title("Alarms")).toBeFocused();
  await menu(page, "view.world");
  await menu(page, "file.new_timer");
  await expect(page.getByRole("form", { name: "New timer" })).toBeVisible();
  await expect(field(page, "Minutes")).toBeFocused();
  await menu(page, "file.something_else");
  await expect.poll(async () => asked(page, "app_set_tab")).toEqual([0, 1, 2, 0, 2, 0].map((tab) => ({ tab })));
});

test("nothing is lost when the app was hidden", async ({ page }) => {
  await open(page);
  await line(page).fill("Wake me at");
  await button(page, "8:30 Yoga Saturday and Sunday").click();
  await field(page, "Name").fill("Stretching");
  await field(page, "Time").fill("9:4");
  await menu(page, "view.world");
  await search(page).fill("Lim");
  await expect(page.getByRole("option")).toHaveCount(1);
  const last = async () => (await asked(page, "app_save_state")).at(-1) as { state: string };
  await expect.poll(async () => (await last()).state).toContain("Lim");
  const { state } = await last();

  await open(page, clockWith(), { replies: { app_ready: { state, launch: { alarm: null } } } });
  await expect(search(page)).toHaveValue("Lim");
  await expect(search(page)).toBeFocused();
  expect(await asked(page, "app_set_tab")).toEqual([{ tab: 2 }]);
  await menu(page, "view.alarms");
  await expect(field(page, "Time")).toHaveValue("9:4");
  await expect(field(page, "Name")).toHaveValue("Stretching");
  await button(page, "Cancel").click();
  await expect(line(page)).toHaveValue("Wake me at");

  // What can't be read is nothing to fail on.
  await open(page, clockWith(), { replies: { app_ready: { state: "{", launch: null } } });
  await expect(items(page, "Alarms")).toHaveCount(4);
});

test("the window opens on the alarm it was asked for", async ({ page }) => {
  await open(page, clockWith(), { replies: { app_ready: { state: null, launch: { alarm: 3 } } } });
  await expect(field(page, "Name")).toHaveValue("Call the bank");
  await menu(page, "view.stopwatch");
  await emitApp(page, { event: "open_alarm", data: { id: 1 } });
  await expect(field(page, "Name")).toHaveValue("Wake up");
  await page.keyboard.press("Escape");
  await emitApp(page, { event: "open_alarm", data: { id: 99 } });
  await expect(words(page)).toHaveText("That alarm isn't there any more.");
  // With a box open, where the line is gone, it is said in the box.
  await button(page, "New alarm").click();
  await emitApp(page, { event: "open_alarm", data: { id: 98 } });
  await expect(box(page).getByRole("alert")).toHaveText("That alarm isn't there any more.");
});

test("the alarm the window was asked for opens once the ringer is there, also after it was gone", async ({ page }) => {
  const stopwatch = JSON.stringify({ shape: 1, page: 1, line: "", box: null, city: "" });
  await open(page, clockWith({ ringer: "asked", sentence: "" }), { replies: { app_ready: { state: stopwatch, launch: { alarm: 3 } } } });
  // Its page shows at once, its box once the ringer has said which alarms there are.
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Alarms");
  await expect(box(page)).toHaveCount(0);
  const { view } = clockWith();
  await tell(page, { ...view, ringer: "gone", sentence: GONE, warn: true });
  await expect(page.locator(".sentence")).toContainText(GONE);
  await expect(box(page)).toHaveCount(0);
  // Another one asked for meanwhile is the one that opens.
  await menu(page, "view.world");
  await emitApp(page, { event: "open_alarm", data: { id: 1 } });
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Alarms");
  await expect(box(page)).toHaveCount(0);
  await tell(page, view);
  await expect(field(page, "Name")).toHaveValue("Wake up");
  await expect(field(page, "Time")).toBeFocused();
});

test("high contrast comes from the host, as the system's setting doesn't reach the page", async ({ page }) => {
  await open(page);
  const html = page.locator("html");
  const quiet = page.locator(".row-more").first();
  await expect(html).not.toHaveAttribute("data-hc");
  await expect(quiet).toHaveCSS("color", tokenRgb("quiet"));
  await emitApp(page, { event: "contrast", data: { high: true } });
  await expect(html).toHaveAttribute("data-hc", "");
  // High contrast deepens the quiet colour (@plutos/app's hc.css), as everywhere else on the desktop.
  await expect(quiet).toHaveCSS("color", tokenRgb("quiet", "hc.css"));
  await emitApp(page, { event: "contrast", data: { high: false } });
  await expect(html).not.toHaveAttribute("data-hc");
});

test("a name in a right-to-left script reads from the right, where it is shown", async ({ page }) => {
  const { view } = clockWith();
  const name = "منبه الصباح";
  await open(page, clockWith({ alarms: view.alarms.map((a, i) => (i === 0 ? { ...a, name } : a)), timers: view.timers.map((t) => ({ ...t, name })) }));
  await expect(items(page, "Alarms").first().locator(".row-name")).toHaveCSS("direction", "rtl");
  await expect(items(page, "Timers").first().locator(".row-name")).toHaveCSS("direction", "rtl");
  await expect(items(page, "Alarms").nth(1).locator(".row-name")).toHaveCSS("direction", "ltr");
});

// ---- outside text, and room --------------------------------------------------------------------

test("names with markup stay text", async ({ page }) => {
  const name = "<img src=x onerror=document.title='x'><b>Tea</b>";
  const { view, places } = clockWith();
  await open(page, {
    view: {
      ...view,
      sentence: name,
      alarms: view.alarms.map((a) => ({ ...a, name })),
      timers: view.timers.map((t) => ({ ...t, name })),
      cities: view.cities.map((c) => ({ ...c, name })),
    },
    places: places.map((p) => ({ ...p, name: `L${name}`, country: name })),
  });
  await expect(page.locator(".sentence")).toHaveText(name);
  await expect(items(page, "Alarms").first()).toContainText(name);
  await expect(items(page, "Timers").first()).toContainText(name);
  await items(page, "Alarms").first().getByRole("button").click();
  await expect(field(page, "Name")).toHaveValue(name);
  await button(page, "Delete").click();
  await expect(items(page, "Alarms").first()).toContainText(`${name} Deleted`);
  await menu(page, "view.world");
  await expect(items(page, "Cities").first()).toContainText(name);
  await search(page).fill("L");
  await expect(page.getByRole("option").first()).toContainText(name);
  await expect(page.locator("main img, main b")).toHaveCount(0);
});

/** What sticks out of the window, or is cut off in it. */
const cutOff = (page: Page) =>
  page.evaluate(() => {
    const wide = document.documentElement.clientWidth;
    const out: string[] = [];
    for (const el of document.querySelectorAll<HTMLElement>("main *:not(svg, svg *, .bar *, .sr-only, .sr-only *)")) {
      if (el.getClientRects().length === 0) continue;
      const { left, right, top, bottom } = el.getBoundingClientRect();
      const what = `${el.tagName} ${el.className} "${(el.textContent || (el as HTMLInputElement).placeholder || "").slice(0, 30)}"`;
      if (left < 0 || right > wide + 0.5) out.push(`${what} is from ${left} to ${right} in ${wide}`);
      // What scrolls may be out of sight; what doesn't, mustn't.
      if (!el.closest(".shown") && (top < -0.5 || bottom > innerHeight + 0.5)) out.push(`${what} is from y ${top} to ${bottom} in ${innerHeight}`);
      if (!(el instanceof HTMLInputElement)) {
        if (el.scrollWidth > el.clientWidth + 1) out.push(`${what} needs ${el.scrollWidth}, has ${el.clientWidth}`);
        continue;
      }
      const text = el.value || el.placeholder;
      const ruler = document.createElement("span");
      ruler.textContent = text;
      const { fontFamily, fontSize, fontWeight, letterSpacing } = getComputedStyle(el);
      Object.assign(ruler.style, { position: "absolute", visibility: "hidden", whiteSpace: "pre", fontFamily, fontSize, fontWeight, letterSpacing });
      document.body.append(ruler);
      const room = el.clientWidth - Number.parseFloat(getComputedStyle(el).paddingLeft) - Number.parseFloat(getComputedStyle(el).paddingRight);
      const needs = ruler.getBoundingClientRect().width;
      ruler.remove();
      if (needs > room + 1) out.push(`${what} "${text}" needs ${needs}, has ${room}`);
    }
    return out;
  });

for (const { how, size, scale } of [
  { how: "in a 360 px wide window", size: { width: 360, height: 664 }, scale: 1 },
  // WebKit draws the whole page twice as large then, so it has half the room.
  { how: "with text at 200 %, as WebKit zooms it", size: { width: 280, height: 332 }, scale: 1 },
  { how: "with text at 200 %, from the text scale", size: { width: 560, height: 664 }, scale: 2 },
]) {
  test(`nothing is cut off ${how}`, async ({ page }) => {
    const { view } = twelve();
    const name = "Bring the blue folder and the Donaudampfschifffahrtsgesellschaft";
    const long = { ...view, alarms: view.alarms.map((a) => ({ ...a, name: name.slice(0, 60), time: "12:45 PM" })) };
    const timers = [{ ...view.timers[0]!, left_ms: 36_000_000, length_s: 40_000, paused: true, when: "Paused" }];
    await open(page, twelve({ ...long, timers, stopwatch: { runs: false, elapsed_ms: 360_000_000, laps: [180_000_000] } }), { size });
    await page.evaluate((s) => document.documentElement.style.setProperty("--text-scale", String(s)), scale);
    await expect(items(page, "Alarms")).toHaveCount(4);
    expect(await cutOff(page)).toEqual([]);
    await line(page).fill("No");
    await page.keyboard.press("Enter");
    await expect(words(page)).toBeVisible();
    expect(await cutOff(page)).toEqual([]);
    await items(page, "Alarms").first().getByRole("button").click();
    await expect(field(page, "Time")).toBeFocused();
    await expect.poll(() => inSight(field(page, "Time"))).toBe(true);
    await field(page, "Name").fill("Early");
    await expect(button(page, "Cancel")).toBeVisible();
    expect(await cutOff(page)).toEqual([]);
    await button(page, "Cancel").click();
    await button(page, "New timer").click();
    await expect(field(page, "Minutes")).toBeVisible();
    expect(await cutOff(page)).toEqual([]);
    await menu(page, "view.stopwatch");
    await expect(page.locator(".figures")).toHaveText("100:00:00.0");
    expect(await cutOff(page)).toEqual([]);
    await menu(page, "view.world");
    await search(page).fill("L");
    await expect(page.getByRole("option")).toHaveCount(4);
    expect(await cutOff(page)).toEqual([]);
  });
}

// ---- the plain functions ------------------------------------------------------------------------

test("what is typed is a time, or it isn't", () => {
  const at = (typed: string, h12 = false, pm = false) => {
    const t = readTime(typed, h12, pm);
    return t === null ? null : timeText(t, false);
  };
  const times = { "7": "7:00", "730": "7:30", "7:30": "7:30", "7.30": "7:30", " 19:30 ": "19:30", "1930": "19:30", "0:05": "0:05", "7 pm": "19:00", "12am": "0:00", "12:30 p.m.": "12:30" };
  for (const [typed, time] of Object.entries(times)) expect(at(typed), typed).toBe(time);
  for (const typed of ["", "7:", "7:5", "77", "760", "24:00", "13 pm", "0 am", "seven", "-7", "12345"]) expect(at(typed), typed).toBe(null);
  // On a 12-hour clock the chosen half counts, unless the hour says it itself.
  expect([at("7", true, false), at("7", true, true), at("12", true, false), at("12", true, true)]).toEqual(["7:00", "19:00", "0:00", "12:00"]);
  expect([at("19", true, false), at("0:15", true, true), at("7 am", true, true)]).toEqual(["19:00", "0:15", "7:00"]);
  expect([0, 725, 1439].map((t) => timeText(t, true))).toEqual(["12:00", "12:05", "11:59"]);
  expect([step(1439, 1), step(0, -1), step(30, -60)]).toEqual([0, 1439, 1410]);
  expect([inHour("7:30", 1), inHour("7:30", 2), inHour("730", 1), inHour("730", 3), inHour("19", 2)]).toEqual([true, false, true, false, true]);
});

test("a timer ends at 0:00, a stopwatch shows the tenth that is over", () => {
  expect([86_400_000, 3_599_001, 60_000, 1001, 1000, 1, 0].map(leftText)).toEqual(["24:00:00", "1:00:00", "1:00", "0:02", "0:01", "0:01", "0:00"]);
  expect([0, 99, 100, 67_499, 3_727_400].map(watchText)).toEqual(["0:00.0", "0:00.0", "0:00.1", "1:07.4", "1:02:07.4"]);
});

test("the assistant names days in words", () => {
  const days = { "": 0, once: 0, "Every day": 127, weekdays: 31, weekends: 96, "mon, thu": 9, "Monday and Friday": 17, Tues: 2 };
  for (const [said, bits] of Object.entries(days)) expect(readDays(said), said).toBe(bits);
  for (const said of ["someday", "mo", "constructor", "mon, never"]) expect(readDays(said), said).toBe(null);
});

test("on a 12-hour clock an hour without AM or PM is asked about, and set once it is answered", async ({ page }) => {
  await open(page, twelve());
  await line(page).fill("Weekdays at 7");
  await page.keyboard.press("Enter");
  const which = (question: string) => page.getByRole("group", { name: question });
  await expect(which("Morning or evening?").getByRole("alert")).toHaveText("Morning or evening?");
  await expect(button(page, "7:00 AM")).toBeFocused();
  await expect(button(page, "7:00 PM")).toBeVisible();
  // Nothing is set yet, and the sentence stays.
  await expect(items(page, "Alarms")).toHaveCount(4);
  await expect(line(page)).toHaveValue("Weekdays at 7");

  await button(page, "7:00 PM").click();
  await expect(which("Morning or evening?")).toHaveCount(0);
  await expect(items(page, "Alarms")).toHaveCount(5);
  await expect(line(page)).toHaveValue("");
  await expect(line(page)).toBeFocused();
  expect(await asked(page, "clock_say")).toEqual([{ text: "Weekdays at 7" }, { text: "Weekdays at 7", half: "pm" }]);

  // Typing again takes the question away.
  await line(page).fill("at 12");
  await page.keyboard.press("Enter");
  await expect(which("Noon or midnight?")).toBeVisible();
  await line(page).fill("at 12 pm");
  await expect(which("Noon or midnight?")).toHaveCount(0);
});
