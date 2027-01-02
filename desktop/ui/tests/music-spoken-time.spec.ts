// Music's seek slider (#315): what a screen reader hears says hours in a long
// recording, and minutes and seconds in a song.
import { expect, test } from "@playwright/test";
import { setReply } from "./harness";
import { openMusic, PLAYER } from "./music-view";

test.beforeEach(async ({ page }) => {
  await openMusic(page);
});

test("the seek slider says hours in a long recording, and minutes and seconds in a song", async ({ page }) => {
  await page.getByRole("tab", { name: "Now playing" }).click();
  const seek = page.getByRole("slider", { name: "Seek" });
  await expect(seek).toHaveAttribute("aria-valuetext", "1 minute 11 seconds of 3 minutes 42 seconds");
  const long = { ...PLAYER.now, id: 9, title: "A long talk", duration: 3725 };
  await setReply(page, "music_queue", { ...PLAYER, now: long, position: 3600, queue: [long], queue_total: 1 });
  await expect(seek).toHaveAttribute("aria-valuetext", "1 hour of 1 hour 2 minutes 5 seconds");
});
