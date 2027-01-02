import { readFileSync } from "node:fs";
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { CannedAsk } from "../src/gen/CannedAsk";
import type { Event } from "../src/gen/Event";
import type { IndicatorKind } from "../src/gen/IndicatorKind";
import { calls, clearCalls, emit, mount, stopClock } from "./harness";

const ID = "6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c4d";
const CHANGE = "0b7a3e21-5c4d-4e6f-9a8b-1c2d3e4f5a6b";

const DOCK: Event = {
  event: "dock",
  data: {
    pinned: [
      {
        desktop_id: "firefox_firefox.desktop",
        name: "Firefox",
        detail: "firefox_firefox · Plutos OS",
        windows: [3],
        active_window: 3,
      },
      { desktop_id: "org.gnome.Nautilus.desktop", name: "Files", detail: null, windows: [], active_window: null },
      { desktop_id: "org.gnome.Ptyxis.desktop", name: "Terminal", detail: null, windows: [], active_window: null },
    ],
    running: [
      {
        desktop_id: "org.gnome.TextEditor.desktop",
        name: "Text Editor",
        detail: "org.gnome.TextEditor · notes.txt",
        windows: [5, 8],
        active_window: null,
      },
    ],
  },
};

const APPROVAL: Event = {
  event: "agent_card",
  data: {
    kind: "needs_approval",
    id: ID,
    summary: "I'll free up 22 GB. This is exactly what goes.",
    details: [
      "Old installers in Downloads (14 files), 11.8 GB",
      "Browser cache, 6.1 GB",
      "Leftovers from old updates, 3.4 GB",
      "Empty the bin, 0.9 GB",
    ],
    not_run: ["Move old photos to the external drive"],
    approve_label: "Free up 22 GB",
    place: "device",
  },
};

const DONE: Event = {
  event: "agent_card",
  data: { kind: "done", message: "Done. 22 GB is free.", place: "device", change_id: CHANGE },
};

const LABELS: Record<IndicatorKind, string> = {
  device: "AI on device",
  device_and_cloud: "AI: device + cloud",
  working_device: "Working on this device",
  using_cloud: "Using the cloud",
  thinking: "Thinking…",
  off: "Assistant off",
};

function indicator(kind: IndicatorKind): Event {
  return { event: "indicator", data: { state: { kind, label: LABELS[kind] } } };
}

async function open(page: Page, events: Event[] = [], replies = {}) {
  await mount(page, "dock", [DOCK, indicator("device"), ...events], { replies });
}

const askBar = (page: Page) => page.getByRole("textbox", { name: "Ask the computer" });
const card = (page: Page) => page.locator('[data-part="card"]');
const approve = (page: Page) => page.getByRole("button", { name: "Free up 22 GB" });
/** A new card's buttons wait a moment before they take a click. */
const ready = (page: Page) => expect(card(page)).toHaveAttribute("data-armed", "true");
const pushed = (e: Event): Event => ({ event: "agent_card_pushed", data: (e as { data: never }).data });

async function named(page: Page, call: string) {
  return (await calls(page)).filter((c) => c.call === call);
}

test("approve_double_click_sends_one_request", async ({ page }) => {
  await open(page, [APPROVAL], { agent_approve: { delayMs: 400, ok: DONE.data } });
  await ready(page);
  await approve(page).dblclick();
  await approve(page).click({ force: true });
  // Not now while the approve is out is the same question: nothing more.
  await page.getByRole("button", { name: "Not now" }).click({ force: true });
  await page.waitForTimeout(600);
  expect(await named(page, "agent_approve")).toEqual([{ call: "agent_approve", args: { id: ID } }]);
  expect(await named(page, "agent_decline")).toEqual([]);
  await expect(card(page)).toContainText("Done. 22 GB is free.");

  // Enter pressed twice on the approve button: one request.
  const second = { ...APPROVAL, data: { ...APPROVAL.data, id: CHANGE } } as Event;
  await emit(page, second);
  await ready(page);
  await clearCalls(page);
  await approve(page).focus();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(600);
  expect(await named(page, "agent_approve")).toEqual([{ call: "agent_approve", args: { id: CHANGE } }]);
});

test("approve after the request expired gives plain words, once", async ({ page }) => {
  const expired = "That request ran out of time, so nothing was changed. Please ask again.";
  await open(page, [APPROVAL], { agent_approve: { delayMs: 100, ok: { kind: "error", message: expired } } });
  await ready(page);
  await approve(page).click();
  // The host answers the approve with agentd's card for the stale approval.
  await expect(card(page)).toContainText(expired);
  expect(await named(page, "agent_approve")).toHaveLength(1);
  // That error is about the approval, not the user's ask: no Try again,
  // which would send the ask again.
  await expect(card(page).getByRole("button", { name: "Try again" })).toHaveCount(0);
  // A card answered already, shown again: said in words, nothing sent.
  await emit(page, APPROVAL);
  await ready(page);
  await approve(page).click();
  await expect(card(page)).toContainText("You already answered this.");
  expect(await named(page, "agent_approve")).toHaveLength(1);
});

test("undo hidden without change_id", async ({ page }) => {
  await open(page, [{ event: "agent_card", data: { kind: "done", message: "Paused.", place: "device", change_id: null } }]);
  await expect(card(page)).toContainText("Paused.");
  await expect(card(page).getByRole("button", { name: "Undo" })).toHaveCount(0);
  await expect(card(page).getByRole("button", { name: "Close" })).toBeVisible();
});

test("undo sends its own change_id", async ({ page }) => {
  await open(page, [DONE], {
    agent_undo: {
      delayMs: 300,
      ok: { kind: "done", message: "Put back: Free up 22 GB", place: null, change_id: null },
    },
  });
  await expect(card(page)).toContainText("on this device");
  await ready(page);
  const undo = card(page).getByRole("button", { name: "Undo" });
  await undo.dblclick();
  await page.waitForTimeout(500);
  expect(await named(page, "agent_undo")).toEqual([{ call: "agent_undo", args: { change_id: CHANGE } }]);
  // Put back: agentd's own words (the undo's answer), no Undo of the undo.
  await expect(card(page)).toContainText("Put back");
  await expect(card(page).getByRole("button", { name: "Undo" })).toHaveCount(0);
});

test('approval shows exact details and label "Free up 22 GB"', async ({ page }) => {
  await open(page, [APPROVAL]);
  const data = APPROVAL.data as { details: string[]; not_run: string[] };
  await expect(card(page).locator('[data-part="details"] li')).toHaveText(data.details);
  await expect(card(page).locator('[data-part="not-run"] li')).toHaveText(data.not_run);
  await expect(card(page)).toContainText("Not run yet");
  await expect(approve(page)).toBeVisible();
  await expect(card(page)).toContainText("on this device");
  // No picture: no box for one.
  await expect(card(page).locator('[data-part="shot"]')).toHaveCount(0);
  // No "always allow" anywhere.
  await expect(page.getByText(/always/i)).toHaveCount(0);
  await ready(page);
  await page.getByRole("button", { name: "Not now" }).click();
  expect(await named(page, "agent_decline")).toEqual([{ call: "agent_decline", args: { id: ID } }]);
  expect(await named(page, "agent_approve")).toEqual([]);
});

/** A 3 by 2 PNG: red in its first column, blue in the rest. */
const SHOT = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8AAQhCMzAEAk4YL9RtJXg0AAAAASUVORK5CYII=";

test("a risky screen step's card shows what it would press, from its own bytes", async ({ page }) => {
  await open(page, [
    pushed({
      event: "agent_card",
      data: { ...APPROVAL.data, summary: 'Send now on "Save"', details: [], not_run: [], picture: SHOT },
    } as Event),
  ]);
  const shot = card(page).locator('[data-part="shot"]');
  await expect(shot).toBeVisible();
  await expect(shot).toContainText("On your screen when I asked");
  const canvas = shot.getByRole("img", { name: "The button, as on your screen when I asked" });
  await expect(canvas).toHaveAttribute("data-drawn", "true");
  const px = await canvas.evaluate((c: HTMLCanvasElement) => {
    const d = c.getContext("2d")?.getImageData(0, 0, c.width, c.height).data ?? new Uint8ClampedArray(8);
    return { w: c.width, h: c.height, first: Array.from(d.slice(0, 4)), second: Array.from(d.slice(4, 8)) };
  });
  expect(px).toEqual({ w: 3, h: 2, first: [255, 0, 0, 255], second: [0, 0, 255, 255] });
  // It loads nothing: no image element, no URL.
  await expect(card(page).locator("img")).toHaveCount(0);
  // The question closed (answered elsewhere, expired, or its session ended): the picture goes.
  await emit(page, { event: "agent_card_closed", data: { id: ID } } as Event);
  await expect(card(page).locator('[data-part="shot"]')).toHaveCount(0);
});

test("approval lists stay text", async ({ page }) => {
  const hostile = '<img src="http://example.invalid/x.png" onerror="window.__pwned=1"><b>bold</b>';
  await open(page, [
    {
      event: "agent_card",
      data: { ...APPROVAL.data, summary: hostile, details: [hostile], not_run: [], approve_label: "Go ahead" },
    } as Event,
  ]);
  await expect(card(page).locator('[data-part="details"] li')).toHaveText([hostile]);
  await expect(card(page).locator("img")).toHaveCount(0);
  await expect(card(page).locator("b")).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  await expect(card(page).locator('[data-part="not-run"]')).toHaveCount(0);
});

test("assistant off card offers Start it", async ({ page }) => {
  await open(page, [indicator("off"), { event: "agent_card", data: { kind: "assistant_off", safe_mode: null } }]);
  await expect(card(page)).toContainText("Plutos's assistant isn't running");
  await ready(page);
  await card(page).getByRole("button", { name: "Start it" }).click();
  expect(await named(page, "agent_start_assistant")).toEqual([{ call: "agent_start_assistant" }]);
  // Back by itself: the card goes when agentd reports in.
  await emit(page, indicator("device"));
  await expect(card(page)).toHaveCount(0);
});

test("assistant off card stays when an ask's end paints the indicator up just before Down", async ({ page }) => {
  // An ask that dies with agentd ends before the event stream says Down: the
  // indicator steps from Thinking to up, after the card showed. That is not agentd returning.
  await open(page, [indicator("thinking"), { event: "agent_card", data: { kind: "assistant_off", safe_mode: null } }]);
  await expect(card(page)).toContainText("Plutos's assistant isn't running");
  await emit(page, indicator("device"));
  await emit(page, indicator("off"));
  await expect(card(page)).toContainText("Plutos's assistant isn't running");
  // Back for real: off, then up.
  await emit(page, indicator("device"));
  await expect(card(page)).toHaveCount(0);
});

test("safe mode card offers Check my settings", async ({ page }) => {
  const msg = "I found a problem with your settings, so I'm asking before everything until you check them.";
  await open(page, [{ event: "agent_card", data: { kind: "assistant_off", safe_mode: msg } }]);
  await expect(card(page)).toContainText(msg);
  await expect(card(page).getByRole("button", { name: "Start it" })).toHaveCount(0);
  await ready(page);
  await card(page).getByRole("button", { name: "Check my settings" }).click();
  expect(await named(page, "shell_open")).toEqual([{ call: "shell_open", args: { target: "control_centre" } }]);
});

test('too old card says "Plutos\'s assistant needs an update."', async ({ page }) => {
  await open(page, [{ event: "agent_card", data: { kind: "assistant_too_old" } }]);
  await expect(card(page)).toContainText("Plutos's assistant needs an update.");
});

test("reply card is a polite live region", async ({ page }) => {
  await open(page);
  const live = page.locator('[aria-live="polite"]');
  await expect(live).toHaveCount(1);
  await emit(page, { event: "agent_card", data: { kind: "working", place: null } });
  await expect(live).toContainText("Thinking…");
  await emit(page, { event: "agent_card", data: { kind: "working", place: "device" } });
  await expect(live).toContainText("Working on this device…");
  await emit(page, { event: "agent_card", data: { kind: "working", place: "cloud" } });
  await expect(live).toContainText("Working in the cloud…");
  await emit(page, DONE);
  await expect(live).toContainText("Done. 22 GB is free.");
  // One card at a time, one root element.
  await expect(live.locator('[data-part="card"]')).toHaveCount(1);
  await emit(page, { event: "agent_card", data: { kind: "refused", message: "I can't change that." } });
  await expect(live).toContainText("I can't change that.");
  await expect(card(page).getByRole("button", { name: "Try again" })).toHaveCount(0);
});

test("errors offer Try again with the same words", async ({ page }) => {
  await open(page);
  await askBar(page).fill("make the text bigger");
  await askBar(page).press("Enter");
  expect(await named(page, "agent_ask")).toEqual([{ call: "agent_ask", args: { text: "make the text bigger" } }]);
  await expect(askBar(page)).toHaveValue("");
  await emit(page, { event: "agent_card", data: { kind: "error", message: "Something went wrong." } });
  await clearCalls(page);
  await ready(page);
  await card(page).getByRole("button", { name: "Try again" }).click();
  expect(await named(page, "agent_ask")).toEqual([{ call: "agent_ask", args: { text: "make the text bigger" } }]);
});

test("Esc closes card and focus returns to ask bar", async ({ page }) => {
  await open(page, [DONE]);
  await ready(page);
  await card(page).getByRole("button", { name: "Close" }).focus();
  await page.keyboard.press("Escape");
  await expect(card(page)).toHaveCount(0);
  await expect(askBar(page)).toBeFocused();
  // An approval card closed with Esc is a "Not now".
  await emit(page, APPROVAL);
  await approve(page).focus();
  await page.keyboard.press("Escape");
  await expect(card(page)).toHaveCount(0);
  expect(await named(page, "agent_decline")).toEqual([{ call: "agent_decline", args: { id: ID } }]);
  await expect(askBar(page)).toBeFocused();
});

test("Super and Ask to change put the keyboard in the ask bar", async ({ page }) => {
  await open(page);
  await expect(askBar(page)).not.toBeFocused();
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask to change Firefox" } });
  await expect(askBar(page)).toBeFocused();
  await expect(askBar(page)).toHaveAttribute("placeholder", "Ask to change Firefox");
  // The app's name stays in the shell: the ask is only what was typed.
  await page.keyboard.type("make it dark");
  await page.keyboard.press("Enter");
  expect(await named(page, "agent_ask")).toEqual([{ call: "agent_ask", args: { text: "make it dark" } }]);
});

test("the keyboard the host gave is given back on Esc or a click outside", async ({ page }) => {
  await open(page);
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await expect(askBar(page)).toBeFocused();
  // While it holds the keyboard the dock takes every click, so a click
  // anywhere else can give it back (the host can't see clicks on windows).
  const rects = (await named(page, "surface_set_input_rects")).at(-1);
  expect(rects).toEqual({
    call: "surface_set_input_rects",
    args: { rects: [{ x: 0, y: 0, width: 1440, height: 900 }] },
  });
  await clearCalls(page);
  await page.mouse.click(200, 200);
  expect(await named(page, "surface_release_keyboard")).toHaveLength(1);
  await expect(askBar(page)).not.toBeFocused();
  // Nothing behind the click was pressed.
  expect((await calls(page)).filter((c) => c.call !== "surface_release_keyboard" && !c.call.startsWith("surface_"))).toEqual([]);
  const after = (await named(page, "surface_set_input_rects")).at(-1);
  expect(after?.call === "surface_set_input_rects" && after.args.rects.length).toBe(1);

  // Esc gives it back too, and closes a card if one is shown.
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await emit(page, DONE);
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(card(page)).toHaveCount(0);
  expect(await named(page, "surface_release_keyboard")).toHaveLength(1);
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await clearCalls(page);
  await page.keyboard.press("Escape");
  expect(await named(page, "surface_release_keyboard")).toHaveLength(1);

  // The host took it back (Esc it saw itself, a second Super tap): the
  // page lets go too, and stops taking every click.
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await expect(askBar(page)).toBeFocused();
  await clearCalls(page);
  await emit(page, { event: "keyboard_released" });
  await expect(askBar(page)).not.toBeFocused();
  await expect(page.locator('[data-part="catcher"]')).toHaveCount(0);
  const back = (await named(page, "surface_set_input_rects")).at(-1);
  expect(back?.call === "surface_set_input_rects" && back.args.rects.length).toBe(1);
  expect(await named(page, "surface_release_keyboard")).toHaveLength(0);
});

test("Super+D puts the keyboard on the first app, and Esc gives it back", async ({ page }) => {
  await open(page);
  await emit(page, { event: "keyboard_focus" });
  await expect(page.getByRole("button", { name: "Firefox, open" })).toBeFocused();
  // The same hold as the ask bar's: every click comes here, so a click
  // anywhere else can give the keyboard back.
  await expect(page.locator('[data-part="catcher"]')).toHaveCount(1);
  const rects = (await named(page, "surface_set_input_rects")).at(-1);
  expect(rects).toEqual({
    call: "surface_set_input_rects",
    args: { rects: [{ x: 0, y: 0, width: 1440, height: 900 }] },
  });
  // The arrows and Tab move along the dock; Esc gives the keyboard back.
  await page.keyboard.press("Tab");
  await expect(page.getByRole("button", { name: "Files", exact: true })).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Escape");
  expect(await named(page, "surface_release_keyboard")).toHaveLength(1);
  await expect(page.locator('[data-part="catcher"]')).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Files", exact: true })).not.toBeFocused();

  // With no apps, All apps takes it; a click outside gives it back.
  await emit(page, { event: "dock", data: { pinned: [], running: [] } });
  await emit(page, { event: "keyboard_focus" });
  await expect(page.getByRole("button", { name: "All apps" })).toBeFocused();
  await clearCalls(page);
  await page.mouse.click(200, 200);
  expect(await named(page, "surface_release_keyboard")).toHaveLength(1);
  // Nothing was sent to the assistant on the way.
  expect((await calls(page)).filter((c) => c.call.startsWith("agent_"))).toEqual([]);
});

test("opening an app from the dock gives the keyboard back first", async ({ page }) => {
  await open(page);
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await clearCalls(page);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await expect(page.getByRole("button", { name: "Firefox, open" })).toBeFocused();
  await page.keyboard.press("Enter");
  expect((await calls(page)).filter((c) => !c.call.startsWith("surface_set") && c.call !== "surface_request_height")).toEqual([
    { call: "surface_release_keyboard" },
    { call: "windows_act", args: { id: 3, action: "minimise" } },
  ]);
});

test("pushed approval between clicks sends nothing for the new card", async ({ page }) => {
  const done = { event: "agent_card", data: { kind: "done", message: "Paused.", place: "device", change_id: null } } as Event;
  // A card of agentd's own waits behind the user's answer...
  await open(page, [done, pushed(APPROVAL)]);
  await ready(page);
  const close = card(page).getByRole("button", { name: "Close" });
  const box = (await close.boundingBox())!;
  // ...and comes up where Close was: a double-click on Close never
  // approves it.
  await page.mouse.dblclick(box.x + box.width / 2, box.y + box.height / 2);
  await expect(card(page)).toContainText("I'll free up 22 GB.");
  await page.waitForTimeout(300);
  expect(await named(page, "agent_approve")).toEqual([]);
  // Pushed between two clicks: the second click lands on a card that
  // wasn't there when the press started.
  await emit(page, { event: "agent_card", data: { kind: "done", message: "Paused again.", place: null, change_id: null } });
  await ready(page);
  const close2 = (await card(page).getByRole("button", { name: "Close" }).boundingBox())!;
  const x = close2.x + close2.width / 2;
  const y = close2.y + close2.height / 2;
  await page.mouse.click(x, y);
  await emit(page, pushed({ ...APPROVAL, data: { ...APPROVAL.data, id: CHANGE } } as Event));
  await page.mouse.click(x, y);
  await page.waitForTimeout(300);
  expect(await named(page, "agent_approve")).toEqual([]);
  // Once armed it answers as usual.
  await ready(page);
  await approve(page).click();
  expect((await named(page, "agent_approve")).length).toBe(1);
});

test("reply between dblclick clicks never hits Undo", async ({ page }) => {
  await open(page, [APPROVAL], { agent_approve: { ok: DONE.data } });
  await ready(page);
  const box = (await approve(page).boundingBox())!;
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.click(x, y);
  // The answer, with Undo where Approve was, comes before the second click.
  await expect(card(page).getByRole("button", { name: "Undo" })).toBeVisible();
  await page.mouse.click(x, y);
  await page.waitForTimeout(300);
  expect(await named(page, "agent_undo")).toEqual([]);
  // A new card's buttons look and read unavailable until they arm.
  await ready(page);
  await card(page).getByRole("button", { name: "Undo" }).click();
  expect(await named(page, "agent_undo")).toEqual([{ call: "agent_undo", args: { change_id: CHANGE } }]);
});

test("new card buttons are visibly unavailable until armed", async ({ page }) => {
  await open(page);
  await emit(page, APPROVAL);
  await expect(approve(page)).toHaveAttribute("aria-disabled", "true");
  await ready(page);
  await expect(approve(page)).not.toHaveAttribute("aria-disabled", "true");
});

test("agentd's own cards wait behind the user's answer; nothing is lost", async ({ page }) => {
  // The user's answer (with Undo) is up; a pushed approval waits.
  await open(page, [DONE, pushed(APPROVAL)]);
  await expect(card(page)).toContainText("Done. 22 GB is free.");
  await expect(card(page).getByRole("button", { name: "Undo" })).toBeVisible();
  await expect(page.locator('[data-part="queue-cue"]')).toContainText("1 more");
  await ready(page);
  await card(page).getByRole("button", { name: "Close" }).click();
  await expect(card(page)).toContainText("I'll free up 22 GB.");
  await expect(page.locator('[data-part="queue-cue"]')).toHaveCount(0);

  // The other order: a pushed approval is up when the user's answer comes.
  // The answer goes in front; the approval comes back after it.
  await emit(page, { event: "agent_card", data: { kind: "refused", message: "I can't change that." } });
  await expect(card(page)).toContainText("I can't change that.");
  await ready(page);
  await card(page).getByRole("button", { name: "Close" }).click();
  await expect(card(page)).toContainText("I'll free up 22 GB.");
  await ready(page);
  await page.getByRole("button", { name: "Not now" }).click();
  expect(await named(page, "agent_decline")).toEqual([{ call: "agent_decline", args: { id: ID } }]);
  await expect(card(page)).toHaveCount(0);
});

test("approving a pushed approval answers in its place", async ({ page }) => {
  await open(page, [pushed(APPROVAL)], { agent_approve: { ok: DONE.data } });
  await ready(page);
  await approve(page).click();
  await expect(card(page)).toContainText("Done. 22 GB is free.");
  await expect(card(page).getByRole("button", { name: "Undo" })).toBeVisible();
});

test("pushed cards say who's asking", async ({ page }) => {
  await open(page, [pushed(APPROVAL)], { agent_approve: { ok: DONE.data } });
  const asker = card(page).locator('[data-part="asker"]');
  await expect(asker).toHaveText("Plutos is asking on its own");
  // Part of the card's name, so a screen reader says it first.
  await expect(page.getByRole("region", { name: /^Plutos is asking on its own/ })).toBeVisible();
  // Its answer still says so.
  await ready(page);
  await approve(page).click();
  await expect(card(page)).toContainText("Done. 22 GB is free.");
  await expect(asker).toHaveText("Plutos is asking on its own");
  // The answer to the user's own ask doesn't.
  await emit(page, APPROVAL);
  await expect(card(page)).toContainText("I'll free up 22 GB.");
  await expect(card(page).locator('[data-part="asker"]')).toHaveCount(0);
  await expect(page.getByRole("region", { name: /Plutos is asking on its own/ })).toHaveCount(0);
});

test("a long summary says there is more", async ({ page }) => {
  const summary = "I'll clean up these old files and folders now. ".repeat(40);
  await open(page, [{ event: "agent_card", data: { ...APPROVAL.data, summary } } as Event]);
  const heading = card(page).locator("h2");
  const cue = card(page).locator('[data-part="summary-more"]');
  await expect(cue).toBeVisible();
  await expect(heading).toHaveAttribute("tabindex", "0");
  await heading.evaluate((h) => h.scrollTo(0, h.scrollHeight));
  await expect(cue).toHaveCount(0);
});

test("long approvals hide nothing", async ({ page }) => {
  const details = Array.from({ length: 30 }, (_, i) => `Item ${i + 1}: old file number ${i + 1}, 120 MB`);
  const summary = `I'll clean up ${"a lot of old files ".repeat(30)}`.slice(0, 500);
  await open(page, [
    { event: "agent_card", data: { ...APPROVAL.data, summary, details, not_run: [] } } as Event,
  ]);
  const list = card(page).locator('[data-part="details"]');
  const items = list.locator("li");
  await expect(items).toHaveCount(30);
  // The summary can't push the list away, and Approve is never shown
  // without the first items.
  const heading = await card(page).locator("h2").boundingBox();
  expect(heading!.height).toBeLessThanOrEqual(170);
  await expect(items.nth(0)).toBeInViewport();
  await expect(items.nth(1)).toBeInViewport();
  await expect(approve(page)).toBeInViewport();
  // More below is said, and the list scrolls from the keyboard.
  await expect(card(page).locator('[data-part="more"]')).toBeVisible();
  await expect(card(page).locator('[data-part="more"]')).toContainText("more");
  await expect(list).toHaveAttribute("tabindex", "0");
  await list.focus();
  await page.keyboard.press("End");
  await expect(items.nth(29)).toBeInViewport();
  await expect(card(page).locator('[data-part="more"]')).toHaveCount(0);
  // Every item can be reached.
  for (let i = 0; i < 30; i++) {
    await items.nth(i).scrollIntoViewIfNeeded();
    await expect(items.nth(i)).toBeInViewport();
  }
});

test("Starting… gives up in plain words if the assistant doesn't come", async ({ page }) => {
  test.setTimeout(40_000);
  await open(page, [indicator("off"), { event: "agent_card", data: { kind: "assistant_off", safe_mode: null } }]);
  await ready(page);
  await card(page).getByRole("button", { name: "Start it" }).click();
  await expect(card(page).getByRole("button", { name: "Starting…" })).toBeVisible();
  await expect(card(page)).toContainText("Plutos's assistant didn't start", { timeout: 20_000 });
  await expect(card(page).getByRole("button", { name: "Start it" })).toBeVisible();
});

test("chips fill the ask bar; nothing is sent until Enter", async ({ page }) => {
  await open(page);
  await askBar(page).focus();
  const chip = page.getByRole("button", { name: "Free up space" });
  await expect(chip).toBeVisible();
  await clearCalls(page);
  await chip.click();
  await expect(askBar(page)).toHaveValue("Free up space");
  await expect(askBar(page)).toBeFocused();
  expect(await named(page, "agent_ask")).toEqual([]);
});

test("the microphone says voice is coming soon", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Speak instead" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Voice is coming soon" })).toBeVisible();
  expect((await calls(page)).filter((c) => c.call.startsWith("agent_"))).toEqual([]);
});

test("apps open, raise and minimise", async ({ page }) => {
  await open(page);
  const apps = page.locator('[data-part="app"]');
  await expect(apps).toHaveCount(4);
  await expect(apps.nth(0)).toHaveAttribute("title", "firefox_firefox · Plutos OS");
  await expect(apps.nth(3)).toHaveAttribute("title", "org.gnome.TextEditor · notes.txt");
  await expect(page.locator('[data-part="app"][data-running="true"]')).toHaveCount(2);
  await clearCalls(page);
  // Files isn't running: open it from its .desktop entry.
  await page.getByRole("button", { name: "Files", exact: true }).click();
  // Firefox has the keyboard: a click minimises it.
  await page.getByRole("button", { name: "Firefox, open" }).click();
  // Text Editor is open but not in front: a click raises it.
  await page.getByRole("button", { name: "Text Editor, open" }).click();
  expect(await calls(page)).toEqual([
    { call: "apps_launch", args: { desktop_id: "org.gnome.Nautilus.desktop" } },
    { call: "windows_act", args: { id: 3, action: "minimise" } },
    { call: "windows_act", args: { id: 5, action: "activate" } },
  ]);
});

test("All apps slides the apps in from the side", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  // The last thing in the dock, after the apps.
  const all = page.getByRole("button", { name: "All apps" });
  await expect(all).toBeVisible();
  await all.click();
  // The side panel (board LaunchSide); its own All apps opens the whole grid.
  expect(await calls(page)).toEqual([{ call: "shell_open", args: { target: "apps_side" } }]);
  // With no apps at all it is still there.
  await emit(page, { event: "dock", data: { pinned: [], running: [] } });
  await expect(all).toBeVisible();
});

test("a launch the host refuses is said in words", async ({ page }) => {
  await open(page, [], { apps_launch: { err: "That app isn't installed." } });
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "That app isn't installed." })).toBeVisible();
});

test("app names and details stay text", async ({ page }) => {
  const hostile = '<img src=x onerror="window.__pwned=1">';
  await open(page, [
    {
      event: "dock",
      data: {
        pinned: [],
        running: [{ desktop_id: null, name: hostile, detail: hostile, windows: [1], active_window: null }],
      },
    },
  ]);
  await expect(page.locator('[data-part="app"]')).toHaveAttribute("title", hostile);
  await expect(page.locator(".dock img")).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
});

test("a card grows the surface and takes clicks only where it is", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await emit(page, APPROVAL);
  await expect(card(page)).toBeVisible();
  await expect
    .poll(async () => (await named(page, "surface_request_height")).at(-1))
    .toMatchObject({ args: { px: expect.any(Number) } });
  const grow = (await named(page, "surface_request_height")).at(-1);
  expect(grow?.call === "surface_request_height" && grow.args.px > 96).toBe(true);
  const rects = (await named(page, "surface_set_input_rects")).at(-1);
  expect(rects?.call === "surface_set_input_rects" && rects.args.rects.length).toBe(2);

  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(card(page)).toHaveCount(0);
  await expect
    .poll(async () => (await named(page, "surface_request_height")).at(-1))
    .toEqual({ call: "surface_request_height", args: { px: 96 } });
  const after = (await named(page, "surface_set_input_rects")).at(-1);
  expect(after?.call === "surface_set_input_rects" && after.args.rects.length).toBe(1);
});

test("dock-idle golden", async ({ page }) => {
  await open(page);
  await expect(page).toHaveScreenshot("dock-idle.png");
});

test("dock-approval golden", async ({ page }) => {
  await open(page, [APPROVAL]);
  await ready(page);
  await expect(page).toHaveScreenshot("dock-approval.png");
});

test("dock-done golden", async ({ page }) => {
  await open(page, [DONE]);
  await ready(page);
  await expect(page).toHaveScreenshot("dock-done.png");
});

test("dock-working golden", async ({ page }) => {
  await open(page, [{ event: "agent_card", data: { kind: "working", place: "device" } }]);
  await ready(page);
  await expect(page).toHaveScreenshot("dock-working.png");
});

test("axe: no serious or critical violations", async ({ page }) => {
  for (const events of [[], [APPROVAL], [DONE], [{ event: "agent_card", data: { kind: "assistant_off", safe_mode: null } }]] as Event[][]) {
    await open(page, events);
    await askBar(page).focus();
    const r = await new AxeBuilder({ page }).analyze();
    const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
    expect(bad, JSON.stringify(bad, null, 2)).toEqual([]);
  }
});

const queued = (e: Event): Event => ({ event: "agent_card_queued", data: (e as { data: never }).data });

// Task 22 review I1: an approval asked for in the command bar's AI chat
// waits in the dock's queue: it never replaces the card shown (an
// unanswered approval, a Done with Undo), and the dock's own later
// answers never replace it either.
test("a chat approval waits its turn and is never replaced", async ({ page }) => {
  await open(page, [DONE]);
  await expect(card(page).getByRole("button", { name: "Undo" })).toBeVisible();
  await emit(page, queued(APPROVAL));
  // The Done card with Undo stays in front; the approval waits, counted.
  await expect(card(page)).toContainText("Done. 22 GB is free.");
  await expect(card(page).getByRole("button", { name: "Undo" })).toBeVisible();
  await expect(page.locator('[data-part="queue-cue"]')).toHaveText("1 more card waiting");
  // A later answer to the dock's own ask takes the front, not the
  // approval's place in the queue.
  await emit(page, { event: "agent_card", data: { kind: "refused", message: "I can't change that." } });
  await expect(card(page)).toContainText("I can't change that.");
  await expect(page.locator('[data-part="queue-cue"]')).toHaveText("1 more card waiting");
  await ready(page);
  await card(page).getByRole("button", { name: "Close" }).click();
  // Its turn: it says where it was asked, and is answered here.
  await expect(card(page)).toContainText("I'll free up 22 GB.");
  await expect(card(page).locator('[data-part="asker"]')).toHaveText("You asked in AI chat");
  await expect(page.locator('[data-part="queue-cue"]')).toHaveCount(0);
});

test("canned_ask_sends_the_fixed_text_only", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await emit(page, { event: "dock_canned_ask", data: { kind: "free-up-space" } });
  // It is in the ask bar as if typed, and exactly one ask goes out.
  await expect.poll(async () => (await named(page, "agent_ask")).length).toBe(1);
  expect(await named(page, "agent_ask")).toEqual([
    { call: "agent_ask", args: { text: "Free up space on this computer" } },
  ]);
  // Nothing else of the assistant's is called by it.
  expect((await calls(page)).filter((c) => c.call.startsWith("agent_") && c.call !== "agent_ask")).toEqual([]);
  // The bar is empty again after it is sent, like a typed ask.
  await expect(askBar(page)).toHaveValue("");
});

test("a canned ask that is not in the table sends nothing", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await emit(page, { event: "dock_canned_ask", data: { kind: "rm -rf /" as CannedAsk } });
  await page.waitForTimeout(300);
  expect(await named(page, "agent_ask")).toEqual([]);
});

test("canned_text_table_matches_rust_enum", async () => {
  const rust = readFileSync(new URL("../../syscore/src/canned.rs", import.meta.url), "utf8");
  const wire = new Map<string, string>();
  for (const m of rust.matchAll(/"([a-z-]+)"\s*=>\s*Some\(CannedAsk::(\w+)\)/g)) wire.set(m[2]!, m[1]!);
  const text = new Map<string, string>();
  for (const m of rust.matchAll(/CannedAsk::(\w+)\s*=>\s*"([^"]*)"/g)) text.set(m[1]!, m[2]!);
  expect(wire.size).toBeGreaterThan(0);
  expect([...text.keys()].sort()).toEqual([...wire.keys()].sort());
  const fromRust: Record<string, string> = {};
  for (const [variant, kind] of wire) fromRust[kind] = text.get(variant)!;
  const { CANNED_TEXT } = await import("../src/surfaces/dock/canned");
  expect(CANNED_TEXT).toEqual(fromRust);
  // The generated type lists the same kinds.
  const gen = readFileSync(new URL("../src/gen/CannedAsk.ts", import.meta.url), "utf8");
  expect([...gen.matchAll(/"([a-z-]+)"/g)].map((m) => m[1]).sort()).toEqual(Object.keys(fromRust).sort());
});

// ------------------------------------------------------------ auto-hide
// The dock hides itself (Settings: "Automatically hide and show the dock",
// on by default): out of sight below the screen's edge, a thin strip along
// the bottom taking the pointer, up while the pointer rests there, gone
// 500 ms after it leaves. The host's `dock_autohide` event and `?autohide=1`
// in the page's address say so; the page starts out of sight.

const HIDE: Event = { event: "dock_autohide", data: { on: true } };
const nav = (page: Page) => page.locator("nav.dock");
const lastRects = async (page: Page) => {
  const r = (await named(page, "surface_set_input_rects")).at(-1);
  return r?.call === "surface_set_input_rects" ? r.args.rects : [];
};
const heights = async (page: Page) =>
  (await named(page, "surface_request_height")).map((c) => (c.call === "surface_request_height" ? c.args.px : 0));
const STRIP = { x: 0, y: 897, width: 1440, height: 3 };

/** `motion`: let the page's own transitions run (by default the harness makes
 * them instant); only the tests that read their timing need it. */
async function openHiding(page: Page, events: Event[] = [], replies = {}, motion = false) {
  await mount(page, "dock", [DOCK, indicator("device"), HIDE, ...events], { replies, query: "?autohide=1", motion });
  await expect(nav(page)).toHaveAttribute("data-autohide", "true");
}

/** The pointer rests on the bottom edge until the dock is up. */
async function reveal(page: Page) {
  await page.mouse.move(300, 899);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
}

test("autohide: hidden at rest, only the thin strip takes the pointer", async ({ page }) => {
  await openHiding(page);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  // Out of sight: clear, no longer drawn, and below the screen's edge.
  await expect(nav(page)).toHaveCSS("opacity", "0");
  await expect(nav(page)).toHaveCSS("visibility", "hidden");
  const box = await nav(page).evaluate((el) => el.getBoundingClientRect().top);
  expect(box).toBeGreaterThanOrEqual(900);
  // The strip across the bottom edge is the only place that takes the pointer.
  await expect.poll(() => lastRects(page)).toEqual([STRIP]);
  // The surface keeps the dock's height; it asks for nothing more.
  expect(Math.max(...(await heights(page)))).toBe(96);
});

test("autohide: the hidden dock is neither focused nor read out", async ({ page }) => {
  await openHiding(page);
  await expect(nav(page)).toHaveAttribute("aria-hidden", "true");
  await expect(nav(page)).toHaveJSProperty("inert", true);
  await expect(page.getByRole("button", { name: "Firefox, open" })).toHaveCount(0);
  await expect(page.getByRole("textbox", { name: "Ask the computer" })).toHaveCount(0);
  for (let i = 0; i < 4; i++) await page.keyboard.press("Tab");
  expect(await page.evaluate(() => document.activeElement?.closest("nav.dock") ?? null)).toBeNull();
  // Shown again, it is there for the keyboard and for screen readers.
  await reveal(page);
  await expect(nav(page)).not.toHaveAttribute("aria-hidden", "true");
  await expect(page.getByRole("button", { name: "Firefox, open" })).toBeVisible();
});

test("autohide: resting on the bottom edge brings it up after a short wait, a pass does not", async ({ page }) => {
  await openHiding(page);
  // A quick pass to the bottom of a window: no dock.
  await page.mouse.move(300, 899);
  await page.waitForTimeout(60);
  await page.mouse.move(300, 700);
  await page.waitForTimeout(400);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  // Not at once; resting does it.
  await page.mouse.move(300, 899);
  await page.waitForTimeout(60);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await expect(nav(page)).toHaveCSS("opacity", "1");
  await expect(nav(page)).toHaveCSS("visibility", "visible");
  // Up, it takes the pointer: the dock down to the edge, and the strip.
  const rects = await lastRects(page);
  expect(rects).toHaveLength(2);
  expect(rects).toContainEqual(STRIP);
  const dock = rects.find((r) => r.height > 3)!;
  expect(dock.y + dock.height).toBe(900);
  expect(dock.y).toBeLessThan(840);
});

test("autohide: it slides up and fades in over 200 ms, and goes over 120 ms, by translate and opacity", async ({ page }) => {
  await openHiding(page, [], {}, true);
  const style = () =>
    nav(page).evaluate((el) => {
      const s = getComputedStyle(el);
      return { props: s.transitionProperty, ms: s.transitionDuration, ease: s.transitionTimingFunction };
    });
  await reveal(page);
  const up = await style();
  expect(up.props).toBe("translate, opacity, visibility");
  expect(up.ms).toBe("0.2s, 0.2s, 0s");
  expect(up.ease).toContain("cubic-bezier(0.05, 0.7, 0.1, 1)");
  await page.mouse.move(300, 300);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  const down = await style();
  expect(down.ms).toBe("0.12s, 0.12s, 0s");
  expect(down.ease).toContain("cubic-bezier(0.3, 0, 0.8, 0.15)");
});

test("autohide: it goes 500 ms after the pointer leaves, and coming back cancels that", async ({ page }) => {
  await openHiding(page);
  await reveal(page);
  // The page's time moves only when told to, so a slow machine can't use up the 500 ms.
  await stopClock(page);
  await page.mouse.move(300, 300);
  await page.clock.runFor(300);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  // Back on the dock before the time is up: it stays.
  await page.mouse.move(720, 850);
  await page.clock.runFor(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  // Away for good: gone, and only the strip takes the pointer again.
  await page.clock.resume();
  await page.mouse.move(300, 300);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  await expect.poll(() => lastRects(page)).toEqual([STRIP]);
});

test("autohide: the way from the bottom edge up to the dock keeps it", async ({ page }) => {
  await openHiding(page);
  await reveal(page);
  // Down on the dock's column and the edge below it, then back to the dock.
  await page.mouse.move(720, 850);
  await page.mouse.move(720, 890);
  await page.mouse.move(720, 899);
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
});

test("autohide: a card keeps it up and shows it; approvals are never hidden", async ({ page }) => {
  await openHiding(page);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  // agentd asks on its own while the dock is out of sight: it comes up.
  await emit(page, pushed(APPROVAL));
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await ready(page);
  await expect(approve(page)).toBeVisible();
  // The pointer is nowhere near: still there, as long as the question is.
  await page.mouse.move(300, 300);
  await page.waitForTimeout(1300);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await expect(card(page)).toContainText("I'll free up 22 GB");
  await expect(approve(page)).toBeVisible();
  expect(await named(page, "agent_decline")).toEqual([]);
  expect(await named(page, "agent_approve")).toEqual([]);
  // Not now answers it; then the dock goes by itself.
  await page.getByRole("button", { name: "Not now" }).click();
  await expect(card(page)).toHaveCount(0);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
});

test("autohide: a done card, a notice and the chips keep it up", async ({ page }) => {
  await openHiding(page, [DONE]);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await page.getByRole("button", { name: "Close" }).click();
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  // The ask bar in use (chips) keeps it too.
  await reveal(page);
  await askBar(page).click();
  await expect(page.getByRole("group", { name: "Suggestions" })).toBeVisible();
  await page.mouse.move(300, 300);
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  // A notice keeps it too (away from the ask bar first).
  await page.keyboard.press("Escape");
  await page.mouse.move(300, 899);
  await page.mouse.move(720, 850);
  await page.getByRole("button", { name: "Speak instead" }).click();
  await expect(page.getByRole("status")).toContainText("Voice is coming soon");
  await page.mouse.move(310, 310);
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
});

test("autohide: a Super tap brings it up with the keyboard, and it goes when the keyboard is given back", async ({ page }) => {
  await openHiding(page);
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await expect(askBar(page)).toBeFocused();
  // Held while the host has given the keyboard: the page takes every click.
  expect(await lastRects(page)).toEqual([{ x: 0, y: 0, width: 1440, height: 900 }]);
  await page.waitForTimeout(1300);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  // Esc gives it back; the pointer isn't on the dock, so it goes.
  await page.keyboard.press("Escape");
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  expect(await named(page, "surface_release_keyboard")).toHaveLength(1);
  await expect.poll(() => lastRects(page)).toEqual([STRIP]);
});

test("autohide: Super+D brings it up on the first app, and the host taking the keyboard back hides it", async ({ page }) => {
  await openHiding(page);
  await emit(page, { event: "keyboard_focus" });
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await expect(page.getByRole("button", { name: "Firefox, open" })).toBeFocused();
  await page.waitForTimeout(1300);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await emit(page, { event: "keyboard_released" });
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
});

// Where a press lands decides what keeps the dock up. Pressing the Ask field
// focuses it, and a focused Ask bar keeps the dock up on its own (the next
// test), so a press that only keeps the dock up *because it is a press* must
// land on the dock's own edge, a spot that is never a control. This test used
// to press at a fixed point (720, 850): with the slide running that point was
// the dock's padding or the field depending on how far the slide had got when
// the press came (about one run in twenty each way); with no motion it is
// always the field.
test("autohide: a press or a drag keeps it up until it ends", async ({ page }) => {
  await openHiding(page);
  await reveal(page);
  await expect(nav(page)).toHaveCSS("translate", "none");
  const box = (await nav(page).boundingBox())!;
  const edge = { x: box.x + 4, y: box.y + box.height / 2 };
  // The spot is the dock itself, not the field or a button.
  expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.matches("nav.dock, nav.dock .glass") ?? false, edge)).toBe(true);
  await page.mouse.move(edge.x, edge.y);
  await page.mouse.down();
  await page.mouse.move(300, 300);
  await page.waitForTimeout(1000);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await page.mouse.up();
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
});

test("autohide: a focused Ask field keeps it up until the focus leaves", async ({ page }) => {
  await openHiding(page);
  await reveal(page);
  await page.getByRole("textbox", { name: "Ask the computer" }).click();
  await page.mouse.move(300, 300);
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await page.getByRole("textbox", { name: "Ask the computer" }).blur();
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
});

test("autohide: the setting turns it off and on while the page is open", async ({ page }) => {
  await openHiding(page);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
  await emit(page, { event: "dock_autohide", data: { on: false } });
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await expect(nav(page)).toHaveAttribute("data-autohide", "false");
  // Off is today's dock: one rectangle, the dock; no strip.
  await expect.poll(async () => (await lastRects(page)).length).toBe(1);
  expect((await lastRects(page))[0]!.height).toBeLessThan(96);
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await emit(page, HIDE);
  await expect(nav(page)).toHaveAttribute("data-shown", "false");
});

test("autohide off is as it was: always shown, one rectangle, no strip", async ({ page }) => {
  await open(page);
  await page.waitForTimeout(700);
  await expect(nav(page)).toHaveAttribute("data-autohide", "false");
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
  await expect(nav(page)).toHaveCSS("opacity", "1");
  const rects = await lastRects(page);
  expect(rects).toHaveLength(1);
  expect(rects[0]!.y + rects[0]!.height).toBeLessThan(900);
  await page.mouse.move(300, 300);
  await page.waitForTimeout(900);
  await expect(nav(page)).toHaveAttribute("data-shown", "true");
});

test("autohide: reduced motion is a plain fade of 120 ms, no slide", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await openHiding(page, [], {}, true);
  const style = () =>
    nav(page).evaluate((el) => {
      const s = getComputedStyle(el);
      return { props: s.transitionProperty, ms: s.transitionDuration, ty: new DOMMatrix(s.transform).m42, slide: s.translate };
    });
  // Out of sight it is clear, not moved away.
  const hidden = await style();
  expect(hidden.props).toBe("opacity, visibility");
  expect(hidden.ms).toBe("0.12s, 0s");
  expect(hidden.ty).toBe(0);
  expect(hidden.slide).toBe("none");
  await reveal(page);
  const shown = await style();
  expect(shown.props).toBe("opacity, visibility");
  expect(shown.ms).toBe("0.12s, 0s");
  expect(shown.ty).toBe(0);
  expect(shown.slide).toBe("none");
  await expect(nav(page)).toHaveCSS("opacity", "1");
});

test("autohide: the host's reduce-motion setting shows and hides it at once", async ({ page }) => {
  await openHiding(
    page,
    [{ event: "a11y", data: { high_contrast: false, reduce_motion: true, text_scale: 1 } }],
    {},
    true,
  );
  await expect(nav(page)).toHaveCSS("transition-duration", "0s");
  await reveal(page);
  await expect(nav(page)).toHaveCSS("opacity", "1");
});

test("autohide: it does not break the high-contrast dock or a right-to-left page", async ({ page }) => {
  await openHiding(page);
  await page.evaluate(() => {
    document.documentElement.dir = "rtl";
    document.documentElement.toggleAttribute("data-hc", true);
  });
  await reveal(page);
  const rects = await lastRects(page);
  const dock = rects.find((r) => r.height > 3)!;
  // Still centred, still down to the edge.
  expect(Math.abs(dock.x + dock.width / 2 - 720)).toBeLessThan(2);
  expect(dock.y + dock.height).toBe(900);
  await expect(page.getByRole("button", { name: "Firefox, open" })).toBeVisible();
});

// Task 24: an app's first-use question takes three answers: "This time",
// "Always" (kept) and "No". Other questions keep their two.
const RIGHTS_ID = "1c2d3e4f-5a6b-4c7d-8e9f-0a1b2c3d4e5f";
const FIRST_USE: Event = {
  event: "agent_card",
  data: {
    kind: "needs_approval",
    id: RIGHTS_ID,
    summary: "Let Plutos see and use Mail?",
    details: ["It will read what Mail shows and can press its buttons, asking first for anything risky."],
    not_run: [],
    approve_label: "This time",
    place: null,
    always_label: "Always",
    decline_label: "No",
  },
};
const KEPT: Event = {
  event: "agent_card",
  data: { kind: "done", message: "Okay, I'll read and use Mail from now on.", place: null, change_id: null },
};

test("first_use_question_offers_this_time_always_and_no", async ({ page }) => {
  await open(page, [pushed(FIRST_USE)], { agent_approve_always: { delayMs: 100, ok: KEPT.data } });
  await ready(page);
  for (const name of ["This time", "Always", "No"]) {
    await expect(card(page).getByRole("button", { name, exact: true })).toBeVisible();
  }
  await expect(card(page).getByRole("button", { name: "Not now" })).toHaveCount(0);
  await card(page).getByRole("button", { name: "Always", exact: true }).dblclick();
  await expect(card(page)).toContainText("from now on");
  expect(await named(page, "agent_approve_always")).toEqual([
    { call: "agent_approve_always", args: { id: RIGHTS_ID } },
  ]);
  expect(await named(page, "agent_approve")).toEqual([]);
});

test("first_use_question_no_declines_it", async ({ page }) => {
  await open(page, [pushed(FIRST_USE)]);
  await ready(page);
  await card(page).getByRole("button", { name: "No", exact: true }).click();
  await expect.poll(() => named(page, "agent_decline")).toEqual([{ call: "agent_decline", args: { id: RIGHTS_ID } }]);
  expect(await named(page, "agent_approve_always")).toEqual([]);
});

test("a_question_without_always_keeps_two_answers", async ({ page }) => {
  await open(page, [pushed(APPROVAL)]);
  await ready(page);
  await expect(card(page).getByRole("button", { name: "Always" })).toHaveCount(0);
  await expect(card(page).getByRole("button", { name: "Not now" })).toBeVisible();
});
