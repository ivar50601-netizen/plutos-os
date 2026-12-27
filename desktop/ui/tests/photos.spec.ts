// Photos as a white window (board PvPhotos): a month over the photos, with no
// bar on top; by month or by place, and the note about edits, beside them.
import { expect, test } from "@playwright/test";
import { appCalls, setReply } from "./harness";
import { drawn, openPhotos } from "./photos-view";

test.beforeEach(async ({ page }) => {
  await openPhotos(page);
});

test("the month over the photos follows what is in view", async ({ page }) => {
  const heading = page.getByRole("heading", { level: 2 });
  await expect(heading).toHaveText("December 2026");
  const grid = page.getByRole("region", { name: "Photos" });
  await grid.evaluate((el) => el.scrollTo(0, el.scrollHeight));
  await expect(heading).toHaveText("November 2026");
  await grid.evaluate((el) => el.scrollTo(0, 0));
  await expect(heading).toHaveText("December 2026");
});

test("a group's name is the heading, and both ways of grouping are there", async ({ page }) => {
  const heading = page.getByRole("heading", { level: 2 });
  const groups = page.getByRole("navigation", { name: "Groups" });
  await groups.getByRole("button", { name: /^November 2026/ }).click();
  await expect(heading).toHaveText("November 2026");
  const by = page.getByRole("radiogroup", { name: "Group photos by" });
  await expect(by.getByRole("radio", { name: "By month" })).toBeChecked();
  await by.getByRole("radio", { name: "By place" }).click();
  await expect(by.getByRole("radio", { name: "By place" })).toBeChecked();
  await expect(heading).toHaveText("All photos");
  expect((await appCalls(page)).filter((c) => c.call === "photos_groups").at(-1)).toEqual({ call: "photos_groups", args: { by: "place" } });
  await expect(page.getByText("Edits happen on this device")).toBeVisible();
});

test("the arrow keys move by the columns the window has", async ({ page }) => {
  await page.getByRole("button", { name: "Photo 1.jpg" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("button", { name: "Photo 2.jpg" })).toBeFocused();
  // Four in a row at this size: one down from the second is the sixth.
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("button", { name: "Photo 6.jpg" })).toBeFocused();
});

test("golden photos", async ({ page }) => {
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("photos.png");
});

test("a size just under a megabyte is said as one", async ({ page }) => {
  await setReply(page, "photos_open", { id: 1, name: "Photo 1.jpg", w: 1600, h: 1100, taken: null, place: null, size: 999_600, view: "/wallpaper/thumbs/dawn.jpg" });
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  await page.getByRole("button", { name: "Info" }).click();
  await expect(page.getByRole("definition").filter({ hasText: "×" })).toHaveText("1600 × 1100, 1.0 MB");
});
