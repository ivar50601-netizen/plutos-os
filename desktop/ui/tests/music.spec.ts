// Music as a white window (board PvMusic): the pages in the middle at the top,
// the song that plays with its queue under it, and Play / Pause at the bottom.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, setReply } from "./harness";
import { openMusic, PLAYER } from "./music-view";

const AGAIN = "Look through the Music folder again";

// An error on the page fails the test, though what it checks still shows.
let pageErrors: string[] = [];
test.beforeEach(async ({ page }) => {
  pageErrors = [];
  page.on("pageerror", (e) => pageErrors.push(e.message));
  await openMusic(page);
});
test.afterEach(() => {
  expect(pageErrors).toEqual([]);
});

test("looking through the Music folder again is in the More menu, on every page", async ({ page }) => {
  await expect(page.getByText(AGAIN)).toHaveCount(0);
  for (const tab of ["Mixes", "Library", "Now playing"]) {
    await page.getByRole("tab", { name: tab }).click();
    await page.getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menuitem", { name: AGAIN })).toBeFocused();
    await page.keyboard.press("Escape");
  }
  await page.getByRole("button", { name: "More", exact: true }).press("Enter");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "music_rescan")).toHaveLength(1);
});

test("Now playing: the queue with each song's length, and every control", async ({ page }) => {
  await page.getByRole("tab", { name: "Now playing" }).click();
  const now = page.getByRole("region", { name: "Now playing" });
  await expect(now.getByRole("heading", { name: "First light" })).toBeVisible();
  await expect(now).toContainText("4 songs, 16 minutes");
  await expect(now.getByRole("list", { name: "Queue" }).locator(".mu-song-len")).toHaveText(["3:42", "4:05", "2:58", "5:11"]);
  for (const name of ["Shuffle", "Previous", "Pause", "Next", "Repeat off"]) {
    await expect(now.getByRole("button", { name, exact: true })).toBeVisible();
  }
  await expect(now.getByRole("slider", { name: "Seek" })).toBeVisible();
  await expect(now.getByRole("slider", { name: "Volume" })).toBeVisible();
  // Pause is in the middle of the window.
  const box = (await now.getByRole("button", { name: "Pause" }).boundingBox())!;
  expect(Math.abs(box.x + box.width / 2 - 480)).toBeLessThanOrEqual(2);
  await now.getByRole("button", { name: "Shuffle" }).click();
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "music_shuffle")).toEqual([{ call: "music_shuffle", args: { on: true } }]);
});

test("golden music-now", async ({ page }) => {
  await page.getByRole("tab", { name: "Now playing" }).click();
  await expect(page.getByRole("button", { name: "Pause" })).toBeVisible();
  await page.evaluate(() => Promise.all([...document.images].map((i) => i.decode())));
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("music-now.png");
});

test("golden music-mixes", async ({ page }) => {
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("music-mixes.png");
});

const callsOf = async (page: Page, ...names: string[]) => (await appCalls(page)).filter((c) => names.includes(c.call));

test("the arrow keys go between the pages, and round from the last to the first", async ({ page }) => {
  const tab = (name: string) => page.getByRole("tab", { name });
  await tab("Mixes").focus();
  for (const [key, name] of [
    ["ArrowRight", "Library"],
    ["ArrowRight", "Now playing"],
    ["ArrowRight", "Mixes"],
    ["ArrowLeft", "Now playing"],
  ] as const) {
    await page.keyboard.press(key);
    await expect(tab(name)).toBeFocused();
    await expect(tab(name)).toHaveAttribute("aria-selected", "true");
  }
  await expect(page.getByRole("region", { name: "Now playing" })).toBeVisible();
});

test("the library: a search with no match says so, and pressing a song plays it by its number", async ({ page }) => {
  await page.getByRole("tab", { name: "Library" }).click();
  const songs = page.getByRole("list", { name: "Songs" });
  // The host answers with what plays now, as it always does.
  const mill = { ...PLAYER, now: PLAYER.queue[2], index: 2, position: 0 };
  await setReply(page, "music_play", mill);
  await songs.getByRole("button", { name: /^Mill Street/ }).click();
  await expect.poll(() => callsOf(page, "music_play")).toEqual([{ call: "music_play", args: { track: 3 } }]);
  // Set only now: the page asks where things are every second, and its next answer agrees.
  await setReply(page, "music_queue", mill);
  await expect(page.getByRole("button", { name: "Open now playing" }).locator(".mu-song-title")).toHaveText("Mill Street");
  await setReply(page, "music_search", { items: [], total: 0, scan: PLAYER.scan });
  await page.getByRole("searchbox", { name: "Search your music" }).fill("no such song");
  await expect(page.getByRole("status").filter({ hasText: "Nothing matches that." })).toBeVisible();
  await expect(songs).toHaveCount(0);
  expect((await callsOf(page, "music_search")).at(-1)).toEqual({ call: "music_search", args: { query: "no such song" } });
});

test("Pause and Play send their calls, and a refusal shows with OK", async ({ page }) => {
  await page.getByRole("tab", { name: "Now playing" }).click();
  const now = page.getByRole("region", { name: "Now playing" });
  const paused = { ...PLAYER, status: "paused" };
  // The page asks where things are every second: what it is told changes only after each
  // press, and the checks wait for the next answer to agree.
  await setReply(page, "music_pause", paused);
  await now.getByRole("button", { name: "Pause", exact: true }).click();
  await setReply(page, "music_queue", paused);
  await expect(now.getByRole("button", { name: "Play", exact: true })).toBeVisible();
  await setReply(page, "music_resume", PLAYER);
  await now.getByRole("button", { name: "Play", exact: true }).click();
  await setReply(page, "music_queue", PLAYER);
  await expect(now.getByRole("button", { name: "Pause", exact: true })).toBeVisible();
  expect((await callsOf(page, "music_pause", "music_resume")).map((c) => c.call)).toEqual(["music_pause", "music_resume"]);
  // The host says no: its words show, with OK to put them away.
  await setReply(page, "music_pause", { err: "That song can't be played." });
  await now.getByRole("button", { name: "Pause", exact: true }).click();
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("That song can't be played.");
  await alert.getByRole("button", { name: "OK" }).click();
  await expect(alert).toHaveCount(0);
});

test("no serious or critical axe finding on any page", async ({ page }) => {
  for (const name of ["Mixes", "Library", "Now playing"]) {
    await page.getByRole("tab", { name }).click();
    await expect(page.getByRole("tab", { name })).toHaveAttribute("aria-selected", "true");
    await expect(page.locator("#mu-panel > *").first()).toBeVisible();
    const r = await new AxeBuilder({ page }).analyze();
    const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => `${name}: ${v.id}`);
    expect(bad).toEqual([]);
  }
});
