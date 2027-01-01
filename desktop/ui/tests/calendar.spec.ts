// Calendar's page. The host's answers are canned (calendar-view.ts); the real host is Rust
// (app-host/src/apps/calendar.rs).
import { expect, type Page, test } from "@playwright/test";
import type { CalendarItem } from "../src/gen/apps/CalendarItem";
import { addMonths, moved, placed, reminderText, shown, title } from "../src/apps/calendar/days";
import { DETAILS, DRAFT, EVENTS, REPLIES, timed, VIEW } from "./calendar-view";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

async function open(page: Page, replies: Record<string, unknown> = {}) {
  await mountApp(page, "calendar", { replies: { ...REPLIES, ...replies } });
  await page.setViewportSize({ width: 960, height: 640 });
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}

const button = (page: Page, name: string | RegExp) => page.getByRole("button", { name, exact: true });
const day = (page: Page, name: string | RegExp) => page.getByRole("gridcell").getByRole("button", { name, exact: true });
const show = (page: Page, view: string) => page.getByRole("radio", { name: view }).click();
const field = (page: Page, name: string) => page.getByRole("form").getByLabel(name, { exact: true });
const alert = (page: Page) => page.getByRole("alert").filter({ hasText: /./ });

/** What the page sent with each call to `name`. */
const sent = async (page: Page, name: string) =>
  (await appCalls(page)).filter((c) => c.call === name).map((c) => ("args" in c ? (c.args as Record<string, unknown>) : null));
const views = (page: Page) => sent(page, "calendar_view");

/** Holds back what the host answers to `call`, until `answer`. */
const hold = (page: Page, call: string) =>
  page.evaluate((call) => {
    const host = window.webkit!.messageHandlers!.pikko!;
    const post = host.postMessage.bind(host);
    const held = window as unknown as { answer(): void };
    const free = new Promise<void>((done) => (held.answer = done));
    host.postMessage = async (message) => {
      const answer = await post(message);
      if ((JSON.parse(message) as { body: { call: string } }).body.call === call) await free;
      return answer;
    };
  }, call);
/** Now it comes, and the page has drawn what it does with it. */
const answer = (page: Page) =>
  page.evaluate(async () => {
    (window as unknown as { answer(): void }).answer();
    for (let i = 0; i < 3; i++) await new Promise((done) => requestAnimationFrame(done));
  });

// ---- days and events

test("a month from Monday, with today marked and what each day has on", async ({ page }) => {
  await open(page);
  expect((await views(page)).at(-1)).toEqual({ from: "2026-11-30", days: 35 });
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("December 2026");
  const grid = page.getByRole("grid", { name: "December 2026" });
  await expect(grid.getByRole("columnheader").first()).toHaveAccessibleName("Monday");
  await expect(grid.getByRole("gridcell")).toHaveCount(35);
  await expect(grid.locator('[aria-current="date"]')).toHaveAccessibleName("Wednesday 23 December, today, 4 events");
  await expect(day(page, "Tuesday 22 December, 1 event")).toBeVisible();
  // Three lines have room: two events, and how many more.
  await expect(grid.getByRole("gridcell").filter({ has: button(page, /23 December/) })).toContainText("+2 more");
  await expect(page.getByRole("region", { name: "Today, Wednesday 23 December" }).getByRole("listitem")).toHaveText([
    "Trip to GoaAll day, until Thursday 24 December",
    "Lunch with Asha13:00 to 14:30",
    "Physics lab14:00 to 16:00",
    "Piano18:00 to 18:30",
  ]);
  await day(page, "Friday 25 December").click();
  await expect(page.getByRole("region", { name: "Friday 25 December" })).toContainText("Nothing on this day.");
});

test("the keyboard goes from day to day, into a day and back", async ({ page }) => {
  await open(page);
  await button(page, "Today").click();
  await expect(day(page, /^Wednesday 23 December/)).toBeFocused();
  for (const [key, name] of [
    ["ArrowRight", "Thursday 24 December, 1 event"],
    ["ArrowUp", "Thursday 17 December"],
    ["Home", "Monday 14 December"],
    ["End", "Sunday 20 December"],
    ["PageDown", "Wednesday 20 January 2027"],
    ["Shift+PageUp", "Tuesday 20 January"],
  ] as const) {
    await page.keyboard.press(key);
    await expect(day(page, name)).toBeFocused();
  }
  await expect.poll(async () => (await views(page)).at(-1)).toEqual({ from: "2025-12-29", days: 35 });

  await button(page, "Today").click();
  await page.keyboard.press("Enter");
  await expect(button(page, /^Trip to Goa/)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(button(page, /^Lunch with Asha/)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Piano" })).toBeFocused();
  expect(await sent(page, "calendar_event")).toEqual([{ id: EVENTS[1]!.id }]);
  await page.keyboard.press("Escape");
  await expect(button(page, /^Lunch with Asha/)).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(day(page, /^Wednesday 23 December/)).toBeFocused();
});

test("a week by the hour: events side by side, and the arrows go through them", async ({ page }) => {
  await open(page);
  await show(page, "Week");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("21 to 27 December 2026");
  await expect.poll(async () => (await views(page)).at(-1)).toEqual({ from: "2026-12-21", days: 7 });
  const box = async (name: RegExp) => (await page.locator(".block").filter({ hasText: name }).boundingBox())!;
  const [lunch, lab, piano] = [await box(/Lunch/), await box(/Physics/), await box(/Piano/)];
  expect(lunch.x + lunch.width).toBeLessThanOrEqual(lab.x);
  expect(piano.width).toBeGreaterThan(lunch.width * 1.8);
  expect(lab.height / piano.height).toBeCloseTo(4, 0);
  // The time now is in sight.
  await expect(page.locator(".now")).toBeInViewport();

  const today = button(page, "Wednesday 23 December, today, 4 events");
  await today.focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("group", { name: "Wednesday 23 December, all day" }).getByRole("button")).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(button(page, "Lunch with Asha, 13:00 to 14:30")).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(today).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(button(page, "Tuesday 22 December, 1 event")).toBeFocused();
  await page.keyboard.press("PageDown");
  await expect(button(page, "Tuesday 29 December")).toBeFocused();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("28 December 2026 to 3 January 2027");
});

test("an empty hour that is pointed at starts an event there", async ({ page }) => {
  await open(page);
  await show(page, "Day");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Wednesday 23 December 2026");
  const column = page.locator(".column");
  const hour = (await column.boundingBox())!.height / 24;
  await column.click({ position: { x: 20, y: 20.6 * hour } });
  await expect(field(page, "Starts at")).toHaveValue("20:30");
  await expect(field(page, "Ends at")).toHaveValue("21:30");
});

// ---- adding and changing

test("a new event: its end follows its start, and it is shown when it is saved", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Control+n");
  await expect(field(page, "Title")).toBeFocused();
  await page.keyboard.type("Dentist");
  // The next hour, for today.
  await expect(field(page, "Starts at")).toHaveValue("15:00");
  await field(page, "Starts at").fill("9.30 pm");
  await expect(field(page, "Ends at")).toHaveValue("22:30");
  await page.keyboard.press("ArrowUp");
  await expect(field(page, "Starts at")).toHaveValue("21:35");
  await field(page, "Starts at").fill("23:15");
  await expect(button(page, "Ends on: Thursday 24 December")).toBeVisible();
  await expect(field(page, "Ends at")).toHaveValue("0:15");
  // A day is chosen with the keyboard; Escape closes only that.
  await button(page, "Starts on: Wednesday 23 December").click();
  await page.keyboard.press("Escape");
  await expect(button(page, "Starts on: Wednesday 23 December")).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(button(page, "Starts on: Wednesday 30 December")).toBeFocused();
  await field(page, "Repeats").selectOption("Every week");
  await button(page, "Repeats until: No last day").click();
  await expect(button(page, "Save")).toBeInViewport();
  await page.keyboard.press("PageDown");
  await page.keyboard.press("Enter");
  await field(page, "Reminder").selectOption("30 minutes before");
  await field(page, "Place").fill("Main Street");
  await field(page, "Notes").fill("Bring the card");
  await field(page, "Title").press("Enter");
  await expect(button(page, /^Piano/)).toBeFocused();
  expect(await sent(page, "calendar_save")).toEqual([
    {
      id: null,
      once: false,
      draft: {
        title: "Dentist",
        all_day: false,
        first: "2026-12-30",
        last: "2026-12-31",
        start: 1395,
        end: 15,
        place: "Main Street",
        notes: "Bring the card",
        repeat: "weekly",
        until: "2027-01-31",
        reminders: [30],
        zone: "Asia/Kolkata",
      },
    },
  ]);
});

test("a whole day has no times, and its own reminders", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  await page.getByRole("switch", { name: "All day" }).click();
  await expect(field(page, "Starts at")).toHaveCount(0);
  await expect(field(page, "Reminder").locator("option:checked")).toHaveText("The day before at 9:00");
  await page.getByRole("switch", { name: "All day" }).click();
  await expect(field(page, "Starts at")).toHaveValue("15:00");
  await expect(field(page, "Reminder").locator("option:checked")).toHaveText("10 minutes before");
});

test("what isn't a time is said, and what the host refuses", async ({ page }) => {
  await open(page, { calendar_save: { err: "The end is before the start." } });
  await button(page, "New event").click();
  await field(page, "Ends at").fill("teatime");
  await expect(alert(page)).toHaveCount(0);
  await button(page, "Save").click();
  await expect(alert(page)).toHaveText("That isn't a time. Try 7:30.");
  await expect(field(page, "Ends at")).toBeFocused();
  expect(await sent(page, "calendar_save")).toEqual([]);
  await field(page, "Ends at").fill("8");
  await button(page, "Save").click();
  await expect(alert(page)).toHaveText("The end is before the start.");
  expect(await sent(page, "calendar_save")).toHaveLength(1);
});

test("one that repeats is changed or deleted alone, or with all of them", async ({ page }) => {
  await open(page);
  const piano = page.getByRole("listitem").filter({ hasText: "Piano" }).getByRole("button");
  await piano.click();
  await expect(page.getByRole("region", { name: "Piano" })).toContainText("Every weekMusic schoolReminder: 10 minutes beforeBring the blue book");
  await button(page, "Change").click();
  await expect(button(page, "Only this one")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("form", { name: "Change only this one" })).toBeVisible();
  await expect(field(page, "Repeats")).toHaveCount(0);
  await field(page, "Title").fill("Piano exam");
  await button(page, "Save").click();
  await piano.click();
  await button(page, "Change").click();
  await button(page, "Every one").click();
  // The first of them, a week before.
  await expect(button(page, "Starts on: Wednesday 16 December")).toBeVisible();
  await field(page, "Title").fill("Violin");
  await button(page, "Save").click();
  const { id } = EVENTS[3]!;
  await expect.poll(() => sent(page, "calendar_save")).toEqual([
    { id, once: true, draft: { ...DETAILS.once, title: "Piano exam" } },
    { id, once: false, draft: { ...DRAFT, title: "Violin" } },
  ]);

  await piano.click();
  await button(page, "Delete").click();
  await button(page, "Only this one").click();
  await expect(page.getByRole("status").filter({ hasText: "Deleted: Piano" })).toBeVisible();
  await expect(day(page, /^Wednesday 23 December/)).toBeFocused();
  await page.keyboard.press("Control+z");
  await expect(piano).toBeFocused();
  expect(await sent(page, "calendar_delete")).toEqual([{ id, once: true }]);
  expect(await sent(page, "calendar_put_back")).toEqual([{ id, once: true }]);
});

test("one that repeats in a way that can't be shown is only deleted", async ({ page }) => {
  const event = { ...DRAFT, repeat: "other" };
  await open(page, { calendar_event: { ...DETAILS, repeats: "", fixed: true, event, once: null } });
  await page.getByRole("listitem").last().getByRole("button").click();
  await expect(page.getByText("It repeats in a way Calendar can't show yet.")).toBeVisible();
  await expect(button(page, "Change")).toHaveCount(0);
  await button(page, "Delete").click();
  expect(await sent(page, "calendar_delete")).toEqual([{ id: EVENTS[3]!.id, once: false }]);
});

test("a way to repeat that the form can't make is kept", async ({ page }) => {
  const event = { ...DRAFT, repeat: "other" };
  await open(page, { calendar_event: { ...DETAILS, repeats: "Every week on Monday and Friday", event } });
  await page.getByRole("listitem").last().getByRole("button").click();
  await button(page, "Change").click();
  await button(page, "Every one").click();
  await expect(field(page, "Repeats").locator("option:checked")).toHaveText("Every week on Monday and Friday");
  await field(page, "Title").fill("Violin");
  await button(page, "Save").click();
  await expect.poll(async () => ((await sent(page, "calendar_save"))[0]?.draft as { repeat: string }).repeat).toBe("other");
});

test("what was typed isn't lost", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  await field(page, "Title").fill("Dentist");
  await button(page, "Cancel").click();
  await expect(page.getByRole("form")).toHaveCount(0);
  await button(page, "Undo").click();
  await expect(field(page, "Title")).toHaveValue("Dentist");
});

test("an open form is kept on the disk, and is there at the next start", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  // Longer than what the window itself can keep.
  const notes = "Bring the card. ".repeat(2_500);
  await field(page, "Title").fill("Dentist");
  await field(page, "Notes").fill(notes);
  const last = async () => (await sent(page, "calendar_keep")).at(-1)?.form as { id: null; once: boolean; draft: { title: string; notes: string } } | null | undefined;
  await expect.poll(async () => (await last())?.draft.notes).toBe(notes);
  const kept = (await last())!;
  expect(kept).toMatchObject({ id: null, once: false, draft: { title: "Dentist" } });
  await button(page, "Cancel").click();
  await expect.poll(last).toBe(null);

  await open(page, { calendar_kept: { ...kept, draft: { ...kept.draft, notes: "" }, repeats: "", was: null } });
  await expect(page.getByRole("form", { name: "New event" })).toBeVisible();
  await expect(field(page, "Title")).toHaveValue("Dentist");
  await button(page, "Save").click();
  await expect.poll(last).toBe(null);

  // A change to one of those that repeat.
  const { id } = EVENTS[3]!;
  const draft = { ...DRAFT, title: "Violin" };
  await open(page, { calendar_kept: { id, once: false, draft, repeats: "Every week", was: DRAFT } });
  await expect(page.getByRole("form", { name: "Change every one" })).toBeVisible();
  await button(page, "Save").click();
  await expect.poll(() => sent(page, "calendar_save")).toEqual([{ id, once: false, draft }]);
});

test("what is typed is kept at once when the window is hidden, and it is said when it can't be", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-23T14:32:10") });
  await open(page, { calendar_keep: { err: "What you type can't be kept until you save it: no room left." } });
  await button(page, "New event").click();
  await field(page, "Title").fill("Dentist");
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect.poll(async () => (await sent(page, "calendar_keep")).length).toBe(1);
  await expect(alert(page)).toHaveText("What you type can't be kept until you save it: no room left.");
});

test("a late answer to Save closes only what it saved", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  await field(page, "Title").fill("Dentist");
  await hold(page, "calendar_save");
  await button(page, "Save").click();
  await field(page, "Notes").fill("Bring the card");
  await answer(page);
  // It is saved, and what was typed since is a change to it.
  await expect(page.getByRole("form", { name: "Change event" })).toBeVisible();
  await expect(field(page, "Notes")).toHaveValue("Bring the card");
  await expect(field(page, "Notes")).toBeFocused();
  await button(page, "Save").click();
  await expect(page.getByRole("form")).toHaveCount(0);
  const saves = await sent(page, "calendar_save");
  expect(saves.map((s) => s!.id)).toEqual([null, EVENTS[3]!.id]);
  expect(saves[1]!.draft).toMatchObject({ title: "Dentist", notes: "Bring the card" });
});

test("Cancel waits for the answer to Save", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  await field(page, "Title").fill("Dentist");
  await hold(page, "calendar_save");
  await button(page, "Save").click();
  await button(page, "Cancel").click();
  await answer(page);
  await expect(page.getByRole("form")).toHaveCount(0);
  await expect(page.getByText("Your changes weren't saved.")).toHaveCount(0);
  await expect(button(page, /^Piano/)).toBeFocused();
});

test("an event that comes late doesn't take the form away", async ({ page }) => {
  await open(page);
  await show(page, "Week");
  await button(page, "New event").click();
  await field(page, "Title").fill("Dentist");
  await hold(page, "calendar_event");
  await page.locator(".block").filter({ hasText: "Piano" }).click();
  await field(page, "Title").fill("Dentist, second floor");
  await answer(page);
  await expect(field(page, "Title")).toHaveValue("Dentist, second floor");
  await expect(field(page, "Title")).toBeFocused();
});

test("Undo puts the open form aside first, and is done once", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  await field(page, "Title").fill("Dentist");
  await button(page, "Cancel").click();
  await button(page, "New event").click();
  await field(page, "Title").fill("Piano exam");
  await button(page, "Undo").click();
  await expect(field(page, "Title")).toHaveValue("Dentist");
  await button(page, "Undo").click();
  await expect(field(page, "Title")).toHaveValue("Piano exam");
  await field(page, "Title").fill("");
  await button(page, "Cancel").click();

  await page.getByRole("listitem").last().getByRole("button").click();
  await button(page, "Delete").click();
  const every = button(page, "Every one");
  await expect(every).toHaveAttribute("data-pap-risk", "delete");
  await expect(button(page, "Only this one")).toHaveAttribute("data-pap-risk", "delete");
  await every.click();
  await hold(page, "calendar_put_back");
  await expect(page.getByText("Deleted: Piano")).toBeVisible();
  await page.keyboard.press("Control+z");
  await page.keyboard.press("Control+z");
  await answer(page);
  await expect(button(page, "Undo")).toHaveCount(0);
  expect(await sent(page, "calendar_put_back")).toHaveLength(1);
});

test("an Undo that failed can be tried again", async ({ page }) => {
  await open(page, { calendar_put_back: { err: "Calendar couldn't save that, so nothing has changed. Try again." } });
  await page.getByRole("listitem").last().getByRole("button").click();
  await button(page, "Delete").click();
  await button(page, "Every one").click();
  await button(page, "Undo").click();
  await expect(alert(page)).toHaveText("Calendar couldn't save that, so nothing has changed. Try again.");
  await setReply(page, "calendar_put_back", null);
  await button(page, "Undo").click();
  await expect(button(page, "Undo")).toHaveCount(0);
  await expect(alert(page)).toHaveCount(0);
});

test("a form that was open while the time zone changed says which one its times are in", async ({ page }) => {
  await open(page);
  await button(page, "New event").click();
  await expect(page.getByText("time zone")).toHaveCount(0);
  await setReply(page, "calendar_view", { ...VIEW, zone: "Europe/Berlin" });
  await emitApp(page, { event: "calendar_changed" });
  await expect(page.getByText("These times are in the time zone Asia/Kolkata.")).toBeVisible();
  await button(page, "Save").click();
  await expect.poll(async () => ((await sent(page, "calendar_save"))[0]?.draft as { zone: string } | undefined)?.zone).toBe("Asia/Kolkata");
});

// ---- importing

test("a file is shown first, and only Add adds it; then it can be undone", async ({ page }) => {
  await open(page);
  await button(page, "Import…").click();
  await expect(page.getByRole("status").filter({ hasText: "Add 12 events to your calendar? 2 events couldn't be read." })).toBeVisible();
  const list = page.getByRole("list", { name: "Events in the file" });
  await expect(list.getByRole("listitem")).toHaveText([/New Year's Day/, /Team lunch/, "And 10 more"]);
  expect(await sent(page, "calendar_add")).toHaveLength(0);
  await expect(button(page, "Undo")).toHaveCount(0);
  await button(page, "Add").click();
  await expect(page.getByRole("status").filter({ hasText: "Added 12 events. 2 events couldn't be read." })).toBeVisible();
  expect(await sent(page, "calendar_add")).toHaveLength(1);
  await expect(button(page, "Add")).toHaveCount(0);
  await expect(button(page, "Undo")).toBeFocused();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("January 2027");
  await button(page, "Undo").click();
  await expect(day(page, "Tuesday 5 January 2027")).toBeFocused();
  expect(await sent(page, "calendar_take_back")).toHaveLength(1);

  // What was changed since stays, and it says so.
  await setReply(page, "calendar_take_back", "1 event that you changed since then was left.");
  await button(page, "Import…").click();
  await button(page, "Add").click();
  await button(page, "Undo").click();
  await expect(page.getByText("1 event that you changed since then was left.")).toBeVisible();
  await expect(button(page, "Undo")).toHaveCount(0);

  // Closed without Add: nothing is added.
  await button(page, "Import…").click();
  await page.getByRole("button", { name: "Close this message" }).click();
  await expect(button(page, "Add")).toHaveCount(0);
  expect(await sent(page, "calendar_add")).toHaveLength(2);

  // After a save there is nothing to undo any more.
  await button(page, "Import…").click();
  await button(page, "Add").click();
  await expect(button(page, "Undo")).toBeVisible();
  await button(page, "New event").click();
  await button(page, "Save").click();
  await expect(page.getByRole("form")).toHaveCount(0);
  await expect(page.getByText("Added 12 events.")).toHaveCount(0);

  await setReply(page, "calendar_import", { err: "notes.txt isn't a calendar file. Choose one whose name ends in .ics." });
  await button(page, "Import…").click();
  await expect(alert(page)).toHaveText("notes.txt isn't a calendar file. Choose one whose name ends in .ics.");
});

test("a file that is shown follows a switch of the clock", async ({ page }) => {
  await open(page);
  await button(page, "Import…").click();
  const lunch = page.getByRole("list", { name: "Events in the file" }).getByRole("listitem").nth(1);
  await expect(lunch).toHaveText("Team lunch Tuesday 5 January 2027, 12:30 to 13:30");
  await setReply(page, "calendar_view", { ...VIEW, h12: true });
  await emitApp(page, { event: "calendar_changed" });
  await expect(lunch).toHaveText("Team lunch Tuesday 5 January 2027, 12:30 PM to 1:30 PM");
  await expect(button(page, "Add")).toBeVisible();
});

test("an event that is open follows a switch of the clock", async ({ page }) => {
  await open(page);
  await page.getByRole("listitem").filter({ hasText: "Piano" }).getByRole("button").click();
  const piano = page.getByRole("region", { name: "Piano" });
  await expect(piano.getByText("Wednesday 23 December, 18:00 to 18:30")).toBeVisible();
  await setReply(page, "calendar_view", { ...VIEW, h12: true });
  await emitApp(page, { event: "calendar_changed" });
  await expect(piano.getByText("Wednesday 23 December, 6:00 PM to 6:30 PM")).toBeVisible();
  await expect(piano.getByText("18:00 to 18:30")).toHaveCount(0);
  expect(await sent(page, "calendar_event")).toHaveLength(1);
});

test("a file with nothing to add has no Add", async ({ page }) => {
  await open(page, { calendar_import: { message: "Nothing new: those 3 events are here already.", events: [], more: 0, adds: 0 } });
  await button(page, "Import…").click();
  await expect(page.getByRole("status").filter({ hasText: "Nothing new: those 3 events are here already." })).toBeVisible();
  await expect(button(page, "Add")).toHaveCount(0);
  await expect(button(page, "Undo")).toHaveCount(0);
});

test("files that Calendar was opened with are shown, at the start and later, and not added", async ({ page }) => {
  const words = (n: number) => ({ message: `Add ${n} events to your calendar?`, events: [], more: n, adds: n });
  await open(page, { calendar_opened: words(2) });
  await expect(page.getByRole("status").filter({ hasText: "Add 2 events to your calendar?" })).toBeVisible();
  await setReply(page, "calendar_opened", words(3));
  await emitApp(page, { event: "calendar_opened" });
  await expect(page.getByRole("status").filter({ hasText: "Add 3 events to your calendar?" })).toBeVisible();
  expect(await sent(page, "calendar_opened")).toHaveLength(2);
  expect(await sent(page, "calendar_add")).toHaveLength(0);
  await button(page, "Add").click();
  await expect(page.getByRole("status").filter({ hasText: "Added 12 events." })).toBeVisible();
});

test("a file that couldn't be taken in at the start is said", async ({ page }) => {
  const why = "notes.txt isn't a calendar file. Choose one whose name ends in .ics.";
  await open(page, { calendar_opened: { err: why } });
  await expect.poll(() => sent(page, "calendar_kept")).toHaveLength(1);
  await expect(alert(page)).toHaveText(why);
});

// ---- keeping up

test("it asks again when the time moves on or something changed, and not while hidden", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-23T14:32:10") });
  await open(page);
  const asked = async () => (await views(page)).length;
  const month = await asked();
  // A month only changes with the day.
  await page.clock.runFor(120_000);
  expect(await asked()).toBe(month);
  await setReply(page, "calendar_view", { ...VIEW, h12: true, now: 1439 });
  await emitApp(page, { event: "calendar_changed" });
  await expect.poll(asked).toBe(month + 1);
  await setReply(page, "calendar_view", { ...VIEW, today: "2026-12-24", now: 0 });
  await page.clock.runFor(61_000);
  await expect(page.locator('[aria-current="date"]')).toHaveAccessibleName(/^Thursday 24 December, today/);

  await show(page, "Week");
  await expect(page.locator(".now")).toHaveCount(1);
  await expect.poll(async () => (await views(page)).at(-1)?.days).toBe(7);
  const week = await asked();
  await page.clock.runFor(60_000);
  await expect.poll(asked).toBe(week + 1);
  await page.evaluate(() => Object.defineProperty(document, "hidden", { configurable: true, get: () => true }));
  await page.clock.runFor(300_000);
  expect(await asked()).toBe(week + 1);
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect.poll(asked).toBe(week + 2);
});

test("events that can't be read are said, not shown as none", async ({ page }) => {
  const err = "Calendar couldn't read your events: input/output error. Close Calendar and open it again.";
  await mountApp(page, "calendar", { replies: { ...REPLIES, calendar_view: { err } } });
  await expect(alert(page)).toHaveText(err);
  await expect(page.getByRole("grid")).toHaveCount(0);
});

test("on a 12-hour clock", async ({ page }) => {
  await open(page, { calendar_view: { ...VIEW, h12: true } });
  await show(page, "Week");
  await expect(page.locator(".hours")).toContainText("7 AM");
  await button(page, "New event").click();
  await expect(field(page, "Starts at")).toHaveValue("3:00 PM");
  await field(page, "Starts at").fill("4");
  await field(page, "Starts at").blur();
  await expect(field(page, "Starts at")).toHaveValue("4:00 PM");
  await expect(field(page, "Ends at")).toHaveValue("5:00 PM");
});

/** What is out of the window or wider than its box; what a line has no room for on purpose ends in "…". */
const cutOff = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("main *:not(svg, svg *, option, .sr, .chip, .chip *, .more, .block, .block *)")].flatMap((el) => {
      const { left, right, width } = el.getBoundingClientRect();
      const what = `${el.tagName}.${el.className} "${el.textContent.slice(0, 30)}"`;
      if (width === 0) return [];
      if (left < -0.5 || right > innerWidth + 0.5) return [`${what} is from ${left} to ${right} in ${innerWidth}`];
      return el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0 ? [`${what} needs ${el.scrollWidth}, has ${el.clientWidth}`] : [];
    }),
  );

for (const { how, size, scale } of [
  // WebKit draws the whole page twice as large then, so it has half the room.
  { how: "with text at 200 %, as WebKit zooms it", size: { width: 480, height: 320 }, scale: 1 },
  { how: "with text at 200 %, from the text scale", size: { width: 960, height: 640 }, scale: 2 },
]) {
  test(`nothing is cut off ${how}`, async ({ page }) => {
    await open(page, { calendar_view: { ...VIEW, h12: true }, calendar_opened: REPLIES.calendar_import });
    await page.setViewportSize(size);
    await page.evaluate((s) => document.documentElement.style.setProperty("--text-scale", String(s)), scale);
    expect(await cutOff(page)).toEqual([]);
    await button(page, "Add").click();
    expect(await cutOff(page)).toEqual([]);
    await button(page, "Undo").click();
    await show(page, "Week");
    expect(await cutOff(page)).toEqual([]);
    await show(page, "Month");
    await button(page, "Today").click();
    await page.getByRole("listitem").last().getByRole("button").click();
    await button(page, "Change").click();
    expect(await cutOff(page)).toEqual([]);
    await button(page, "Every one").click();
    await button(page, /^Starts on/).click();
    await expect(page.getByRole("group", { name: "Starts on: choose a day" })).toBeInViewport();
    expect(await cutOff(page)).toEqual([]);
  });
}

// ---- the plain functions

test("days, months and what they are called", () => {
  expect([shown("month", "2027-02-10").length, shown("month", "2026-08-01").length]).toEqual([28, 42]);
  expect([addMonths("2027-01-31", 1), addMonths("2028-02-29", -12), addMonths("2026-12-05", 1)]).toEqual(["2027-02-28", "2027-02-28", "2027-01-05"]);
  expect(["2026-12-23", "2026-12-01", "2026-12-31"].map((d) => title("week", d))).toEqual([
    "21 to 27 December 2026",
    "30 November to 6 December 2026",
    "28 December 2026 to 3 January 2027",
  ]);
  const key = (key: string, more = {}) => ({ key, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, ...more }) as KeyboardEvent;
  expect(moved(key("PageUp"), "week", "2026-12-23")).toBe("2026-12-16");
  expect(moved(key("ArrowLeft", { ctrlKey: true }), "month", "2026-12-23")).toBe(null);
  expect([0, 10, 60, 120, 1440, 20160, 90].map((m) => reminderText(m, false, false))).toEqual([
    "When it starts",
    "10 minutes before",
    "1 hour before",
    "2 hours before",
    "1 day before",
    "2 weeks before",
    "90 minutes before",
  ]);
  expect([0, 360, 2340].map((m) => reminderText(m, true, true))).toEqual(["That day at 12:00 AM", "The day before at 6:00 PM", "2 days before at 9:00 AM"]);
});

test("events that overlap are side by side", () => {
  const D = "2026-12-23";
  const late: CalendarItem = { ...timed("late", "2026-12-22", 1380, 60), last: D };
  const lanes = (events: CalendarItem[]) => placed(events, D).map((p) => [p.event.title, p.from, p.to, p.lane, p.lanes]);
  expect(lanes([late, timed("a", D, 540, 660), timed("b", D, 600, 720), timed("c", D, 660, 700), timed("d", D, 720, 720), timed("e", D, 1435, 1440)])).toEqual([
    ["late", 0, 60, 0, 1],
    ["a", 540, 660, 0, 2],
    ["b", 600, 720, 1, 2],
    ["c", 660, 700, 0, 2],
    ["d", 720, 750, 0, 1],
    ["e", 1410, 1440, 0, 1],
  ]);
});
