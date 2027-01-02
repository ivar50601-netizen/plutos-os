// Music's library (#483): when it lists only some of the songs that match, it
// says how many there are in all and how to find the others.
import { expect, test } from "@playwright/test";
import { setReply } from "./harness";
import { openMusic, PLAYER } from "./music-view";

test.beforeEach(async ({ page }) => {
  await openMusic(page);
});

test("the library says how many songs it doesn't show, and how to find them", async ({ page }) => {
  await page.getByRole("tab", { name: "Library" }).click();
  await expect(page.getByRole("list", { name: "Songs" }).getByRole("listitem")).toHaveCount(4);
  const more = page.locator(".mu-more");
  await expect(more).toHaveCount(0);
  await setReply(page, "music_search", { items: PLAYER.queue, total: 150, scan: PLAYER.scan });
  const search = page.getByRole("searchbox", { name: "Search your music" });
  await search.fill("a");
  await expect(more).toHaveText("Showing 4 of 150 songs that match. Add a word to find fewer.");
  await search.fill("");
  await expect(more).toHaveText("Showing 4 of 150 songs. Search to find the others.");
});
