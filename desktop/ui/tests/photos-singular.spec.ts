// Photos says one photo as one (#316) while the folder is looked through.
import { expect, test } from "@playwright/test";
import { setReply } from "./harness";
import { openPhotos } from "./photos-view";

test.beforeEach(async ({ page }) => {
  await openPhotos(page);
});

test("one photo is said as one while the folder is looked through", async ({ page }) => {
  await setReply(page, "photos_groups", { by: "place", places_available: true, total: 1, groups: [], scan: { running: true, done: 0, total: 1, cancelled: false } });
  await page.getByRole("radio", { name: "By place" }).click();
  await expect(page.locator(".ph-scan span")).toHaveText("Looking through 1 photo…");
});
