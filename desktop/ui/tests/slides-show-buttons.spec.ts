// In the presenter view, Enter and Space press the button that has the
// keyboard; with no button focused they still go to the next slide.
import { expect, test } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const DECK_URL = "/__fixture/deck.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const slide = (t: string) => ({ layout: "Title", title: [run(t)], body: [], right: [], image: null, notes: "" });
const DECK = { format_version: 1, title: "", theme: "Pikko", slides: [slide("One"), slide("Two"), slide("Three")] };

test("Presenter view: Enter and Space press Back and End, and otherwise go on", async ({ page }) => {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      slides_new: { name: "Untitled", saved: false, body_url: DECK_URL },
      slides_present: { mode: "presenter" },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await frame.getByRole("button", { name: "Present", exact: true }).click();
  const presenter = frame.getByTestId("presenter");
  await expect(presenter).toBeVisible();
  const where = presenter.getByText(/^\d+ \/ 3$/);
  await expect(where).toHaveText("1 / 3");
  // No button has the keyboard: Enter goes on.
  await page.keyboard.press("Enter");
  await expect(where).toHaveText("2 / 3");
  await page.keyboard.press("Space");
  await expect(where).toHaveText("3 / 3");
  // Back has it: Enter goes back, Space too.
  await presenter.getByRole("button", { name: "Back", exact: true }).focus();
  await page.keyboard.press("Enter");
  await expect(where).toHaveText("2 / 3");
  await page.keyboard.press("Space");
  await expect(where).toHaveText("1 / 3");
  // The arrow keys work wherever the keyboard is.
  await page.keyboard.press("ArrowRight");
  await expect(where).toHaveText("2 / 3");
  // End has it: Space ends the show.
  await presenter.getByRole("button", { name: "End", exact: true }).focus();
  await page.keyboard.press("Space");
  await expect(presenter).toHaveCount(0);
});

test("Presenter view: two keys in a row each go from the slide the one before reached", async ({ page }) => {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      slides_new: { name: "Untitled", saved: false, body_url: DECK_URL },
      slides_present: { mode: "presenter" },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await frame.getByRole("button", { name: "Present", exact: true }).click();
  const presenter = frame.getByTestId("presenter");
  const where = presenter.getByText(/^\d+ \/ 3$/);
  await expect(where).toHaveText("1 / 3");
  // Both keys arrive before the page has painted the first one's slide.
  await frame.locator("body").evaluate(() => {
    for (const key of ["ArrowRight", "ArrowRight"]) window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  });
  await expect(where).toHaveText("3 / 3");
  await frame.locator("body").evaluate(() => {
    for (const key of ["ArrowLeft", "ArrowLeft"]) window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  });
  await expect(where).toHaveText("1 / 3");
});
