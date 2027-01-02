// Photos in a right-to-left language (#320): the groups, the Info card and the
// editor's tools sit on the other side, each border on its inner edge.
import { expect, test } from "@playwright/test";
import { setReply } from "./harness";
import { openPhotos } from "./photos-view";

test.beforeEach(async ({ page }) => {
  await openPhotos(page);
});

test("right-to-left: the groups, the Info card and the editor's tools sit on the other side", async ({ page }) => {
  await page.evaluate(() => (document.documentElement.dir = "rtl"));
  const borders = (el: Element) => {
    const cs = getComputedStyle(el);
    return [cs.borderLeftWidth, cs.borderRightWidth];
  };
  // The group list is at the right, with its border on its inner edge.
  const groups = page.getByRole("navigation", { name: "Groups" });
  const g = (await groups.boundingBox())!;
  const grid = (await page.getByRole("region", { name: "Photos" }).boundingBox())!;
  expect(g.x).toBeGreaterThan(grid.x);
  expect(g.x + g.width).toBeCloseTo(960, 0);
  expect(await groups.evaluate(borders)).toEqual(["1px", "0px"]);
  // The Info card is at the end of the line, which is now the left.
  await setReply(page, "photos_open", { id: 1, name: "Photo 1.jpg", w: 1600, h: 1100, taken: null, place: null, size: 1_200_000, view: "/wallpaper/thumbs/dawn.jpg" });
  await page.getByRole("button", { name: "Photo 1.jpg" }).click();
  await page.getByRole("button", { name: "Info" }).click();
  const stage = (await page.locator(".ph-stage").boundingBox())!;
  const info = (await page.getByRole("definition").first().locator("xpath=..").boundingBox())!;
  expect(info.x - stage.x).toBeCloseTo(60, 0);
  // The editor's tools are at the left, with their border on their inner edge.
  await page.getByRole("button", { name: "Edit", exact: true }).click();
  const tools = page.locator(".ph-tools");
  expect((await tools.boundingBox())!.x).toBeCloseTo(0, 0);
  expect(await tools.evaluate(borders)).toEqual(["0px", "1px"]);
});
