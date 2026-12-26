// What Photos shows in its tests: two months of photos, whose pictures are the
// wallpapers the shell brings (the harness serves those).
import type { Page } from "@playwright/test";
import { mountApp } from "./harness";

const PICTURES = ["dawn", "sunrise", "monsoon", "night"];
const thumb = (i: number) => `/wallpaper/thumbs/${PICTURES[i % PICTURES.length]}.jpg`;
const SCAN = { running: false, done: 0, total: 0, cancelled: false };

/** 24 photos of December 2026 and 36 of November, newest first; the second has no date. */
export const PHOTOS = Array.from({ length: 60 }, (_, i) => ({
  id: i + 1,
  w: 1600,
  h: 1100,
  taken: i === 1 ? null : (i < 24 ? Date.UTC(2026, 11, 24 - i, 12) : Date.UTC(2026, 10, 30, 0, -60 * i)) / 1000,
  name: `Photo ${i + 1}.jpg`,
  thumb: thumb(i),
}));

export async function openPhotos(page: Page) {
  await mountApp(page, "photos", {
    replies: {
      photos_groups: {
        by: "month",
        places_available: true,
        total: PHOTOS.length,
        groups: [
          { key: "month:December 2026", title: "December 2026", count: 24, cover: 1, cover_thumb: thumb(0) },
          { key: "month:November 2026", title: "November 2026", count: 36, cover: 25, cover_thumb: thumb(1) },
        ],
        scan: SCAN,
      },
      photos_list: { items: PHOTOS, total: PHOTOS.length, scan: SCAN },
    },
  });
  await page.getByRole("button", { name: "Photo 1.jpg" }).waitFor();
}

/** Every picture in view is drawn (a golden taken before is never twice the same). */
export async function drawn(page: Page) {
  await page.evaluate(() => Promise.all([...document.images].map((i) => i.decode())));
}
