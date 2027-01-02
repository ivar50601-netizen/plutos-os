// Slides: the question about unsaved changes takes the keyboard, and Escape
// answers it with Cancel.
import { expect, test } from "@playwright/test";
import { appCalls, fileCommand, mountApp } from "./harness";

const DECK_URL = "/__fixture/deck.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const DECK = { format_version: 1, title: "", theme: "Pikko", slides: [{ layout: "Title", title: [run("Hello")], body: [], right: [], image: null, notes: "" }] };

test("Slides: the unsaved changes question has the keyboard, and Escape cancels it", async ({ page }) => {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", {
    replies: { office_recent: { files: [] }, slides_new: { name: "Untitled", saved: false, body_url: DECK_URL } },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await frame.getByLabel("Title", { exact: true }).fill("Changed");
  await fileCommand(frame, "New");
  const question = frame.getByRole("alertdialog", { name: "Unsaved changes" });
  await expect(question).toBeVisible();
  // The keyboard is on the question, not left on the button behind it.
  await expect(question.getByRole("button", { name: "Save", exact: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);
  // Cancel: no new deck was made.
  expect((await appCalls(page)).filter((c) => c.call === "slides_new")).toHaveLength(1);
  await expect(frame.getByLabel("Title", { exact: true })).toHaveText("Changed");
});
