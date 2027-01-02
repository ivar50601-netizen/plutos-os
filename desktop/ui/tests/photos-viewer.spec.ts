// The Photos viewer: opening a photo and its keys, Delete and Save a copy
// (#314), what a screen reader hears after a move (#319), the editor staying on
// its photo after Save a copy (#485), and every edge of a zoomed photo in reach
// (#318). Also the empty library (#314).
import { expect, test, type Page } from "@playwright/test";
import { appCalls, mountApp, setReply } from "./harness";
import { openPhotos, PHOTOS } from "./photos-view";

/** What the host says when a photo is opened: the first one, full size. */
const OPEN = { id: 1, name: "Photo 1.jpg", w: 1600, h: 1100, taken: null, place: null, size: 1_200_000, view: "/wallpaper/thumbs/dawn.jpg" };
const callsOf = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name).map((c) => c.args);

test.beforeEach(async ({ page }) => {
  await openPhotos(page);
});

test("an empty library says where photos come from", async ({ page }) => {
  const scan = { running: false, done: 0, total: 0, cancelled: false };
  await mountApp(page, "photos", {
    replies: {
      photos_groups: { by: "month", places_available: true, total: 0, groups: [], scan },
      photos_list: { items: [], total: 0, scan },
    },
  });
  await expect(page.getByText("No photos yet. Photos in your Pictures folder show up here, and so do the ones the Camera takes.")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Photo / })).toHaveCount(0);
});

test("a photo opens, and the viewer's keys move, zoom, show its details and go back", async ({ page }) => {
  await setReply(page, "photos_open", OPEN);
  await page.getByRole("button", { name: "Photo 2.jpg" }).click();
  const count = page.locator(".ph-count");
  await expect(count).toHaveText("2 of 60");
  await expect.poll(() => callsOf(page, "photos_open")).toEqual([{ id: 2 }]);
  await page.keyboard.press("ArrowRight");
  await expect(count).toHaveText("3 of 60");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  await expect(count).toHaveText("1 of 60");
  // + and - zoom, 0 puts it back.
  const zoomOut = page.getByRole("button", { name: "Zoom out" });
  const zoomIn = page.getByRole("button", { name: "Zoom in" });
  await expect(zoomOut).toBeDisabled();
  for (let i = 0; i < 4; i++) await page.keyboard.press("+");
  await expect(zoomIn).toBeDisabled();
  await page.keyboard.press("-");
  await expect(zoomIn).toBeEnabled();
  await expect(zoomOut).toBeEnabled();
  await page.keyboard.press("0");
  await expect(zoomOut).toBeDisabled();
  // i shows the details and hides them again.
  const about = page.getByRole("definition").filter({ hasText: "×" });
  await page.keyboard.press("i");
  await expect(about).toHaveText("1600 × 1100, 1.2 MB");
  await page.keyboard.press("i");
  await expect(about).toHaveCount(0);
  // Esc is back to the library.
  await page.keyboard.press("Escape");
  await expect(count).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Photo 1.jpg" })).toBeVisible();
});

test("Delete moves the open photo to the Bin and says how to get it back", async ({ page }) => {
  await setReply(page, "photos_open", OPEN);
  await setReply(page, "photos_delete", null);
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  await expect(page.getByRole("button", { name: "Delete", exact: true })).toBeEnabled();
  await page.keyboard.press("Delete");
  await expect.poll(() => callsOf(page, "photos_delete")).toEqual([{ id: 1 }]);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("status").filter({ hasText: "is in the Bin" })).toContainText(
    "Photo 1.jpg is in the Bin. To get it back, open the Bin in Files.",
  );
});

test("the editor saves a copy with the edits made, and says so", async ({ page }) => {
  await setReply(page, "photos_open", OPEN);
  await setReply(page, "photos_edit_preview", { preview: "/wallpaper/thumbs/dawn.jpg" });
  await setReply(page, "photos_edit_save", { name: "Photo 1 (edited).jpg" });
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  await page.getByRole("button", { name: "Edit", exact: true }).click();
  await page.getByRole("button", { name: "Rotate right" }).click();
  await page.getByRole("button", { name: "Save a copy" }).click();
  await expect(page.getByText("Saved as Photo 1 (edited).jpg. The original is untouched.")).toBeVisible();
  expect(await callsOf(page, "photos_edit_save")).toEqual([
    { id: 1, edits: { rotate_quarters: 1, crop: null, brightness: 0, contrast: 0, saturation: 0, auto: false } },
  ]);
});

test("the viewer says which photo is showing after a move, once", async ({ page }) => {
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  const said = page.locator('.ph-viewer [aria-live="polite"]');
  await expect(said).toHaveCount(1);
  await expect(said).toHaveText("");
  await page.keyboard.press("ArrowRight");
  await expect(said).toHaveText("Photo 2.jpg, 2 of 60");
  await page.keyboard.press("ArrowRight");
  await expect(said).toHaveText("Photo 3.jpg, 3 of 60");
  await page.keyboard.press("ArrowLeft");
  await expect(said).toHaveText("Photo 2.jpg, 2 of 60");
});

test("the viewer says a photo again only when it moves to another, not when the list grows", async ({ page }) => {
  await setReply(page, "photos_open", OPEN);
  await setReply(page, "photos_edit_preview", { preview: "/wallpaper/thumbs/dawn.jpg" });
  await setReply(page, "photos_edit_save", { name: "Photo 1 (edited).jpg" });
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  const said = page.locator('.ph-viewer [aria-live="polite"]');
  await page.keyboard.press("ArrowRight");
  await expect(said).toHaveText("Photo 2.jpg, 2 of 60");
  await page.keyboard.press("ArrowLeft");
  await expect(said).toHaveText("Photo 1.jpg, 1 of 60");
  // A saved copy is listed first: the photo shown is now second of 61, but it is the same photo.
  await page.getByRole("button", { name: "Rotate", exact: true }).click();
  const copy = { ...PHOTOS[0]!, id: 61, name: "Photo 1 (edited).jpg" };
  await setReply(page, "photos_list", { items: [copy, ...PHOTOS], total: 61, scan: { running: false, done: 0, total: 0, cancelled: false } });
  await page.getByRole("button", { name: "Save a copy" }).click();
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "photos_list").length, { timeout: 5000 }).toBeGreaterThan(2);
  await page.getByRole("button", { name: "Back to photo" }).click();
  await expect(page.locator(".ph-count")).toHaveText("2 of 61");
  await expect(said).toHaveText("Photo 1.jpg, 1 of 60");
});

test("after Save a copy, the editor stays on the photo it has, though the copy comes before it", async ({ page }) => {
  await setReply(page, "photos_open", { id: 1, name: "Photo 1.jpg", w: 1600, h: 1100, taken: null, place: null, size: 1_200_000, view: "/wallpaper/thumbs/dawn.jpg" });
  await setReply(page, "photos_edit_preview", { preview: "/wallpaper/thumbs/dawn.jpg" });
  await setReply(page, "photos_edit_save", { name: "Photo 1 (edited).jpg" });
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  await page.getByRole("button", { name: "Rotate", exact: true }).click();
  // The host lists the copy first, as it sorts newest first.
  const copy = { ...PHOTOS[0]!, id: 61, name: "Photo 1 (edited).jpg" };
  await setReply(page, "photos_list", { items: [copy, ...PHOTOS], total: 61, scan: { running: false, done: 0, total: 0, cancelled: false } });
  await page.getByRole("button", { name: "Save a copy" }).click();
  await expect(page.getByText("Saved as Photo 1 (edited).jpg. The original is untouched.")).toBeVisible();
  // The look through the folder ends and the list is asked for again.
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "photos_list").length, { timeout: 5000 }).toBeGreaterThan(2);
  await page.waitForTimeout(500);
  const opened = async () => (await appCalls(page)).filter((c) => c.call === "photos_open").map((c) => (c.args as { id: number }).id);
  expect(await opened()).not.toContain(61);
  await expect(page.getByText("Saved as Photo 1 (edited).jpg. The original is untouched.")).toBeVisible();
  await page.getByRole("button", { name: "Back to photo" }).click();
  await expect(page.locator(".ph-count")).toHaveText("2 of 61");
  expect(await opened()).not.toContain(61);
});

test("a zoomed photo can be scrolled to all four edges, and zooming in keeps the middle", async ({ page }) => {
  await setReply(page, "photos_open", { id: 1, name: "Photo 1.jpg", w: 3840, h: 2160, taken: null, place: null, size: 1_200_000, view: "/__harness/wallpaper.jpg" });
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  const photo = page.getByRole("img", { name: "Photo 1.jpg" });
  await photo.evaluate((i: HTMLImageElement) => i.decode());
  const frame = page.locator(".ph-frame");
  const rect = (sel: string) => page.locator(sel).evaluate((el) => el.getBoundingClientRect().toJSON() as DOMRect);
  for (const steps of [1, 2, 3, 4]) {
    await page.keyboard.press("0");
    for (let i = 0; i < steps; i++) await page.keyboard.press("+");
    // The middle of the photo is in the middle of the view.
    await expect.poll(async () => {
      const [f, p] = [await rect(".ph-frame"), await rect(".ph-view")];
      return Math.round(Math.abs(f.x + f.width / 2 - (p.x + p.width / 2)) + Math.abs(f.y + f.height / 2 - (p.y + p.height / 2)));
    }).toBeLessThanOrEqual(2);
    await frame.evaluate((el) => el.scrollTo(0, 0));
    let [f, p] = [await rect(".ph-frame"), await rect(".ph-view")];
    expect(p.width).toBeGreaterThan(f.width);
    expect(p.x).toBeGreaterThanOrEqual(f.x - 0.5);
    expect(p.y).toBeGreaterThanOrEqual(f.y - 0.5);
    await frame.evaluate((el) => el.scrollTo(el.scrollWidth, el.scrollHeight));
    [f, p] = [await rect(".ph-frame"), await rect(".ph-view")];
    expect(p.x + p.width).toBeLessThanOrEqual(f.x + f.width + 0.5);
    expect(p.y + p.height).toBeLessThanOrEqual(f.y + f.height + 0.5);
  }
});
