import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import type { LockAuthState } from "../src/gen/LockAuthState";
import type { MissedView } from "../src/gen/MissedView";
import type { RingView } from "../src/gen/RingView";
import { calls, clearCalls, emit, mount, stopClock } from "./harness";

const UPDATES = "3 updates installed. Nothing needs a restart.";
const AFTER_UNLOCK = "I can do that after you unlock.";

function view(over: Partial<Extract<Event, { event: "lock_view" }>["data"]> = {}): Event {
  return {
    event: "lock_view",
    data: { time: "10:42", date: "Friday 27 November", cards: [], held: null, ...over },
  };
}

const WITH_CARDS: Event = view({
  cards: [{ kind: "updates", text: UPDATES }],
  held: "2 notifications are waiting.",
});

function auth(state: LockAuthState): Event {
  return { event: "lock_auth", data: { state } };
}

async function open(page: Page, ...events: Event[]) {
  await mount(page, "lock", events);
}

const ask = (page: Page) => page.getByRole("textbox", { name: "Ask without unlocking" });
const section = (page: Page) => page.locator('[data-part="slept"]');
const reply = (page: Page) => page.locator('[data-part="reply"]');

test("shows updates card text", async ({ page }) => {
  await open(page, WITH_CARDS);
  await expect(section(page)).toBeVisible();
  await expect(section(page).getByText("While you slept")).toBeVisible();
  await expect(section(page).locator('[data-part="slept-card"]')).toHaveText(UPDATES);
  await expect(page.locator('[data-part="date"]')).toHaveText("Friday 27 November");
  await expect(page.locator('[data-part="time"]')).toHaveText("10:42");
});

test("no cards hides the section", async ({ page }) => {
  await open(page, view());
  await expect(section(page)).toHaveCount(0);
  await expect(page.getByText("While you slept")).toHaveCount(0);
  // Cards arriving later show it, and going again hides it.
  await emit(page, WITH_CARDS);
  await expect(section(page)).toBeVisible();
  await emit(page, view());
  await expect(section(page)).toHaveCount(0);
});

test("held count only no text", async ({ page }) => {
  await open(page, view({ held: "2 notifications are waiting." }));
  const text = await page.locator("body").innerText();
  expect(text).toContain("2 notifications are waiting.");
  // The only notification wording on the page is the count sentence.
  expect(text.match(/notification/gi)).toHaveLength(1);
  // No holder for message text: no notification-like element.
  await expect(page.locator('[data-part="held"]')).toHaveText("2 notifications are waiting.");
  await emit(page, view());
  await expect(page.locator('[data-part="held"]')).toHaveCount(0);
});

test("ask refused shows after unlock words in polite live region", async ({ page }) => {
  await open(page, view());
  const live = reply(page);
  await expect(live).toHaveAttribute("aria-live", "polite");
  // The region is there before anything is said, so a screen reader hears the change.
  await expect(live).toHaveText("");
  await ask(page).fill("free up space");
  await ask(page).press("Enter");
  expect((await calls(page)).filter((c) => c.call === "lock_ask")).toEqual([
    { call: "lock_ask", args: { text: "free up space" } },
  ]);
  await expect(ask(page)).toHaveValue("");
  await emit(page, { event: "lock_reply", data: { kind: "working" } });
  await expect(live).toHaveText("Working…");
  await emit(page, { event: "lock_reply", data: { kind: "refused", message: AFTER_UNLOCK } });
  await expect(live).toHaveText(AFTER_UNLOCK);
  await emit(page, { event: "lock_reply", data: { kind: "done", message: "Playing." } });
  await expect(live).toHaveText("Playing.");
  // An empty ask sends nothing.
  await clearCalls(page);
  await ask(page).press("Enter");
  expect((await calls(page)).filter((c) => c.call === "lock_ask")).toEqual([]);
});

test("wrong password state shows words and does not move layout", async ({ page }) => {
  await open(page, WITH_CARDS);
  const parts = ['[data-part="password-slot"]', '[data-part="ask-box"]', '[data-part="time"]', '[data-part="slept"]'];
  const boxes = () =>
    Promise.all(parts.map((p) => page.locator(p).boundingBox()));
  const before = await boxes();
  await emit(page, auth({ kind: "wrong", attempts: 1 }));
  await expect(page.getByText("That password didn't work. Try again.")).toBeVisible();
  expect(await boxes()).toEqual(before);
  await emit(page, auth({ kind: "idle" }));
  await expect(page.getByText("That password didn't work. Try again.")).toHaveCount(0);
  expect(await boxes()).toEqual(before);
  for (const [state, words] of [
    [{ kind: "too_many_tries" }, "Too many tries. Wait a few minutes and try again."],
    [{ kind: "unavailable" }, "Plutos can't check passwords right now."],
  ] as const) {
    await emit(page, auth(state));
    await expect(page.getByText(words)).toBeVisible();
    expect(await boxes()).toEqual(before);
  }
});

test("caps lock warning", async ({ page }) => {
  await open(page, view());
  const caps = page.locator('[data-part="caps"]');
  await expect(caps).toHaveText("");
  await emit(page, { event: "lock_caps", data: { on: true } });
  await expect(caps).toHaveText("Caps Lock is on.");
  await emit(page, { event: "lock_caps", data: { on: false } });
  await expect(caps).toHaveText("");
});

test("tab from ask calls lock focus password", async ({ page }) => {
  await open(page, view());
  await ask(page).focus();
  await clearCalls(page);
  await page.keyboard.press("Tab");
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === "lock_focus_password").length).toBe(1);
  await ask(page).focus();
  await page.keyboard.press("Shift+Tab");
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === "lock_focus_password").length).toBe(2);
});

test("password slot is asked for above the ask box", async ({ page }) => {
  await open(page, view());
  await expect
    .poll(async () => (await calls(page)).some((c) => c.call === "surface_set_native_slot"))
    .toBe(true);
  const slot = (await calls(page)).filter((c) => c.call === "surface_set_native_slot").at(-1);
  const box = await page.locator('[data-part="password-slot"]').boundingBox();
  const askBox = await page.locator('[data-part="ask-box"]').boundingBox();
  expect(box).not.toBeNull();
  expect(box!.width).toBe(440);
  expect(box!.y + box!.height).toBeLessThanOrEqual(askBox!.y);
  expect(slot).toEqual({
    call: "surface_set_native_slot",
    args: { slot: "password", rect: { x: Math.round(box!.x), y: Math.round(box!.y), width: 440, height: Math.round(box!.height) } },
  });
});

test("the status line and the microphone say what is true", async ({ page }) => {
  await open(page, view());
  await expect(page.locator('[data-part="status"]')).toHaveText(
    "Locked: you can ask for music, alarms and timers here. Weather is coming.",
  );
  await expect(ask(page)).toHaveAttribute("placeholder", "Ask without unlocking: “pause the music”");
  const mic = page.getByRole("button", { name: "Voice is coming soon" });
  await expect(mic).toHaveAttribute("aria-disabled", "true");
  await clearCalls(page);
  await mic.click({ force: true });
  expect((await calls(page)).filter((c) => c.call === "lock_ask")).toEqual([]);
  // Nothing on the page says the cloud or a camera exists.
  const text = await page.locator("body").innerText();
  expect(text).not.toMatch(/cloud|camera/i);
});

test("markup in text stays text", async ({ page }) => {
  const evil = '<img src=x onerror="window.__pwned=1"><b>bold</b>';
  await open(
    page,
    view({ cards: [{ kind: "updates", text: evil }], held: evil, time: evil, date: evil }),
  );
  await emit(page, { event: "lock_reply", data: { kind: "done", message: evil } });
  await expect(reply(page)).toHaveText(evil);
  await expect(section(page).locator('[data-part="slept-card"]')).toHaveText(evil);
  expect(await page.locator("main img, main b").count()).toBe(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test("the page has no password input", async ({ page }) => {
  await open(page, WITH_CARDS);
  expect(await page.locator("input[type=password]").count()).toBe(0);
});

test("lock idle golden", async ({ page }) => {
  await open(page, view());
  await expect(page).toHaveScreenshot("lock-idle.png");
});

test("lock with cards golden", async ({ page }) => {
  await open(page, WITH_CARDS);
  await expect(page).toHaveScreenshot("lock-with-cards.png");
});

test("lock wrong golden", async ({ page }) => {
  await open(page, WITH_CARDS);
  await emit(page, auth({ kind: "wrong", attempts: 1 }), { event: "lock_caps", data: { on: true } });
  await expect(page).toHaveScreenshot("lock-wrong.png");
});

async function serious(page: Page) {
  const result = await new AxeBuilder({ page }).analyze();
  const bad = result.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
  return bad.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

test("axe finds no serious or critical violations", async ({ page }) => {
  await open(page, WITH_CARDS);
  await emit(page, auth({ kind: "wrong", attempts: 1 }), { event: "lock_reply", data: { kind: "refused", message: AFTER_UNLOCK } });
  expect(await serious(page)).toEqual([]);
});

// Something rings, or was missed.

const ringing = (rings: RingView[], missed: MissedView[] = []): Event => ({
  event: "ringing",
  data: { rings, missed },
});
const ALARM: RingView = { id: 3, kind: "alarm", time: "7:00", label: "Alarm", name: null };
const TIMER: RingView = { id: 5, kind: "timer", time: "7:01", label: "10 minute timer", name: null };
const SLEPT: MissedView = { id: 8, text: "Your 7:00 alarm didn't ring. The computer was asleep or off." };
const MISSED: MissedView = { id: 9, text: "You missed the 8:30 alarm." };

const part = (page: Page, name: string) => page.locator(`[data-part="${name}"]`);
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
/** Waits until the buttons about what rings count. */
async function armed(page: Page) {
  await expect(page.locator('[data-part="ring"] button[aria-disabled], [data-part="missed"] button[aria-disabled]')).toHaveCount(0);
}
const answers = async (page: Page) => (await calls(page)).filter((c) => c.call.startsWith("ringer_"));
const toPassword = async (page: Page) => (await calls(page)).filter((c) => c.call === "lock_focus_password").length;

test("an alarm turns the screen blue, with Stop and Snooze above the password", async ({ page }) => {
  await open(page, WITH_CARDS);
  const ground = () => page.locator("main").evaluate((m) => getComputedStyle(m).backgroundColor);
  // --ground (#0E1116), and --brand while it rings.
  expect(await ground()).toBe("rgb(14, 17, 22)");
  await emit(page, ringing([ALARM]));
  expect(await ground()).toBe("rgb(31, 79, 196)");
  await expect(part(page, "time")).toHaveText("10:42");
  await expect(part(page, "date")).toHaveText("Friday 27 November");
  const [time, stop, later, password] = await Promise.all(
    [part(page, "time"), button(page, "Stop"), button(page, "Snooze 10 minutes"), part(page, "password-slot")].map((l) => l.boundingBox()),
  );
  expect(stop!.y).toBeGreaterThanOrEqual(time!.y + time!.height);
  expect(later!.y).toBeGreaterThanOrEqual(stop!.y + stop!.height);
  expect(password!.y).toBeGreaterThanOrEqual(later!.y + later!.height);
  expect([stop!.width, stop!.height, later!.width, later!.height, password!.width]).toEqual([320, 50, 320, 50, 320]);
  await armed(page);
  await button(page, "Snooze 10 minutes").click();
  await button(page, "Stop").click();
  expect(await answers(page)).toEqual([
    { call: "ringer_answer", args: { id: 3, answer: "snooze" } },
    { call: "ringer_answer", args: { id: 3, answer: "stop" } },
  ]);
  // Answered: all is as it was.
  await emit(page, ringing([]));
  expect(await ground()).toBe("rgb(14, 17, 22)");
  await expect(button(page, "Stop")).toHaveCount(0);
  await expect(section(page)).toBeVisible();
});

test("a timer says what it is where the date stood", async ({ page }) => {
  await open(page, view(), ringing([TIMER]));
  await expect(part(page, "date")).toHaveText("10 minute timer");
  await expect(button(page, "Snooze 10 minutes")).toHaveCount(0);
  await armed(page);
  await button(page, "Add a minute").click();
  expect(await answers(page)).toEqual([{ call: "ringer_answer", args: { id: 5, answer: "add_minute" } }]);
  await emit(page, ringing([]));
  await expect(part(page, "date")).toHaveText("Friday 27 November");
});

test("a name never shows, even when one comes by mistake", async ({ page }) => {
  await open(page, view(), ringing([{ ...ALARM, name: "Clinic" }, { ...TIMER, name: "Clinic" }]));
  expect(await page.locator("html").evaluate((h) => h.outerHTML)).not.toContain("Clinic");
  await emit(page, ringing([{ ...TIMER, name: "Clinic" }]));
  expect(await page.locator("html").evaluate((h) => h.outerHTML)).not.toContain("Clinic");
});

test("while it rings nothing moves, and what can wait can't be seen or reached", async ({ page }) => {
  await open(page, WITH_CARDS);
  // The time is drawn heavier and the password field narrower, each in the middle of where it was.
  const boxes = () =>
    Promise.all(
      ["password-slot", "time", "date", "ask-box"].map(async (p) => {
        const b = (await part(page, p).boundingBox())!;
        return [p, b.y, b.height, Math.round(b.x + b.width / 2)];
      }),
    );
  const before = await boxes();
  await emit(page, ringing([ALARM]), auth({ kind: "wrong", attempts: 1 }));
  expect(await boxes()).toEqual(before);
  await expect(page.getByText("That password didn't work. Try again.")).toBeVisible();
  for (const p of ["slept", "held", "ask-box", "reply", "status", "brand"]) await expect(part(page, p)).toBeHidden();
  // Tab has two places to go: Stop and Snooze.
  const places = await page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("button, input, a, [tabindex]")]
      .filter((el) => el.tabIndex >= 0 && getComputedStyle(el).visibility === "visible")
      .map((el) => el.textContent),
  );
  expect(places).toEqual(["Stop", "Snooze 10 minutes"]);
  await emit(page, ringing([]), auth({ kind: "idle" }));
  expect(await boxes()).toEqual(before);
  await expect(ask(page)).toBeVisible();
});

test("with keys only: Tab goes from Snooze to the password, and Shift and Tab from Stop", async ({ page }) => {
  await open(page, view(), ringing([ALARM]));
  await armed(page);
  await button(page, "Stop").focus();
  await page.keyboard.press("Tab");
  await expect(button(page, "Snooze 10 minutes")).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Tab");
  expect(await toPassword(page)).toBe(1);
  await button(page, "Stop").focus();
  await page.keyboard.press("Shift+Tab");
  expect(await toPassword(page)).toBe(2);
  // Enter stops it, and the keyboard is back where it was.
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await calls(page)).toEqual([
    { call: "ringer_answer", args: { id: 3, answer: "stop" } },
    { call: "lock_focus_password" },
  ]);
});

test("the keyboard comes from the password to the first thing to press, every time", async ({ page }) => {
  await open(page, view());
  // What the page hears when Tab brings the keyboard here from the host's field, and takes it back.
  const comes = () => page.evaluate(() => window.dispatchEvent(new Event("focus")));
  const goes = () => page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await comes();
  await expect(ask(page)).toBeFocused();
  await goes();
  await expect(page.locator(":focus")).toHaveCount(0);
  await emit(page, ringing([], [MISSED]));
  await comes();
  await expect(button(page, "OK")).toBeFocused();
  await goes();
  await emit(page, ringing([ALARM]));
  await comes();
  await expect(button(page, "Stop")).toBeFocused();
  // Left from Snooze, it doesn't come back there: Tab, then Enter, stops it.
  await page.keyboard.press("Tab");
  await expect(button(page, "Snooze 10 minutes")).toBeFocused();
  await goes();
  await comes();
  await expect(button(page, "Stop")).toBeFocused();
  // What was pressed with the mouse keeps it.
  await button(page, "Snooze 10 minutes").focus();
  await comes();
  await expect(button(page, "Snooze 10 minutes")).toBeFocused();
});

test("the keyboard is never left with something that went", async ({ page }) => {
  await open(page, view());
  // Half way through asking something.
  await ask(page).fill("play some");
  await clearCalls(page);
  await emit(page, ringing([ALARM]));
  expect(await toPassword(page)).toBe(1);
  // Stopped by itself, with the keyboard on Stop.
  await button(page, "Stop").focus();
  await emit(page, ringing([]));
  expect(await toPassword(page)).toBe(2);
  await expect(ask(page)).toHaveValue("play some");
});

test("two at once: one after the other, and a press meant for the first doesn't stop the second", async ({ page }) => {
  await mount(page, "lock", [view()]);
  await stopClock(page);
  await emit(page, ringing([ALARM, TIMER]));
  await expect(button(page, "Stop")).toHaveCount(1);
  // Forced: Playwright itself waits for a button that isn't ready.
  const press = () => button(page, "Stop").click({ force: true });
  await press();
  expect(await answers(page)).toEqual([]);
  await page.clock.runFor(650);
  await press();
  await emit(page, ringing([TIMER]));
  await expect(part(page, "date")).toHaveText("10 minute timer");
  await press();
  expect(await answers(page)).toEqual([{ call: "ringer_answer", args: { id: 3, answer: "stop" } }]);
  await page.clock.runFor(650);
  await press();
  expect((await answers(page)).at(-1)).toEqual({ call: "ringer_answer", args: { id: 5, answer: "stop" } });
});

test("the planet rises for half a minute, and with Reduce motion it is simply there", async ({ page }) => {
  const rises = () =>
    page.locator(".planet g").evaluate((g) => g.getAnimations().map((a) => a.effect!.getTiming().duration));
  await mount(page, "lock", [view(), ringing([ALARM])], { motion: true });
  expect(await rises()).toEqual([30_000]);
  await page.emulateMedia({ reducedMotion: "reduce" });
  expect(await rises()).toEqual([]);
  // It is the wallpaper's planet: low at the right, as large as the screen, whatever its shape.
  const planet = async () => {
    const b = (await page.locator(".planet circle").boundingBox())!;
    return [b.x, b.y, b.width].map(Math.round);
  };
  expect(await planet()).toEqual([500, 340, 1120]);
  await page.setViewportSize({ width: 1920, height: 1080 });
  expect(await planet()).toEqual([667, 393, 1493]);
  // In the wallpaper's blues: the lock screen's own --planet and --planet-heart (lock.css).
  const fills = () =>
    page.locator(".planet").evaluate((s) => ["circle", "path"].map((t) => getComputedStyle(s.querySelector(t)!).fill));
  expect(await fills()).toEqual(["rgb(61, 107, 219)", "rgb(95, 136, 234)"]);
});

test("what was missed is a quiet card on the dark screen, one at a time", async ({ page }) => {
  await open(page, WITH_CARDS);
  const boxes = () => Promise.all(["password-slot", "time", "ask-box"].map((p) => part(page, p).boundingBox()));
  const before = await boxes();
  await emit(page, ringing([], [SLEPT, MISSED]));
  expect(await boxes()).toEqual(before);
  expect(await page.locator("main").evaluate((m) => getComputedStyle(m).backgroundColor)).toBe("rgb(14, 17, 22)");
  const card = part(page, "missed");
  await expect(card.locator("p")).toHaveText("You missed the 8:30 alarm. And 1 more.");
  await expect(section(page)).toBeVisible();
  await expect(ask(page)).toBeVisible();
  await armed(page);
  await button(page, "OK").click();
  expect(await answers(page)).toEqual([{ call: "ringer_dismiss", args: { ids: [9] } }]);
  await emit(page, ringing([], [SLEPT]));
  await expect(card.locator("p")).toHaveText(SLEPT.text);
  // It clears the time above it.
  const [box, time] = [(await card.boundingBox())!, (await part(page, "time").boundingBox())!];
  expect(box.y).toBeGreaterThanOrEqual(time.y + time.height);
  await emit(page, ringing([]));
  await expect(card).toHaveCount(0);
});

test("an answer that doesn't arrive says so", async ({ page }) => {
  const err = "That didn't work. Try again.";
  await mount(page, "lock", [view(), ringing([ALARM])], { replies: { ringer_answer: { err }, ringer_dismiss: { err } } });
  await armed(page);
  await button(page, "Stop").click();
  await expect(part(page, "ring").getByRole("alert")).toHaveText(err);
  await emit(page, ringing([], [MISSED]));
  await armed(page);
  await button(page, "OK").click();
  await expect(part(page, "missed").getByRole("alert")).toHaveText(err);
});

test("a screen reader says what rings, what was missed, and how to answer", async ({ page }) => {
  await open(page, view());
  const alert = page.locator('.sr-only[role="alert"]');
  const status = page.locator('.sr-only[role="status"]');
  await expect(alert).toHaveText("");
  await emit(page, ringing([ALARM], [MISSED]));
  await expect(alert).toHaveText("Alarm, 7:00. Press Tab, then Enter, to stop it.");
  await expect(status).toHaveText("");
  await emit(page, ringing([], [MISSED]));
  await expect(alert).toHaveText("");
  await expect(status).toHaveText("You missed the 8:30 alarm. Press Tab, then Enter, to close this.");
});

test("axe finds nothing while it rings, nor on the quiet card", async ({ page }) => {
  await open(page, WITH_CARDS, ringing([ALARM]), auth({ kind: "wrong", attempts: 1 }), { event: "lock_caps", data: { on: true } });
  await armed(page);
  expect(await serious(page)).toEqual([]);
  await emit(page, ringing([], [SLEPT, MISSED]));
  await armed(page);
  expect(await serious(page)).toEqual([]);
});

test("lock ringing golden", async ({ page }) => {
  await open(page, WITH_CARDS, ringing([ALARM]));
  await armed(page);
  await expect(page).toHaveScreenshot("lock-ringing.png");
  await emit(page, ringing([], [SLEPT]));
  await armed(page);
  await expect(page).toHaveScreenshot("lock-missed.png");
});
