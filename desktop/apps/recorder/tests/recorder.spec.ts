// Voice recorder's page. The host's answers are canned (src/lib/mock-appbridge.ts
// replies); the real backend is Rust (desktop/apps/recorder/backend).
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, emitApp, mountApp, setReply } from "../../../ui/tests/harness";

const MICS = [
  { id: "alsa_input.pci", name: "Built-in microphone" },
  { id: "alsa_input.usb", name: "USB headset" },
];

const ITEMS = [
  { name: "Interview with Ana", seconds: 754, bytes: 3_000_000, made: 1_766_650_000 },
  { name: "Recording 1", seconds: 7, bytes: 40_000, made: 1_766_600_000 },
];

const VIEW = {
  consent: "allowed",
  microphones: MICS,
  microphone: null,
  recording: null,
  playing: null,
  recordings: ITEMS,
  recovered: [],
};

type View = typeof VIEW & Record<string, unknown>;

async function open(page: Page, view: Partial<View> = {}) {
  const v = { ...VIEW, ...view };
  await mountApp(page, "recorder", { replies: { recorder_view: v } });
  await page.getByRole("button", { name: "Record", exact: true }).waitFor();
}

const sent = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call);

test("first use asks for the microphone, in a part only the person can press", async ({ page }) => {
  await open(page, { consent: "ask", recordings: [] });
  const ask = page.getByRole("region", { name: "Let Voice recorder use the microphone?" });
  await expect(ask).toBeVisible();
  await expect(ask).toHaveAttribute("data-pap-see-only", "");
  await expect(page.getByRole("button", { name: "Record", exact: true })).toHaveAttribute("aria-disabled", "true");
  // Playwright won't press a button marked disabled; force the press to show it does nothing.
  await page.getByRole("button", { name: "Record", exact: true }).click({ force: true });
  expect(await sent(page, "recorder_start")).toEqual([]);

  await setReply(page, "recorder_allow", VIEW);
  await ask.getByRole("button", { name: "Allow" }).click();
  expect(await sent(page, "recorder_allow")).toEqual([{ call: "recorder_allow", args: { allow: true } }]);
  await expect(ask).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Record", exact: true })).not.toHaveAttribute("aria-disabled", "true");
});

test("turned down: it says where to allow it", async ({ page }) => {
  await open(page, { consent: "denied" });
  const ask = page.getByRole("region", { name: "The microphone is off for Voice recorder" });
  await expect(ask).toContainText("Settings, Apps");
  await expect(ask.getByRole("button", { name: "Allow the microphone" })).toBeVisible();
  await expect(ask.getByRole("button", { name: "Not now" })).toHaveCount(0);
});

test("record, see the level and the time, pause, stop", async ({ page }) => {
  await open(page);
  await setReply(page, "recorder_start", { ...VIEW, recording: { name: "Recording 2", seconds: 0, paused: false } });
  await page.getByRole("button", { name: "Record", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: "Recording" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Record", exact: true })).toHaveCount(0);
  await expect(page.getByRole("combobox", { name: "Microphone" })).toBeDisabled();

  await emitApp(page, { event: "recorder_level", data: { level: 62, seconds: 65 } });
  await expect(page.getByRole("meter", { name: "Microphone level" })).toHaveAttribute("aria-valuenow", "62");
  await expect(page.getByRole("timer")).toHaveText("1:05");
  await expect(page.getByRole("timer")).toHaveAccessibleName("Recorded 1 minute 5 seconds");

  await setReply(page, "recorder_pause", { ...VIEW, recording: { name: "Recording 2", seconds: 65, paused: true } });
  await page.getByRole("button", { name: "Pause", exact: true }).click();
  expect(await sent(page, "recorder_pause")).toEqual([{ call: "recorder_pause", args: { paused: true } }]);
  await expect(page.getByRole("button", { name: "Resume", exact: true })).toBeVisible();
  await expect(page.getByRole("meter", { name: "Microphone level" })).toHaveAttribute("aria-valuenow", "0");

  const saved = { name: "Recording 2", seconds: 65, bytes: 400_000, made: 1_766_660_000 };
  await setReply(page, "recorder_stop", { ...VIEW, recordings: [saved, ...ITEMS] });
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByRole("button", { name: "Record", exact: true })).toBeVisible();
  await expect(page.locator("li.item").first()).toHaveAttribute("data-name", "Recording 2");
  await expect(page.getByRole("timer")).toHaveText("0:00");
});

test("choose the microphone", async ({ page }) => {
  await open(page);
  const mic = page.getByRole("combobox", { name: "Microphone" });
  await expect(mic.locator("option")).toHaveText(["The computer's choice", "Built-in microphone", "USB headset"]);
  await setReply(page, "recorder_microphone", { ...VIEW, microphone: "alsa_input.usb" });
  await mic.selectOption({ label: "USB headset" });
  expect(await sent(page, "recorder_microphone")).toEqual([{ call: "recorder_microphone", args: { id: "alsa_input.usb" } }]);
  await expect(mic).toHaveValue("alsa_input.usb");
});

test("no microphone: it says so and Record is off", async ({ page }) => {
  await open(page, { microphones: [] });
  await expect(page.getByText("No microphone found.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Record", exact: true })).toHaveAttribute("aria-disabled", "true");
});

test("the list: newest first, with lengths read aloud; play, pause and the position", async ({ page }) => {
  await open(page);
  await expect(page.locator("li.item")).toHaveCount(2);
  await expect(page.locator("li.item").first()).toContainText("Interview with Ana");
  await expect(page.locator("li.item").first()).toContainText("12:34");
  await expect(page.locator("li.item").first().getByText("12 minutes 34 seconds")).toHaveCount(1);

  const playing = { name: "Interview with Ana", seconds: 0, length: 754, paused: false };
  await setReply(page, "recorder_play", { ...VIEW, playing });
  await page.getByRole("button", { name: "Play Interview with Ana" }).click();
  expect(await sent(page, "recorder_play")).toEqual([{ call: "recorder_play", args: { name: "Interview with Ana" } }]);
  await expect(page.getByRole("button", { name: "Pause Interview with Ana" })).toBeVisible();

  await page.getByRole("button", { name: /^Interview with Ana/ }).click();
  await emitApp(page, { event: "recorder_playing", data: { ...playing, seconds: 125 } });
  const where = page.getByRole("slider", { name: "Position in Interview with Ana" });
  await expect(where).toHaveValue("125");
  await expect(page.locator(".times")).toHaveText("2:05 / 12:34");

  await emitApp(page, { event: "recorder_played", data: { name: "Interview with Ana" } });
  await expect(page.getByRole("button", { name: "Play Interview with Ana" })).toBeVisible();
});

test("rename in place, and delete after asking", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: /^Recording 1/ }).click();
  await page.getByRole("button", { name: "Rename", exact: true }).click();
  const field = page.getByRole("textbox", { name: "New name for Recording 1" });
  await field.fill("Shopping list");
  await setReply(page, "recorder_rename", { ...VIEW, recordings: [ITEMS[0], { ...ITEMS[1], name: "Shopping list" }] });
  await field.press("Enter");
  expect(await sent(page, "recorder_rename")).toEqual([{ call: "recorder_rename", args: { name: "Recording 1", to: "Shopping list" } }]);
  await expect(page.locator('li.item[data-name="Shopping list"]')).toBeVisible();

  await page.getByRole("button", { name: /^Interview with Ana/ }).click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  const confirm = page.getByRole("group", { name: "Move Interview with Ana to the Trash?" });
  await confirm.getByRole("button", { name: "Cancel" }).click();
  expect(await sent(page, "recorder_delete")).toEqual([]);
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await setReply(page, "recorder_delete", { ...VIEW, recordings: [{ ...ITEMS[1], name: "Shopping list" }] });
  await confirm.getByRole("button", { name: "Move to Trash" }).click();
  expect(await sent(page, "recorder_delete")).toEqual([{ call: "recorder_delete", args: { name: "Interview with Ana" } }]);
  await expect(page.locator("li.item")).toHaveCount(1);
});

test("Escape leaves the name as it was", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: /^Recording 1/ }).click();
  await page.getByRole("button", { name: "Rename", exact: true }).click();
  const field = page.getByRole("textbox", { name: "New name for Recording 1" });
  await field.fill("Something else");
  await field.press("Escape");
  await expect(field).toHaveCount(0);
  expect(await sent(page, "recorder_rename")).toEqual([]);
});

test("a recording a crash left is named, and a failing microphone is said in words", async ({ page }) => {
  await open(page, { recovered: ["Recording 3 (recovered)"] });
  await expect(page.getByText("Kept after Voice recorder stopped unexpectedly: Recording 3 (recovered).")).toBeVisible();
  await emitApp(page, { event: "recorder_failed", data: { message: "The microphone stopped. What was recorded so far is kept." } });
  await expect(page.getByRole("alert")).toHaveText("The microphone stopped. What was recorded so far is kept.");
});

test("an empty list says where recordings go", async ({ page }) => {
  await open(page, { recordings: [] });
  await expect(page.getByText("Your recordings will be here, in the Recordings folder.")).toBeVisible();
});

test("no serious accessibility problems", async ({ page }) => {
  await open(page, { consent: "ask" });
  const r = await new AxeBuilder({ page }).analyze();
  const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id);
  expect(bad).toEqual([]);
});
