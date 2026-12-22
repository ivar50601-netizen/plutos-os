// What rings: a white bar at the top of the main
// screen. More than one thing makes it a card with a row for each alarm and timer, and one for those
// that were missed.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import type { MissedView } from "../src/gen/MissedView";
import type { Rect } from "../src/gen/Rect";
import type { RingView } from "../src/gen/RingView";
import { calls, emit, mount, rawCalls, stopClock } from "./harness";

const ringing = (rings: RingView[], missed: MissedView[] = []): Event => ({
  event: "ringing",
  data: { rings, missed },
});
const BANK: RingView = { id: 3, kind: "alarm", time: "13:45", label: "Alarm", name: "Call the bank" };
const ALARM: RingView = { id: 4, kind: "alarm", time: "7:00", label: "Alarm", name: null };
const RICE: RingView = { id: 5, kind: "timer", time: "13:44", label: "10 minute timer", name: "Rice" };
const TIMER: RingView = { id: 6, kind: "timer", time: "13:44", label: "10 minute timer", name: null };
const SLEPT: MissedView = { id: 8, text: "Your 7:00 alarm didn't ring. The computer was asleep or off." };
const MISSED: MissedView = { id: 9, text: "You missed the 8:30 alarm." };

const card = (page: Page) => page.getByRole("region", { name: "Alarms and timers" });
const rows = (page: Page) => card(page).locator(".rings > li");
const button = (page: Page, name: string) => card(page).getByRole("button", { name, exact: true });
const a11y = (high_contrast: boolean, text_scale: number): Event => ({
  event: "a11y",
  data: { high_contrast, reduce_motion: false, text_scale },
});

async function open(page: Page, ...events: Event[]) {
  await mount(page, "ringing", events);
  await expect(card(page)).toBeVisible();
}

/** Waits until the buttons count. */
async function armed(page: Page) {
  await expect(card(page).locator("button[aria-disabled]")).toHaveCount(0);
}

/** What the page answered, without where it is and how tall. */
async function answers(page: Page) {
  return (await calls(page)).filter((c) => c.call.startsWith("ringer_") || c.call === "surface_release_keyboard");
}

/** What sticks out of the card, or is cut off in it. */
const cutOff = (page: Page) =>
  card(page).evaluate((c) => {
    const box = c.getBoundingClientRect();
    return Array.from(c.querySelectorAll("*"))
      .filter((el) => el.getClientRects().length > 0)
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.left < box.left || r.right > box.right || el.scrollWidth > el.clientWidth + 1;
      })
      .map((el) => `${el.tagName} ${el.className} ${el.scrollWidth} in ${el.clientWidth}`);
  });

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

test("an alarm has its name, its time, Snooze and Stop", async ({ page }) => {
  await open(page, ringing([BANK]));
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page).locator(".what")).toHaveText("Call the bank 13:45");
  await armed(page);
  await button(page, "Snooze 10 minutes").click();
  await button(page, "Stop").click();
  expect(await answers(page)).toEqual([
    { call: "ringer_answer", args: { id: 3, answer: "snooze" } },
    { call: "ringer_answer", args: { id: 3, answer: "stop" } },
  ]);
});

test("a timer has Add a minute in place of Snooze", async ({ page }) => {
  await open(page, ringing([RICE]));
  await expect(rows(page).locator(".what")).toHaveText("Rice 13:44");
  await expect(button(page, "Snooze 10 minutes")).toHaveCount(0);
  await armed(page);
  await button(page, "Add a minute").click();
  expect(await answers(page)).toEqual([{ call: "ringer_answer", args: { id: 5, answer: "add_minute" } }]);
});

test("without a name it says what it is", async ({ page }) => {
  await open(page, ringing([ALARM, TIMER]));
  await expect(rows(page).locator(".what")).toHaveText(["Alarm 7:00", "10 minute timer 13:44"]);
});

test("one thing alone is a bar with Clock's icon, more are a card with rows", async ({ page }) => {
  const looks = () =>
    card(page).evaluate((c: HTMLElement) => [
      c.offsetTop,
      c.offsetHeight,
      getComputedStyle(c).borderTopLeftRadius,
      c.querySelectorAll("svg").length,
    ]);
  await open(page, ringing([BANK]));
  expect(await looks()).toEqual([44, 52, "26px", 1]);
  await emit(page, ringing([], [MISSED]));
  expect(await looks()).toEqual([44, 52, "26px", 1]);
  await emit(page, ringing([BANK, RICE], [MISSED]));
  expect(await looks()).toEqual([44, 190, "18px", 0]);
  expect(await card(page).evaluate((c: HTMLElement) => c.offsetWidth)).toBe(520);
  // In the middle, all three.
  const box = (await card(page).boundingBox())!;
  expect(box.x + box.width / 2).toBeCloseTo(720, 0);
});

test("two at once are two rows, and only the first Stop is blue", async ({ page }) => {
  await open(page, ringing([BANK, RICE]));
  await expect(rows(page)).toHaveCount(2);
  await expect(card(page).locator(".btn.go")).toHaveCount(1);
  await expect(rows(page).nth(0).locator(".btn.go")).toHaveText("Stop");
  // Each button says which one it is for.
  await expect(rows(page).nth(1).getByRole("button", { name: "Stop" })).toHaveAccessibleDescription("Rice 13:44");
  await armed(page);
  await rows(page).nth(1).getByRole("button", { name: "Stop" }).click();
  expect(await answers(page)).toEqual([{ call: "ringer_answer", args: { id: 5, answer: "stop" } }]);
  // The rest goes on, and its Stop is blue now.
  await emit(page, ringing([RICE]));
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page).nth(0).locator(".btn.go")).toHaveText("Stop");
});

test("what was missed stays until OK, which takes away what it showed", async ({ page }) => {
  await open(page, ringing([], [SLEPT, MISSED]));
  await expect(card(page).locator(".missed li")).toHaveText([SLEPT.text, MISSED.text]);
  await expect(card(page).getByRole("button")).toHaveText(["OK"]);
  await armed(page);
  await button(page, "OK").click();
  expect(await answers(page)).toEqual([{ call: "ringer_dismiss", args: { ids: [8, 9] } }]);
});

test("a click meant for what was there before doesn't stop an alarm", async ({ page }) => {
  await mount(page, "ringing");
  await stopClock(page);
  await emit(page, ringing([RICE]));
  // Forced: Playwright itself waits for a button that isn't ready.
  const press = () => rows(page).nth(0).getByRole("button", { name: "Stop" }).click({ force: true });
  await press();
  await page.clock.runFor(590);
  await press();
  expect(await answers(page)).toEqual([]);
  await page.clock.runFor(60);
  await armed(page);
  // An alarm comes and takes the first row, under the pointer.
  await emit(page, ringing([BANK, RICE]));
  await press();
  expect(await answers(page)).toEqual([]);
  await page.clock.runFor(650);
  await press();
  expect(await answers(page)).toEqual([{ call: "ringer_answer", args: { id: 3, answer: "stop" } }]);
});

test("it takes no focus; Super+P puts it on Stop, and Esc gives it back", async ({ page }) => {
  await open(page, ringing([BANK]));
  await armed(page);
  await expect(page.locator(":focus")).toHaveCount(0);
  await emit(page, { event: "keyboard_focus" });
  await expect(button(page, "Stop")).toBeFocused();
  await page.keyboard.press("Escape");
  expect(await answers(page)).toEqual([{ call: "surface_release_keyboard" }]);
  await expect(page.locator(":focus")).toHaveCount(0);
  // The host can take it back by itself.
  await emit(page, { event: "keyboard_focus" });
  await expect(button(page, "Stop")).toBeFocused();
  await emit(page, { event: "keyboard_released" });
  await expect(page.locator(":focus")).toHaveCount(0);
});

test("with keys only: Stop, then the next one, then OK", async ({ page }) => {
  await open(page, ringing([BANK, RICE], [MISSED]));
  await armed(page);
  await emit(page, { event: "keyboard_focus" });
  await page.keyboard.press("Enter");
  await emit(page, ringing([RICE], [MISSED]));
  await expect(button(page, "Stop")).toBeFocused();
  // Enter held down doesn't stop the next one too.
  await page.keyboard.press("Enter");
  await expect(card(page).locator("button[aria-disabled]")).toHaveCount(0);
  await page.keyboard.press("Enter");
  await emit(page, ringing([], [MISSED]));
  await expect(button(page, "OK")).toBeFocused();
  await expect(card(page).locator("button[aria-disabled]")).toHaveCount(0);
  await page.keyboard.press("Enter");
  expect(await answers(page)).toEqual([
    { call: "ringer_answer", args: { id: 3, answer: "stop" } },
    { call: "ringer_answer", args: { id: 5, answer: "stop" } },
    { call: "ringer_dismiss", args: { ids: [9] } },
  ]);
});

test("a screen reader says what rings, and how to answer", async ({ page }) => {
  await mount(page, "ringing");
  const alert = page.locator('.sr-only[role="alert"]');
  const status = page.locator('.sr-only[role="status"]');
  await expect(alert).toHaveText("");
  await emit(page, ringing([BANK, TIMER]));
  await expect(alert).toHaveText("Alarm, 13:45, Call the bank. 10 minute timer, 13:44. Press Super and P to answer.");
  await expect(status).toHaveText("");
  await emit(page, ringing([], [MISSED]));
  await expect(alert).toHaveText("");
  await expect(status).toHaveText("You missed the 8:30 alarm. Press Super and P, then Enter, to close this.");
  // With both, Enter would be Stop.
  await emit(page, ringing([BANK], [MISSED]));
  await expect(status).toHaveText("You missed the 8:30 alarm.");
});

test("a name is text, however odd, and a long one is all there", async ({ page }) => {
  const odd = '<img src=x onerror="alert(1)"><b>Yoga</b> ' + "x".repeat(18);
  await open(page, ringing([{ ...BANK, name: odd }]));
  await expect(rows(page).locator(".name")).toHaveText(odd);
  await expect(card(page).locator("img, b")).toHaveCount(0);
  for (const name of ["w".repeat(60), "Call the bank about the card that was lost on the way home"]) {
    await emit(page, ringing([{ ...BANK, name }]));
    expect(await cutOff(page)).toEqual([]);
    await emit(page, ringing([{ ...BANK, name }, RICE]));
    expect(await cutOff(page)).toEqual([]);
  }
});

test("with the largest text everything is still there", async ({ page }) => {
  await open(page, ringing([BANK]), a11y(false, 3));
  expect(await cutOff(page)).toEqual([]);
  await emit(page, ringing([BANK, RICE], [SLEPT]));
  expect(await cutOff(page)).toEqual([]);
});

test("in high contrast a button under the pointer can be read", async ({ page }) => {
  await open(page, ringing([BANK, RICE], [MISSED]), a11y(true, 1));
  const contrast = (el: Element) => {
    const light = (colour: string) => {
      const [r, g, b] = colour.match(/[\d.]+/g)!.map((v) => {
        const c = Number(v) / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b! + 0.05;
    };
    const style = getComputedStyle(el);
    const behind = style.backgroundColor === "rgba(0, 0, 0, 0)" ? "rgb(255, 255, 255)" : style.backgroundColor;
    const [a, b] = [light(style.color), light(behind)];
    return Math.max(a, b) / Math.min(a, b);
  };
  for (const b of await card(page).getByRole("button").all()) {
    await b.hover();
    await b.evaluate((el) => Promise.all(el.getAnimations().map((a) => a.finished)).then(() => undefined));
    expect(await b.evaluate(contrast), (await b.textContent())!).toBeGreaterThan(7);
  }
});

// The card keeps its own --edge (ringing.css), so high contrast sets it on the card too.
test("the card's edge is pale, and ink in high contrast", async ({ page }) => {
  const edge = () => card(page).evaluate((c) => getComputedStyle(c).borderTopColor);
  await open(page, ringing([BANK, RICE]));
  expect(await edge()).toBe("rgb(217, 222, 232)");
  await emit(page, a11y(true, 1));
  await expect.poll(edge).toBe("rgb(18, 21, 28)");
});

test("only the card takes clicks, the host knows its height, and the assistant can't touch it", async ({ page }) => {
  await mount(page, "ringing");
  expect((await rawCalls(page)).find((c) => c.call === "surface_set_input_rects")).toEqual({
    call: "surface_set_input_rects",
    args: { rects: [] },
  });
  await emit(page, ringing([BANK]));
  const box = (await card(page).boundingBox())!;
  const last = async (name: string) => (await rawCalls(page)).filter((c) => c.call === name).at(-1);
  // It is as wide as its words, so its sides are between two pixels.
  const fits = async (name: string) => {
    const [r] = ((await last(name)) as { args: { rects: Rect[] } }).args.rects;
    return r && [r.y, r.height, Math.abs(r.x - box.x) <= 1, Math.abs(r.x + r.width - box.x - box.width) <= 1];
  };
  await expect.poll(() => fits("surface_set_input_rects")).toEqual([44, 52, true, true]);
  await expect.poll(() => fits("surface_set_protected_rects")).toEqual([44, 52, true, true]);
  expect(await last("surface_request_height")).toEqual({
    call: "surface_request_height",
    args: { px: 44 + 52 + 94 },
  });
});

test("when nothing is left the card stays as it was while its window goes", async ({ page }) => {
  await open(page, ringing([BANK]));
  await emit(page, ringing([]));
  await expect(rows(page).locator(".what")).toHaveText("Call the bank 13:45");
});

test("when an answer doesn't arrive it says so, and can be tried again", async ({ page }) => {
  await mount(page, "ringing", [ringing([BANK])], {
    replies: { ringer_answer: { err: "That didn't work. Try again." } },
  });
  await armed(page);
  await button(page, "Stop").click();
  await expect(card(page).getByRole("alert")).toHaveText("That didn't work. Try again.");
  await button(page, "Stop").click();
  expect(await answers(page)).toHaveLength(2);
});

test("axe", async ({ page }) => {
  await open(page, ringing([BANK, RICE], [MISSED]));
  expect(await serious(page)).toEqual([]);
});

test("nothing cuts the card's shadow off", async ({ page }) => {
  await open(page, ringing([BANK]));
  expect(await page.evaluate(() => document.body.getBoundingClientRect().bottom - innerHeight)).toBe(0);
});

test("golden ringing", async ({ page }) => {
  await open(page, ringing([BANK]));
  await armed(page);
  await expect(page).toHaveScreenshot("ringing.png", { clip: { x: 360, y: 0, width: 720, height: 220 } });
  await emit(page, ringing([BANK, RICE], [SLEPT]));
  await armed(page);
  await expect(page).toHaveScreenshot("ringing-all.png", { clip: { x: 360, y: 0, width: 720, height: 340 } });
  await emit(page, ringing([], [SLEPT]));
  await armed(page);
  await expect(page).toHaveScreenshot("ringing-missed.png", { clip: { x: 360, y: 0, width: 720, height: 220 } });
});
