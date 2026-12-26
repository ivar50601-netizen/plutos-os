// Music as a white window (board PvMusic): the pages in the middle at the top,
// the song that plays with its queue under it, and Play / Pause at the bottom.
import { expect, test } from "@playwright/test";
import { appCalls } from "./harness";
import { openMusic } from "./music-view";

const AGAIN = "Look through the Music folder again";

test.beforeEach(async ({ page }) => {
  await openMusic(page);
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
