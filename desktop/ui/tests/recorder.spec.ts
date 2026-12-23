// Voice recorder. The host's answers are canned; the real one is app-host/src/apps/recorder.rs.
import { expect, type Page, test } from "@playwright/test";
import type { RecorderView } from "../src/gen/apps/RecorderView";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

const TALK = { id: 1, name: "Interview with Mira", ms: 83_400, made: Math.floor(Date.now() / 1000), rescued: false };
const IDEA = { id: 2, name: "Recording 2025-12-22 14.05.30", ms: 5_200, made: 1_766_412_330, rescued: false };
const IDLE: RecorderView = {
  now: "idle",
  ms: 0,
  mics: [
    { id: 52, name: "Built-in microphone" },
    { id: 60, name: "USB headset" },
  ],
  mic: 52,
  list: [TALK, IDEA],
  playing: null,
  problem: null,
};

async function open(page: Page, view: Partial<RecorderView> = {}, state: string | null = null) {
  const done = ["choose_mic", "start", "pause", "resume", "stop", "play", "stop_playing", "keep", "rename", "undo"];
  await mountApp(page, "recorder", {
    replies: {
      ...Object.fromEntries(done.map((c) => [`recorder_${c}`, null])),
      recorder_state: { ...IDLE, ...view },
      recorder_delete: { undo: true },
      app_ready: { state, launch: null },
    },
  });
  await page.setViewportSize({ width: 560, height: 664 });
  await expect(page.getByRole("timer")).toBeVisible();
}

/** The host says what there is now. It does so before it answers a call. */
async function tell(page: Page, view: Partial<RecorderView>) {
  await setReply(page, "recorder_state", { ...IDLE, ...view });
  await emitApp(page, { event: "recorder", data: { ...IDLE, ...view } });
}

const heard = (page: Page, ms: number, level: number) => emitApp(page, { event: "recorder_sound", data: { ms, level } });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const row = (page: Page, name: string) => page.getByRole("button", { name: new RegExp(`^${name}`) });
const says = (page: Page) => page.getByRole("region", { name: "New recording" }).getByRole("status");
const made = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call);
/** The host takes its time to answer this. */
const late = (page: Page, call: string) => page.evaluate((c) => void (window.__mockApp!.delays[c] = 300), call);
/** What was asked of the host, but for a look. */
const asked = async (page: Page) =>
  (await appCalls(page)).filter((c) => c.call.startsWith("recorder_") && c.call !== "recorder_state");

test("the microphone is off until Record is pressed, and the window says when it is on", async ({ page }) => {
  await open(page, { list: [] });
  await expect(says(page)).toHaveText("The microphone is off until you press Record.");
  await expect(page.getByText("Nothing is recorded yet.")).toBeVisible();
  expect(await asked(page)).toEqual([]);

  // With the keyboard alone: the same button goes on from Record to Pause to Resume.
  await button(page, "Record").press("Enter");
  await tell(page, { now: "recording" });
  await expect(says(page)).toHaveText("Recording. The microphone is on.");
  await expect(button(page, "Pause")).toBeFocused();
  await heard(page, 65_400, 42);
  await expect(page.getByRole("timer")).toHaveText("1:05");
  const meter = page.getByRole("meter", { name: "Sound level" });
  await expect(meter).toHaveAttribute("aria-valuenow", "42");

  await page.keyboard.press("Enter");
  await tell(page, { now: "paused", ms: 66_100 });
  await expect(says(page)).toHaveText("Paused. The microphone is off.");
  await expect(meter).toHaveAttribute("aria-valuetext", "The microphone is off");
  await expect(meter).toHaveAttribute("aria-valuenow", "0");
  await expect(page.getByRole("timer")).toHaveText("1:06");
  await button(page, "Resume").press("Enter");
  await tell(page, { now: "recording", ms: 66_100 });
  await page.keyboard.press("Tab");
  await expect(button(page, "Stop and save")).toBeFocused();
  await page.keyboard.press("Enter");
  await tell(page, { list: [TALK] });
  await expect(button(page, "Record")).toBeFocused();
  await expect(page.getByRole("timer")).toHaveText("0:00");
  await expect(row(page, TALK.name)).toHaveText(/Today, .*1:23/);
  const calls = (await asked(page)).map((c) => c.call);
  expect(calls).toEqual(["recorder_start", "recorder_pause", "recorder_resume", "recorder_stop"]);
});

test("a microphone that hears nothing at all is said", async ({ page }) => {
  await open(page, { now: "recording", ms: 60_000 });
  await heard(page, 60_100, 0);
  await heard(page, 65_000, 1);
  await expect(says(page)).toHaveText("Recording. The microphone is on.");
  await heard(page, 65_100, 0);
  await expect(says(page)).toContainText("it hears nothing");
  await heard(page, 65_200, 30);
  await expect(says(page)).toHaveText("Recording. The microphone is on.");
});

test("the microphone can be chosen, also while it records", async ({ page }) => {
  await open(page);
  const mic = page.getByRole("combobox", { name: "Microphone", exact: true });
  await expect(mic).toHaveValue("52");
  await expect(mic.getByRole("option")).toHaveText(["Built-in microphone", "USB headset"]);
  await tell(page, { now: "recording" });
  await mic.selectOption("USB headset");
  expect(await asked(page)).toEqual([{ call: "recorder_choose_mic", args: { mic: 60 } }]);
  await tell(page, { now: "recording", mic: 60 });
  await expect(mic).toHaveValue("60");

  const gone = "That microphone isn't connected any more. Choose another one.";
  await setReply(page, "recorder_choose_mic", { err: gone });
  await mic.selectOption("Built-in microphone");
  await expect(page.getByRole("alert")).toHaveText(gone);
  await expect(mic).toHaveValue("60");

  await tell(page, { mics: [], mic: null });
  await expect(mic).toBeDisabled();
  await expect(mic).toContainText("None was found");
  await tell(page, { mics: null, mic: null });
  await expect(mic).toContainText("The computer's own choice");
});

test("a recording plays on from where it was paused, and one at a time", async ({ page }) => {
  await open(page);
  await row(page, TALK.name).click();
  await expect(row(page, TALK.name)).toHaveAttribute("aria-expanded", "true");
  const place = page.getByRole("slider", { name: "Place in the recording" });
  await button(page, "Play").click();
  await tell(page, { playing: { id: 1, at: 0 } });
  await emitApp(page, { event: "recorder_played", data: { at: 5 } });
  await expect(place).toHaveValue("5");
  await expect(place).toHaveAttribute("aria-valuetext", "5 seconds of 1 minute 23 seconds");
  await button(page, "Pause").click();
  await tell(page, {});
  await expect(place).toHaveValue("5");
  await button(page, "Play").click();
  await tell(page, { playing: { id: 1, at: 5 } });
  await place.press("ArrowRight");
  // It comes to its end.
  await tell(page, {});
  await expect(place).toHaveValue("0");
  await place.press("ArrowRight");
  await expect(place).toHaveValue("1");
  await button(page, "Play").click();
  await tell(page, { playing: { id: 1, at: 1 } });
  await row(page, IDEA.name).click();
  await expect(row(page, TALK.name)).toHaveAttribute("aria-expanded", "false");
  expect(await asked(page)).toEqual([
    { call: "recorder_play", args: { id: 1, at: 0 } },
    { call: "recorder_stop_playing" },
    { call: "recorder_play", args: { id: 1, at: 5 } },
    { call: "recorder_play", args: { id: 1, at: 6 } },
    { call: "recorder_play", args: { id: 1, at: 1 } },
    { call: "recorder_stop_playing" },
  ]);
});

test("a page that comes back shows what goes on", async ({ page }) => {
  await open(page, { now: "paused", ms: 65_400, playing: { id: 2, at: 3 } });
  await expect(page.getByRole("timer")).toHaveText("1:05");
  await expect(row(page, IDEA.name)).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByRole("slider")).toHaveValue("3");
  await page.getByRole("list").getByRole("button", { name: "Pause" }).click();
  expect(await asked(page)).toEqual([{ call: "recorder_stop_playing" }]);
});

test("F2 renames, and Escape leaves the name as it was", async ({ page }) => {
  await open(page);
  await row(page, TALK.name).press("F2");
  const field = page.getByRole("textbox", { name: "New name" });
  await expect(field).toBeFocused();
  // All of the old name is chosen, so what is typed replaces it.
  await page.keyboard.type("Mira, part one");
  const taken = "There is a recording with that name already. Choose another name.";
  await setReply(page, "recorder_rename", { err: taken });
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toHaveText(taken);
  await expect(field).toHaveValue("Mira, part one");
  await setReply(page, "recorder_rename", null);
  await page.keyboard.press("Enter");
  await expect(row(page, TALK.name)).toBeFocused();
  await expect(field).toHaveCount(0);

  await page.keyboard.press("F2");
  await page.keyboard.type("Not this");
  await page.keyboard.press("Escape");
  await expect(row(page, TALK.name)).toBeFocused();
  await expect(field).toHaveCount(0);
  const call = { call: "recorder_rename", args: { id: 1, name: "Mira, part one" } };
  expect(await asked(page)).toEqual([call, call]);
});

test("a deleted recording can be brought back for ten seconds", async ({ page }) => {
  await open(page);
  await page.clock.install();
  await row(page, TALK.name).press("Delete");
  const toast = page.getByRole("status", { name: "Deleted" });
  await expect(toast).toContainText("Interview with Mira is in the Bin.");
  await expect(row(page, IDEA.name)).toBeFocused();
  await toast.getByRole("button", { name: "Undo" }).press("Enter");
  await expect(toast).toHaveCount(0);
  await expect(row(page, TALK.name)).toBeFocused();

  await page.keyboard.press("Delete");
  await expect(toast).toBeVisible();
  await page.clock.fastForward(9_000);
  await expect(toast).toBeVisible();
  await page.clock.fastForward(1_500);
  await expect(toast).toHaveCount(0);

  await setReply(page, "recorder_delete", { undo: false });
  await row(page, TALK.name).press("Delete");
  await expect(toast).toBeVisible();
  await expect(toast.getByRole("button")).toHaveCount(0);
  const remove = { call: "recorder_delete", args: { id: 1 } };
  expect(await asked(page)).toEqual([remove, { call: "recorder_undo" }, remove, remove]);
});

test("what a crash cut short is offered, with what is saved of it", async ({ page }) => {
  await open(page, { list: [{ ...TALK, rescued: true }, IDEA] });
  const offer = page.getByRole("region", { name: "Cut short" });
  await expect(offer).toContainText("Interview with Mira was cut short");
  await expect(offer).toContainText("saved: 1 minute 23 seconds.");
  await offer.getByRole("button", { name: "Listen" }).click();
  await expect(row(page, TALK.name)).toHaveAttribute("aria-expanded", "true");
  await offer.getByRole("button", { name: "Keep" }).click();
  await offer.getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("status", { name: "Deleted" })).toBeVisible();
  expect(await asked(page)).toEqual([
    { call: "recorder_play", args: { id: 1, at: 0 } },
    { call: "recorder_keep", args: { id: 1 } },
    { call: "recorder_delete", args: { id: 1 } },
  ]);
  await tell(page, {});
  await expect(offer).toHaveCount(0);
});

test("closing while it records asks first, and stops and saves", async ({ page }) => {
  await open(page, { now: "recording", ms: 5_000 });
  const close = () => emitApp(page, { event: "close_requested", data: { unsaved: 0 } });
  const ask = page.getByRole("alertdialog", { name: "Stop recording and close?" });
  const looks = (await made(page, "recorder_state")).length;
  await close();
  await expect(ask.getByRole("button", { name: "Stop and save" })).toBeFocused();
  // The host sees by this that the page isn't stuck.
  expect((await made(page, "recorder_state")).length).toBe(looks + 1);
  await page.keyboard.press("Escape");
  await expect(ask).toHaveCount(0);
  await close();
  await ask.getByRole("button", { name: "Don't close" }).click();
  await expect(ask).toHaveCount(0);
  expect(await asked(page)).toEqual([]);

  // Something went wrong with it, which the person should see.
  await close();
  await tell(page, { now: "recording", problem: "The disk is full." });
  await ask.getByRole("button", { name: "Stop and save" }).click();
  await expect(ask).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveText("The disk is full.");
  expect(await made(page, "app_request_close")).toHaveLength(0);

  await tell(page, { now: "recording" });
  await close();
  await ask.getByRole("button", { name: "Stop and save" }).click();
  await expect.poll(async () => (await made(page, "app_request_close")).length).toBe(1);
  expect(await asked(page)).toEqual([{ call: "recorder_stop" }, { call: "recorder_stop" }]);

  // The question goes when there is nothing left to ask.
  await close();
  await expect(ask).toBeVisible();
  await tell(page, {});
  await expect(ask).toHaveCount(0);
});

test("an old error doesn't hide that the recording stopped", async ({ page }) => {
  await open(page, { now: "recording" });
  const hears = "Pause or stop the recording first.";
  await setReply(page, "recorder_play", { err: hears });
  await row(page, TALK.name).click();
  await button(page, "Play").click();
  await expect(page.getByRole("alert")).toHaveText(hears);
  await tell(page, { now: "recording", ms: 5_000 });
  await expect(page.getByRole("alert")).toHaveText(hears);
  await tell(page, { problem: "The disk is full, so the recording stopped." });
  await expect(page.getByRole("alert")).toHaveText("The disk is full, so the recording stopped.");
});

test("Delete held down deletes one recording", async ({ page }) => {
  await open(page);
  await row(page, TALK.name).focus();
  await page.keyboard.down("Delete");
  await expect(row(page, IDEA.name)).toBeFocused();
  await page.keyboard.down("Delete");
  await page.keyboard.down("Delete");
  await page.keyboard.up("Delete");
  await late(page, "recorder_delete");
  await page.keyboard.press("Delete");
  await page.keyboard.press("Delete");
  await expect(page.getByRole("status", { name: "Deleted" })).toContainText(IDEA.name);
  const remove = (id: number) => ({ call: "recorder_delete", args: { id } });
  expect(await asked(page)).toEqual([remove(1), remove(2)]);
});

test("the microphone is only said to be off once it is", async ({ page }) => {
  await open(page, { now: "recording" });
  await late(page, "recorder_pause");
  await button(page, "Pause").click();
  await expect(says(page)).toHaveText("Pausing…");
  await tell(page, { now: "paused" });
  await expect(says(page)).toHaveText("Paused. The microphone is off.");
});

test("the keyboard keeps its place after Keep, and when a recording stops by itself", async ({ page }) => {
  await open(page, { list: [{ ...TALK, rescued: true }, IDEA] });
  await late(page, "recorder_keep");
  await button(page, "Keep").press("Enter");
  await tell(page, {});
  await expect(row(page, TALK.name)).toBeFocused();

  await tell(page, { now: "recording" });
  await button(page, "Stop and save").focus();
  await tell(page, { problem: "The disk is full." });
  await expect(button(page, "Record")).toBeFocused();

  await tell(page, { now: "recording" });
  await row(page, IDEA.name).focus();
  await tell(page, {});
  await expect(button(page, "Record")).toBeVisible();
  await expect(row(page, IDEA.name)).toBeFocused();
});

test("a half-typed name is still there when the page comes back", async ({ page }) => {
  await open(page);
  await row(page, IDEA.name).press("F2");
  const field = page.getByRole("textbox", { name: "New name" });
  await field.fill("Song for");
  const kept = async () => (await made(page, "app_save_state")).at(-1) as { args: { state: string } } | undefined;
  await expect.poll(async () => (await kept())?.args.state).toContain("Song for");
  const { state } = (await kept())!.args;

  await open(page, {}, state);
  await expect(field).toHaveValue("Song for");
  await expect(field).toBeFocused();
  await page.keyboard.type(" Mira");
  await expect(field).toHaveValue("Song for Mira");
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await kept())?.args.state).toBe("");

  // What can't be read is nothing to fail on.
  await open(page, {}, "{");
  await expect(row(page, IDEA.name)).toHaveAttribute("aria-expanded", "false");
});

test("microphones are looked for when the person goes to the list", async ({ page }) => {
  await open(page);
  const looks = async () => (await made(page, "recorder_state")).length;
  const before = await looks();
  await page.getByRole("combobox", { name: "Microphone", exact: true }).focus();
  await expect.poll(looks).toBeGreaterThan(before);
});

test("what goes wrong is said until the next try", async ({ page }) => {
  const alert = page.getByRole("alert");
  await open(page, { problem: "The disk is full." });
  await expect(alert).toHaveText("The disk is full.");
  await tell(page, {});
  await expect(alert).toHaveCount(0);
  const none = "No microphone was found. Connect one, then try again.";
  await setReply(page, "recorder_start", { err: none });
  await button(page, "Record").click();
  await expect(alert).toHaveText(none);
  await setReply(page, "recorder_start", null);
  await button(page, "Record").click();
  await expect(alert).toHaveCount(0);

  await setReply(page, "recorder_state", { err: "Voice recorder stopped working." });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(alert).toHaveText("Voice recorder stopped working.");
});

test("a name is only ever text", async ({ page }) => {
  await open(page, { list: [{ ...TALK, name: "<img src=x>", rescued: true }] });
  await expect(row(page, "<img src=x>")).toBeVisible();
  await expect(page.locator("img")).toHaveCount(0);
});

for (const { how, size, scale } of [
  // WebKit draws the whole page twice as large then, so it has half the room.
  { how: "with text at 200 %, as WebKit zooms it", size: { width: 280, height: 332 }, scale: 1 },
  { how: "with text at 200 %, from the text scale", size: { width: 560, height: 664 }, scale: 2 },
]) {
  test(`nothing is cut off ${how}`, async ({ page }) => {
    const name = "The Donaudampfschifffahrtsgesellschaftskapitän and his long, long story";
    const list = [{ ...TALK, name, rescued: true }, IDEA];
    await open(page, { now: "recording", ms: 3_725_000, mics: [{ id: 52, name }], list, problem: "Something to say." });
    await page.setViewportSize(size);
    await page.evaluate((s) => document.documentElement.style.setProperty("--text-scale", String(s)), scale);
    const cutOff = () =>
      page.evaluate(() => {
        const wide = document.documentElement.clientWidth;
        const bad = [...document.querySelectorAll("main, main *:not(.sr, option)")].filter((el) => {
          const { left, right } = el.getBoundingClientRect();
          const cuts = getComputedStyle(el).overflowX !== "visible" && !el.matches("input, select");
          return left < 0 || right > wide + 0.5 || (cuts && el.scrollWidth > el.clientWidth);
        });
        return bad.map((el) => `${el.tagName} ${el.className} ${el.textContent?.slice(0, 30)}`);
      });
    await expect(page.getByRole("timer")).toHaveText("1:02:05");
    await row(page, "The Donau").click();
    expect(await cutOff()).toEqual([]);
    await button(page, "Rename").click();
    await expect(page.getByRole("textbox", { name: "New name" })).toBeInViewport();
    expect(await cutOff()).toEqual([]);
    await button(page, "Cancel").click();
    await page.getByRole("list").getByRole("button", { name: "Delete" }).click();
    await expect(page.getByRole("button", { name: "Undo" })).toBeInViewport();
    expect(await cutOff()).toEqual([]);
    await emitApp(page, { event: "close_requested", data: { unsaved: 0 } });
    await expect(page.getByRole("button", { name: "Don't close" })).toBeInViewport({ ratio: 1 });
    expect(await cutOff()).toEqual([]);
  });
}
