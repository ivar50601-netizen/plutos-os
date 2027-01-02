// Music says one song as one (#316): in a mix, and while the folder is looked
// through.
import { expect, test } from "@playwright/test";
import { setReply } from "./harness";
import { openMusic, PLAYER } from "./music-view";

test.beforeEach(async ({ page }) => {
  await openMusic(page);
});

test("one song is said as one: in a mix, and while the folder is looked through", async ({ page }) => {
  await setReply(page, "music_queue", { ...PLAYER, scan: { running: true, seen: 1, cancelled: false } });
  await expect(page.locator(".mu-scan")).toHaveText("Looking through 1 song…");
  const mix = (name: string, title: string, count: number) => ({ name, title, count, note: "Made on this device" });
  await setReply(page, "music_mixes", { mixes: [mix("new", "New this month", 1), mix("most", "Played most", 20)], scan: PLAYER.scan });
  // The look ends, and the mixes are asked for again.
  await setReply(page, "music_queue", PLAYER);
  const tiles = page.getByRole("list", { name: "Mixes" }).locator(".mu-tile-n");
  await expect(tiles).toHaveText(["1 song", "20 songs"]);
});
