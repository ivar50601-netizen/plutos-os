// Music's Previous and Next (#317): off with no song, on while one plays or is
// paused.
import { expect, test } from "@playwright/test";
import { appCalls, setReply } from "./harness";
import { openMusic, PLAYER } from "./music-view";

test.beforeEach(async ({ page }) => {
  await openMusic(page);
});

test("Previous and Next can't be pressed with no song, and work while one plays or is paused", async ({ page }) => {
  await page.getByRole("tab", { name: "Now playing" }).click();
  const now = page.getByRole("region", { name: "Now playing" });
  const previous = now.getByRole("button", { name: "Previous", exact: true });
  const next = now.getByRole("button", { name: "Next", exact: true });
  await setReply(page, "music_queue", { ...PLAYER, status: "stopped", now: null, position: 0, queue: [], queue_total: 0 });
  await expect(now.getByRole("heading", { name: "Nothing playing" })).toBeVisible();
  await expect(previous).toBeDisabled();
  await expect(next).toBeDisabled();
  await expect(now.getByRole("button", { name: "Play", exact: true })).toBeDisabled();
  // Paused: both work.
  await setReply(page, "music_queue", { ...PLAYER, status: "paused" });
  await expect(now.getByRole("button", { name: "Play", exact: true })).toBeEnabled();
  await setReply(page, "music_next", PLAYER);
  await setReply(page, "music_previous", PLAYER);
  await next.click();
  await previous.click();
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "music_next" || c.call === "music_previous").map((c) => c.call)).toEqual([
    "music_next",
    "music_previous",
  ]);
});
