// The screenshot bar, with the mock bridge in place of the shell: choosing
// Area covers the screen, and a drag picks the part to keep. A drag too small
// to be on purpose, a cancelled one or one the host refuses brings the bar
// back, with the keyboard focus on Area so Left and Right work at once.
import { expect, test, type Page } from "@playwright/test";
import { calls, clearCalls, mount } from "./harness";

async function openBar(page: Page, replies: Record<string, { ok?: unknown; err?: string }> = {}) {
  await mount(page, "shotbar", [{ event: "shot_bar", data: { recording: false, window: false } }], {
    replies: { capture_start: { ok: null }, ...replies },
  });
  const bar = page.getByRole("toolbar", { name: "Screenshot bar" });
  await expect(bar.getByRole("button", { name: "Area" })).toBeFocused();
  return bar;
}

const overlay = (page: Page) => page.getByRole("application", { name: /^Drag across the part of the screen/ });

async function chooseArea(page: Page) {
  await page.keyboard.press("Enter");
  await expect(overlay(page)).toBeVisible();
}

async function dragFrom(page: Page, from: [number, number], to: [number, number]) {
  await page.mouse.move(...from);
  await page.mouse.down();
  await page.mouse.move(...to, { steps: 4 });
  await page.mouse.up();
}

/** After the drag, the bar is back, Area has focus and Right and Left move from it. */
async function areaFocusedAndArrowsWork(page: Page) {
  const bar = page.getByRole("toolbar", { name: "Screenshot bar" });
  await expect(bar.getByRole("button", { name: "Area" })).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(bar.getByRole("button", { name: "Screen" })).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(bar.getByRole("button", { name: "Area" })).toBeFocused();
}

test("a real drag sends capture_rect with the rectangle picked", async ({ page }) => {
  await openBar(page);
  await chooseArea(page);
  await clearCalls(page);
  await dragFrom(page, [300, 200], [100, 50]);
  await expect.poll(() => calls(page)).toEqual([{ call: "capture_rect", args: { x: 100, y: 50, width: 200, height: 150 } }]);
});

test("a tiny drag brings the bar back with Area focused", async ({ page }) => {
  await openBar(page);
  await chooseArea(page);
  await clearCalls(page);
  await dragFrom(page, [300, 200], [302, 201]);
  await expect(overlay(page)).toHaveCount(0);
  await areaFocusedAndArrowsWork(page);
  expect((await calls(page)).filter((c) => c.call === "capture_rect")).toEqual([]);
});

test("a cancelled drag brings the bar back with Area focused", async ({ page }) => {
  await openBar(page);
  await chooseArea(page);
  await page.mouse.move(300, 200);
  await page.mouse.down();
  await overlay(page).dispatchEvent("pointercancel", { pointerId: 1, bubbles: true });
  await page.mouse.up();
  await expect(overlay(page)).toHaveCount(0);
  await areaFocusedAndArrowsWork(page);
});

test("a drag the host refuses says why and brings the bar back with Area focused", async ({ page }) => {
  await openBar(page, { capture_rect: { err: "The screen couldn't be read. Try again." } });
  await chooseArea(page);
  await dragFrom(page, [300, 200], [500, 400]);
  await expect(overlay(page)).toHaveCount(0);
  await expect(page.getByRole("status")).toHaveText("The screen couldn't be read. Try again.");
  await areaFocusedAndArrowsWork(page);
});
