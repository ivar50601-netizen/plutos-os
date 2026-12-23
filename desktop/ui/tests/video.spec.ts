// The Video player's page. The host's answers are canned; the real host is Rust (app-host/src/apps/video).
import { expect, type Page, test } from "@playwright/test";
import type { VideoView } from "../src/gen/apps/VideoView";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

const MINUTE = 60_000;
const LATE = 2 * MINUTE;
const FILM: VideoView = {
  status: "playing",
  name: "Goa trip.webm",
  at: 12 * MINUTE,
  length: 60 * MINUTE,
  can_seek: true,
  volume: 60,
  muted: false,
  speed: 100,
  full_screen: false,
  subtitles: ["English", "German"],
  track: 0,
  resumed: null,
  words: null,
};
const NONE: Partial<VideoView> = { name: "", at: 0, length: null, can_seek: false, subtitles: [], track: null };
const NO_SOUND = { title: "There is no sound", detail: "It is in AAC, and Plutos doesn't come with that.", get_player: true };

async function show(page: Page, view: Partial<VideoView> = {}) {
  await mountApp(page, "video", { replies: { video_state: { ...FILM, ...view } } });
  await page.setViewportSize({ width: 960, height: 540 });
  await page.getByRole("main").waitFor();
}

/** What the page asked of the player by `call`, in order. */
async function asked(page: Page, call: string) {
  return (await appCalls(page)).filter((c) => c.call === call).map((c) => ("args" in c ? c.args : null));
}

const said = (page: Page) => page.locator("main > [role=status]").last();
const strip = (page: Page) => page.getByRole("region", { name: "Controls" });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

test("with nothing to play it offers to open a video", async ({ page }) => {
  await show(page, { ...NONE, status: "empty" });
  await expect(page.getByRole("heading", { name: "Play a video" })).toBeVisible();
  await expect(strip(page)).toHaveCount(0);
  await button(page, "Open a video…").click();
  await expect.poll(() => asked(page, "video_open")).toHaveLength(1);
  // It comes with an event once it was chosen.
  await emitApp(page, { event: "video", data: { ...FILM, status: "opening", at: 0, can_seek: false } });
  await expect(page.getByText("Opening Goa trip.webm…")).toBeVisible();
  await expect(button(page, "Play")).toBeDisabled();
  await emitApp(page, { event: "video", data: FILM });
  await expect(button(page, "Pause")).toBeEnabled();
  await page.keyboard.press("Control+o");
  await expect.poll(() => asked(page, "video_open")).toHaveLength(2);
});

test("the controls say how the film stands", async ({ page }) => {
  await show(page, { at: 12 * MINUTE + 34_000, subtitles: ["English", "<b>film</b>"], track: 1, speed: 110 });
  await expect(page.getByRole("heading", { name: "Goa trip.webm" })).toBeAttached();
  const place = page.getByRole("slider", { name: "Place in the video" });
  await expect(place).toHaveAttribute("aria-valuetext", "12 minutes 34 seconds of 1 hour");
  await expect(strip(page)).toContainText("12:34");
  await expect(strip(page)).toContainText("1:00:00");
  await expect(page.getByRole("slider", { name: "Volume" })).toHaveValue("60");
  // What a file is called is only ever text.
  await expect(page.getByRole("combobox", { name: "Subtitles" }).locator("option:checked")).toHaveText("<b>film</b>");
  await expect(page.getByRole("combobox", { name: "Speed" }).locator("option:checked")).toHaveText("1.1×");
  await emitApp(page, { event: "video_at", data: { at: 3_725_000 } });
  await expect(place).toHaveAttribute("aria-valuetext", /^1 hour 2 minutes 5 seconds of/);
});

test("every part works from the keyboard", async ({ page }) => {
  await show(page);
  const keys: [string, string, unknown][] = [
    ["Space", "video_play", { on: false }],
    ["k", "video_play", { on: true }],
    ["ArrowRight", "video_seek", { at: 12 * MINUTE + 10_000 }],
    ["ArrowLeft", "video_seek", { at: 12 * MINUTE }],
    ["PageUp", "video_seek", { at: 13 * MINUTE }],
    ["PageDown", "video_seek", { at: 12 * MINUTE }],
    ["Home", "video_seek", { at: 0 }],
    ["ArrowUp", "video_volume", { percent: 65 }],
    ["ArrowDown", "video_volume", { percent: 60 }],
    ["m", "video_mute", { on: true }],
    ["+", "video_speed", { percent: 125 }],
    ["-", "video_speed", { percent: 100 }],
    ["s", "video_subtitles", { track: null }],
    ["f", "video_full_screen", { on: true }],
    ["F11", "video_full_screen", { on: true }],
  ];
  const before: Record<string, number> = {};
  for (const [key, call, args] of keys) {
    before[call] = (before[call] ?? 0) + 1;
    await page.keyboard.press(key);
    await expect.poll(async () => (await asked(page, call)).slice(-1), key).toEqual([args]);
    expect(await asked(page, call), key).toHaveLength(before[call]);
  }
  await emitApp(page, { event: "video", data: { ...FILM, full_screen: true, track: null } });
  await expect(button(page, "Leave full screen")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await asked(page, "video_full_screen")).slice(-1)).toEqual([{ on: false }]);
  await page.keyboard.press("s");
  await expect.poll(async () => (await asked(page, "video_subtitles")).slice(-1)).toEqual([{ track: 0 }]);
  await expect(said(page)).toHaveText("Subtitles: English");
});

test("quick presses add up, and one held down doesn't flicker", async ({ page }) => {
  await show(page);
  await page.evaluate(() => {
    const press = (key: string, repeat = false) =>
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true }));
    for (let i = 0; i < 3; i++) press("ArrowRight");
    press("ArrowUp");
    press("ArrowUp");
    press(" ");
    press(" ", true);
  });
  await expect.poll(() => asked(page, "video_seek")).toEqual([10, 20, 30].map((s) => ({ at: 12 * MINUTE + s * 1000 })));
  expect(await asked(page, "video_volume")).toEqual([{ percent: 65 }, { percent: 70 }]);
  expect(await asked(page, "video_play")).toEqual([{ on: false }]);
});

/** The player answers these only when `page.clock` runs that far. */
async function late(page: Page, ...calls: string[]) {
  await page.evaluate(
    ([all, ms]) => {
      for (const call of all) window.__mockApp!.delays[call] = ms;
    },
    [calls, LATE] as const,
  );
}

test("a late word from the player doesn't undo what was just pressed", async ({ page }) => {
  await page.clock.install();
  await show(page);
  await late(page, "video_seek", "video_volume", "video_speed", "video_play");
  const place = page.getByRole("slider", { name: "Place in the video" });
  await page.keyboard.press("ArrowRight");
  await emitApp(page, { event: "video_at", data: { at: 12 * MINUTE + 500 } });
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => asked(page, "video_seek")).toEqual([{ at: 12 * MINUTE + 10_000 }, { at: 12 * MINUTE + 20_000 }]);
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("+");
  await page.keyboard.press("k");
  await emitApp(page, { event: "video", data: { ...FILM, at: 12 * MINUTE + 10_000 } });
  await expect(place).toHaveValue(String(12 * MINUTE + 20_000));
  await expect(page.getByRole("slider", { name: "Volume" })).toHaveValue("65");
  await expect(page.getByRole("combobox", { name: "Speed" })).toHaveValue("125");
  await expect(button(page, "Play")).toBeVisible();
  // Once it has answered, what it said last holds.
  await emitApp(page, { event: "video", data: { ...FILM, at: 60 * MINUTE, volume: 65, speed: 125, status: "ended" } });
  await expect(button(page, "Play")).toBeVisible();
  await page.clock.runFor(LATE);
  await expect(button(page, "Play again")).toBeVisible();
  await expect(place).toHaveValue(String(60 * MINUTE));
});

test("what was pressed for one film isn't kept for the next", async ({ page }) => {
  await page.clock.install();
  await show(page);
  await late(page, "video_seek", "video_play");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("k");
  await emitApp(page, { event: "video", data: { ...FILM, ...NONE, name: "Harbour.webm", status: "opening" } });
  await emitApp(page, { event: "video", data: { ...FILM, name: "Harbour.webm", at: 1_000 } });
  await expect(button(page, "Pause")).toBeVisible();
  await expect(strip(page)).toContainText("0:01");
  await page.clock.runFor(LATE);
  await expect(button(page, "Pause")).toBeVisible();
  await expect(strip(page)).toContainText("0:01");
});

test("S twice leaves the subtitles off, also when they are slow to come", async ({ page }) => {
  await page.clock.install();
  await show(page, { track: null });
  await late(page, "video_subtitles");
  await page.keyboard.press("s");
  await page.keyboard.press("s");
  await expect.poll(() => asked(page, "video_subtitles")).toEqual([{ track: 0 }, { track: null }]);
  await expect(page.getByRole("combobox", { name: "Subtitles" }).locator("option:checked")).toHaveText("Off");
});

test("the play key of a keyboard", async ({ page }) => {
  await show(page);
  const press = (key: string) =>
    page.evaluate((key) => void document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })), key);
  await press("MediaPlay");
  await expect.poll(() => asked(page, "video_play")).toEqual([{ on: false }]);
  await page.getByRole("combobox", { name: "Speed" }).focus();
  await press("MediaPlayPause");
  await expect.poll(() => asked(page, "video_play")).toEqual([{ on: false }, { on: true }]);
});

test("the controls stay while the keyboard is in them", async ({ page }) => {
  await page.clock.install();
  await show(page);
  await page.keyboard.press("Tab");
  await expect(page.getByRole("slider", { name: "Place in the video" })).toBeFocused();
  await page.clock.runFor(10_000);
  await expect(page.getByRole("main")).toHaveAttribute("data-shown", "true");
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
  // A slider moved with the pointer gives the keyboard back to the film.
  await page.mouse.move(300, 300);
  await expect(strip(page)).toHaveCSS("opacity", "1");
  await page.getByRole("slider", { name: "Volume" }).click();
  await expect(page.getByRole("slider", { name: "Volume" })).not.toBeFocused();
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
});

test("a control that has the keyboard keeps its own keys", async ({ page }) => {
  await show(page);
  await button(page, "Mute").focus();
  await page.keyboard.press("Space");
  await expect.poll(() => asked(page, "video_mute")).toEqual([{ on: true }]);
  await page.getByRole("slider", { name: "Volume" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => asked(page, "video_volume")).toEqual([{ percent: 65 }]);
  await page.getByRole("combobox", { name: "Speed" }).focus();
  await page.keyboard.press("m");
  await page.getByRole("slider", { name: "Place in the video" }).focus();
  await page.keyboard.press("ArrowUp");
  await expect.poll(() => asked(page, "video_seek")).toEqual([{ at: 12 * MINUTE + 10_000 }]);
  expect(await asked(page, "video_mute")).toHaveLength(1);
  expect(await asked(page, "video_play")).toHaveLength(0);
  // A click leaves the keyboard with the film.
  await page.getByRole("combobox", { name: "Speed" }).blur();
  await button(page, "Forward 10 seconds").click();
  await page.keyboard.press("Space");
  await expect.poll(() => asked(page, "video_play")).toEqual([{ on: false }]);
});

test("the pointer: the picture, the place and the lists", async ({ page }) => {
  await show(page);
  await page.mouse.click(400, 200);
  await expect.poll(() => asked(page, "video_play")).toEqual([{ on: false }]);
  await page.mouse.dblclick(400, 200);
  await expect.poll(() => asked(page, "video_full_screen")).toEqual([{ on: true }]);
  // It plays or stands still as it did before the double click.
  expect(await asked(page, "video_play")).toEqual([{ on: false }, { on: true }, { on: false }]);
  await page.getByRole("slider", { name: "Place in the video" }).fill(String(30 * MINUTE));
  await expect.poll(() => asked(page, "video_seek")).toEqual([{ at: 30 * MINUTE }]);
  await page.getByRole("combobox", { name: "Subtitles" }).selectOption("German");
  await page.getByRole("combobox", { name: "Subtitles" }).selectOption("Off");
  await expect.poll(() => asked(page, "video_subtitles")).toEqual([{ track: 1 }, { track: null }]);
  await page.getByRole("combobox", { name: "Speed" }).selectOption("1.5×");
  await expect.poll(() => asked(page, "video_speed")).toEqual([{ percent: 150 }]);
});

test("the controls go while a film plays, and come back on a key or a movement", async ({ page }) => {
  await page.clock.install();
  await show(page);
  const covers = async () => {
    const last = (await asked(page, "video_controls")).at(-1) as { covers: number } | undefined;
    return last?.covers ?? -1;
  };
  await expect.poll(covers).toBeGreaterThan(10);
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
  await expect.poll(covers).toBe(0);
  // A screen reader reaches them all the same.
  await expect(page.getByRole("button", { name: "Pause" })).toBeAttached();
  await expect(page.getByRole("slider", { name: "Place in the video" })).toBeAttached();

  await page.keyboard.press("Shift");
  await expect(strip(page)).toHaveCSS("opacity", "1");
  await expect.poll(covers).toBeGreaterThan(10);
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
  await page.evaluate(() => {
    window.addEventListener("pointermove", (e) => {
      window.addEventListener("again", () => document.body.dispatchEvent(new PointerEvent("pointermove", e)), { once: true });
    }, { once: true });
  });
  await page.mouse.move(300, 300);
  await expect(strip(page)).toHaveCSS("opacity", "1");
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
  // WebKit says so again when the page changed under a pointer at rest.
  await page.evaluate(() => window.dispatchEvent(new Event("again")));
  await page.clock.runFor(100);
  await expect(strip(page)).toHaveCSS("opacity", "0");

  await page.keyboard.press("Space");
  await emitApp(page, { event: "video", data: { ...FILM, status: "paused" } });
  await page.clock.runFor(10_000);
  await expect(page.getByRole("main")).toHaveAttribute("data-shown", "true");
});

test("a list that is open keeps the controls", async ({ page }) => {
  await page.clock.install();
  await show(page);
  const speed = page.getByRole("combobox", { name: "Speed" });
  await speed.focus();
  await page.keyboard.press("ArrowDown");
  await page.clock.runFor(1_000);
  await expect.poll(() => asked(page, "video_speed")).toEqual([{ percent: 125 }]);
  await speed.dispatchEvent("pointerdown");
  await page.clock.runFor(10_000);
  await expect(page.getByRole("main")).toHaveAttribute("data-shown", "true");
  // One chosen with the pointer gives the keyboard back to the film.
  await speed.selectOption("2×");
  await expect(speed).not.toBeFocused();
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
});

test("it says where it carried on, and can start again", async ({ page }) => {
  await show(page, { resumed: 12 * MINUTE });
  await expect(strip(page)).toContainText("Carrying on from 12:00");
  await expect(said(page)).toHaveText("Carrying on from 12 minutes.");
  await button(page, "Start from the beginning").click();
  await expect.poll(() => asked(page, "video_seek")).toEqual([{ at: 0 }]);
  await expect(strip(page)).not.toContainText("Carrying on");
});

test("a film that carries on without its sound says both, once", async ({ page }) => {
  await show(page, { resumed: 12 * MINUTE, words: NO_SOUND });
  const both = `Carrying on from 12 minutes. ${NO_SOUND.title}. ${NO_SOUND.detail}`;
  await expect(said(page)).toHaveText(both);
  await emitApp(page, { event: "video", data: { ...FILM, words: NO_SOUND } });
  await expect(strip(page)).not.toContainText("Carrying on");
  await expect(said(page)).toHaveText(both);
});

test("a film without its sound says so until it is put away", async ({ page }) => {
  await page.clock.install();
  await show(page, { words: NO_SOUND });
  await expect(strip(page)).toContainText("There is no sound. It is in AAC, and Plutos doesn't come with that.");
  await expect(said(page)).toContainText("There is no sound.");
  await page.clock.runFor(10_000);
  await expect(page.getByRole("main")).toHaveAttribute("data-shown", "true");
  await button(page, "Get VLC").click();
  await expect.poll(() => asked(page, "video_get_player")).toHaveLength(1);
  await button(page, "OK").click();
  await emitApp(page, { event: "video", data: { ...FILM, words: NO_SOUND, volume: 40 } });
  await expect(page.getByRole("slider", { name: "Volume" })).toHaveValue("40");
  await expect(strip(page)).not.toContainText("There is no sound");
  await page.clock.runFor(3_100);
  await expect(strip(page)).toHaveCSS("opacity", "0");
  // The next film's own is said again.
  await emitApp(page, { event: "video", data: { ...FILM, status: "opening", at: 0 } });
  await emitApp(page, { event: "video", data: { ...FILM, words: NO_SOUND } });
  await expect(strip(page)).toContainText("There is no sound");
});

test("a film that can't play says why and what to do", async ({ page }) => {
  const words = { title: "This video can't play here yet", detail: "Its picture is in H.264. VLC, a free player, can play it.", get_player: true };
  await show(page, { ...NONE, status: "failed", name: "<i>Goa</i>.mp4", words, full_screen: true });
  await expect(page.getByRole("alert")).toHaveText(`${words.title}${words.detail}`);
  await expect(page.getByRole("main")).toContainText("<i>Goa</i>.mp4");
  await setReply(page, "video_get_player", { err: "I couldn't open the App store. Open it yourself and look for VLC." });
  await button(page, "Get VLC").click();
  await expect(page.getByRole("alert").last()).toContainText("I couldn't open the App store.");
  await button(page, "Open another video…").click();
  await expect.poll(() => asked(page, "video_open")).toHaveLength(1);
  await page.keyboard.press("Escape");
  await expect.poll(() => asked(page, "video_full_screen")).toEqual([{ on: false }]);
  await emitApp(page, { event: "video", data: { ...FILM, ...NONE, status: "failed", words: { title: "This video is damaged", detail: "Get it again.", get_player: false } } });
  await expect(button(page, "Get VLC")).toHaveCount(0);
});

test("subtitles that can't be read leave the film as it was", async ({ page }) => {
  await show(page);
  await setReply(page, "video_subtitles", { err: "I can't read those subtitles. Choose others, or play without them." });
  const list = page.getByRole("combobox", { name: "Subtitles" });
  await list.selectOption("German");
  await expect(page.getByRole("alert")).toContainText("I can't read those subtitles.");
  await expect(list.locator("option:checked")).toHaveText("English");
  await button(page, "OK").click();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a film that can't be moved in says so with its controls", async ({ page }) => {
  await show(page, { can_seek: false, length: null, subtitles: [], track: null });
  await expect(page.getByRole("slider", { name: "Place in the video" })).toBeDisabled();
  await expect(button(page, "Back 10 seconds")).toBeDisabled();
  await expect(page.getByRole("combobox", { name: "Speed" })).toBeDisabled();
  await expect(page.getByRole("combobox", { name: "Subtitles" })).toHaveCount(0);
  for (const key of ["ArrowRight", "Home", "+", "s"]) await page.keyboard.press(key);
  await expect(said(page)).toHaveText("This video has no subtitles");
  expect(await asked(page, "video_seek")).toEqual([]);
  expect(await asked(page, "video_speed")).toEqual([]);
  expect(await asked(page, "video_subtitles")).toEqual([]);
});
