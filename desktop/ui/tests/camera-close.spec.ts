// Camera: closing the window with scanned pages not yet saved asks first
// (issue 484). The host holds the pages; when the window's close button is
// pressed it asks the page (the `close_requested` event, with how many pages)
// and keeps the window open. "Keep scanning" is the safe answer and has the
// focus; "Throw away and close" lets the pages go and then closes.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

const REPLIES = {
  camera_start: null,
  camera_mode: { saved: null },
  camera_scan_discard: null,
  camera_close_kept: null,
  app_request_close: null,
};

async function open(page: Page) {
  await mountApp(page, "camera", { replies: REPLIES });
  await expect(page.getByRole("button", { name: "Take photo" })).toBeEnabled();
}

/** The calls after app_ready and camera_start that answer the question: let
 * the pages go, close the window, or keep it (so the next close asks again). */
const ANSWERS = new Set(["camera_scan_discard", "camera_close_kept", "app_request_close"]);
const answers = async (page: Page) =>
  (await appCalls(page)).map((c) => c.call).filter((c) => ANSWERS.has(c));

test("closing with 3 scanned pages asks, with Keep scanning focused", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  const ask = page.getByRole("alertdialog", { name: "Throw away 3 scanned pages?" });
  await expect(ask).toBeVisible();
  await expect(ask.getByRole("button", { name: "Keep scanning" })).toBeFocused();
  await expect(ask.getByRole("button", { name: "Throw away and close" })).toBeVisible();
  expect(await answers(page)).toEqual([]);
});

test("Throw away and close lets the pages go, then closes the window", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  await page.getByRole("button", { name: "Throw away and close" }).click();
  await expect.poll(() => answers(page)).toEqual(["camera_scan_discard", "app_request_close"]);
});

test("Keep scanning, or Esc, keeps the window and the pages, and tells the host", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 2 } });
  await page.getByRole("button", { name: "Keep scanning" }).click();
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  await expect.poll(() => answers(page)).toEqual(["camera_close_kept"]);
  await emitApp(page, { event: "close_requested", data: { pages: 2 } });
  await expect(page.getByRole("alertdialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  // The host hears each answer, so a later close asks again rather than
  // taking the silence for a page that cannot answer.
  await expect.poll(() => answers(page)).toEqual(["camera_close_kept", "camera_close_kept"]);
});

test("a click on the question's background keeps the keyboard in it", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  const ask = page.getByRole("alertdialog");
  const keep = ask.getByRole("button", { name: "Keep scanning" });
  await ask.click({ position: { x: 4, y: 4 } });
  await expect(ask).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(keep).toBeFocused();
  await ask.click({ position: { x: 4, y: 4 } });
  await page.keyboard.press("Shift+Tab");
  await expect(keep).toBeFocused();
  await ask.click({ position: { x: 4, y: 4 } });
  await page.keyboard.press("Escape");
  await expect(ask).toHaveCount(0);
});

test("what is under the question can't be reached while it is up", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  await expect(page.getByRole("alertdialog")).toBeVisible();
  await expect(page.locator(".cam-strip")).toHaveJSProperty("inert", true);
  const shutter = page.getByRole("button", { name: "Take photo" });
  const takesFocus = () =>
    shutter.evaluate((b: HTMLElement) => {
      b.focus();
      return document.activeElement === b;
    });
  expect(await takesFocus()).toBe(false);
  await page.getByRole("button", { name: "Keep scanning" }).click();
  await expect(page.locator(".cam-strip")).toHaveJSProperty("inert", false);
  expect(await takesFocus()).toBe(true);
});

test("one page is said as one page", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 1 } });
  await expect(page.getByRole("alertdialog", { name: "Throw away 1 scanned page?" })).toBeVisible();
});

test("Tab stays on the question's two buttons", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  const keep = page.getByRole("button", { name: "Keep scanning" });
  const away = page.getByRole("button", { name: "Throw away and close" });
  await expect(keep).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(away).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(keep).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(away).toBeFocused();
});

test("if the pages can't be let go, the window stays and says why", async ({ page }) => {
  await open(page);
  await setReply(page, "camera_scan_discard", { err: "The camera has stopped answering." });
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  await page.getByRole("button", { name: "Throw away and close" }).click();
  await expect(page.getByRole("status")).toContainText("The camera has stopped answering.");
  // The pages are still there and the window stays: the next close asks again.
  await expect.poll(() => answers(page)).toEqual(["camera_scan_discard", "camera_close_kept"]);
});

test("the question has no serious accessibility problems", async ({ page }) => {
  await open(page);
  await emitApp(page, { event: "close_requested", data: { pages: 3 } });
  await expect(page.getByRole("alertdialog")).toBeVisible();
  const r = await new AxeBuilder({ page }).analyze();
  const serious = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id);
  expect(serious).toEqual([]);
});
