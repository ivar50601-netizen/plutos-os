// What Music shows in its tests: the drawing's four songs (board PvMusic), the
// first one playing.
import type { Page } from "@playwright/test";
import { mountApp } from "./harness";

const SCAN = { running: false, seen: 0, cancelled: false };
const SONGS = [
  ["First light", 222],
  ["Warm bread", 245],
  ["Mill Street", 178],
  ["Slow rain", 311],
].map(([title, duration], i) => ({ id: i + 1, title, artist: "Demo artist", album: "Morning mix", duration, art: "/wallpaper/thumbs/sunrise.jpg" }));

export const PLAYER = {
  status: "playing",
  now: SONGS[0],
  position: 71,
  volume: 80,
  shuffle: false,
  repeat: "off",
  index: 0,
  queue: SONGS,
  queue_total: SONGS.length,
  scan: SCAN,
};

export async function openMusic(page: Page) {
  const mix = (name: string, title: string, count: number) => ({ name, title, count, note: "Made on this device" });
  await mountApp(page, "music", {
    replies: {
      music_queue: PLAYER,
      music_mixes: { mixes: [mix("new", "New this month", 12), mix("most", "Played most", 20), mix("rest", "Not heard lately", 0)], scan: SCAN },
      music_search: { items: SONGS, total: SONGS.length, scan: SCAN },
      music_rescan: null,
      music_shuffle: { ...PLAYER, shuffle: true },
    },
  });
  await page.getByRole("list", { name: "Mixes" }).waitFor();
  await page.getByRole("button", { name: "Open now playing" }).waitFor();
}
