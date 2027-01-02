// Camera's controls as drawn in PvCamera (the "Camera window"): a dark strip
// under the live picture, the modes as words with the chosen one bright, and
// a round white shutter. The picture itself is native (desktop/apps/camera)
// and not in this page. The host's answers are canned (src/lib/mock-appbridge.ts
// replies); the real host is Rust.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { mountApp } from "./harness";

const REPLIES = {
  camera_start: null,
  camera_mode: { saved: null },
  camera_shutter: { file: "Photo 9.41.jpg" },
};

async function open(page: Page) {
  await mountApp(page, "camera", { replies: REPLIES });
  await expect(page.getByRole("button", { name: "Take photo" })).toBeEnabled();
}

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

test("the strip is dark, the chosen mode bright and the shutter a round white button", async ({ page }) => {
  await open(page);
  const look = await page.evaluate(() => {
    const css = (sel: string) => getComputedStyle(document.querySelector(sel)!);
    const shutter = document.querySelector(".cam-round")!.getBoundingClientRect();
    return {
      strip: css(".camera").backgroundColor,
      chosen: [css('[role="tab"][aria-selected="true"]').color, css('[role="tab"][aria-selected="true"]').fontWeight],
      other: css('[role="tab"][aria-selected="false"]').color,
      shutter: [css(".cam-round").backgroundColor, css(".cam-round").borderRadius, Math.round(shutter.width), Math.round(shutter.height)],
      device: css(".cam-device").color,
    };
  });
  expect(look).toEqual({
    strip: "rgb(14, 17, 22)",
    chosen: ["rgb(242, 244, 248)", "600"],
    other: "rgb(154, 163, 178)",
    shutter: ["rgb(255, 255, 255)", "50%", 58, 58],
    device: "rgb(154, 163, 178)",
  });
  expect(await serious(page)).toEqual([]);
});

test("the shutter keeps its words for screen readers and says where the photo went", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Take photo" }).click();
  await expect(page.getByRole("status")).toContainText("Saved Photo 9.41.jpg in Pictures, Camera.");
  expect(await serious(page)).toEqual([]);
});

test("scan's keys sit under the modes, on the dark strip", async ({ page }) => {
  await open(page);
  await page.getByRole("tab", { name: "Scan" }).click();
  await expect(page.getByRole("button", { name: "Scan page" })).toBeVisible();
  const look = await page.evaluate(() => {
    const css = (sel: string) => getComputedStyle(document.querySelector(sel)!);
    return {
      scan: [css(".cam-scan .cam-shutter").backgroundColor, css(".cam-scan .cam-shutter").color],
      key: [css(".cam-scan .cam-key").backgroundColor, css(".cam-scan .cam-key").color],
    };
  });
  expect(look).toEqual({
    scan: ["rgb(255, 255, 255)", "rgb(18, 21, 28)"],
    key: ["rgb(24, 28, 36)", "rgb(242, 244, 248)"],
  });
  expect(await serious(page)).toEqual([]);
});

test("camera golden", async ({ page }) => {
  await open(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("camera.png");
  expect(await serious(page)).toEqual([]);
});

test("the scanned pages are still counted after going to Photo and back, and Finish saves them", async ({ page }) => {
  await mountApp(page, "camera", {
    replies: { ...REPLIES, camera_scan_add: { found: true, pages: 1 }, camera_scan_finish: { file: "Scan 9.41.pdf", pages: 1 } },
  });
  await page.getByRole("tab", { name: "Scan" }).click();
  await page.getByRole("button", { name: "Scan page" }).click();
  await expect(page.getByRole("button", { name: "Finish (1)" })).toBeEnabled();
  await page.getByRole("tab", { name: "Photo" }).click();
  await expect(page.getByRole("button", { name: "Take photo" })).toBeVisible();
  await page.getByRole("tab", { name: "Scan" }).click();
  await expect(page.getByRole("button", { name: "Add another page" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Throw away" })).toBeEnabled();
  await expect(page.locator(".cam-hint")).toHaveText("Page found. 1 page so far.");
  await page.getByRole("button", { name: "Finish (1)" }).click();
  await expect(page.locator(".cam-notice")).toContainText("Saved Scan 9.41.pdf in Documents.");
  await expect(page.getByRole("button", { name: "Finish (0)" })).toBeDisabled();
});
