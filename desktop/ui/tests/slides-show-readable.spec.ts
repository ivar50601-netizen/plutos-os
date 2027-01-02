// A slideshow, and the current slide in presenter view, can be read by a
// screen reader (title and points); thumbnails stay one labelled picture.
import { expect, test, type Page } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const DECK_URL = "/__fixture/deck.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const DECK = {
  format_version: 1,
  title: "",
  theme: "Pikko",
  slides: [
    { layout: "TitleBody", title: [run("Opening day")], body: [[run("Bring the keys")], [run("Count the till")]], right: [], image: null, notes: "" },
    { layout: "Section", title: [run("Questions")], body: [], right: [], image: null, notes: "" },
  ],
};

async function present(page: Page, mode: "show" | "presenter") {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      slides_new: { name: "Untitled", saved: false, body_url: DECK_URL },
      slides_present: { mode },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await frame.getByRole("button", { name: "Present", exact: true }).click();
  return frame;
}

test("Slideshow: the title and points of the slide can be read", async ({ page }) => {
  const frame = await present(page, "show");
  const show = frame.getByTestId("slideshow");
  await expect(show.getByRole("heading", { name: "Opening day" })).toBeVisible();
  await expect(show.getByRole("listitem")).toHaveText(["Bring the keys", "Count the till"]);
  // Not one picture: a picture's insides are hidden from a screen reader.
  await expect(show.getByRole("img")).toHaveCount(0);
  await expect(show.getByRole("group", { name: "Slide 1 of 2" })).toBeVisible();
});

test("Presenter view: the current slide can be read, the next one stays a picture", async ({ page }) => {
  const frame = await present(page, "presenter");
  const view = frame.getByTestId("presenter");
  await expect(view.getByRole("heading", { name: "Opening day" })).toBeVisible();
  await expect(view.getByRole("listitem")).toHaveText(["Bring the keys", "Count the till"]);
  await expect(view.getByRole("img", { name: /^Current slide/ })).toHaveCount(0);
  await expect(view.getByRole("group", { name: "Current slide, 1 of 2" })).toBeVisible();
  await expect(view.getByRole("img", { name: "Next slide" })).toBeVisible();
});

test("Slide list: thumbnails stay one picture each, with a label", async ({ page }) => {
  await page.route(`**${DECK_URL}`, (r) =>
    r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(DECK)};` }),
  );
  await mountApp(page, "office", { replies: { office_recent: { files: [] }, slides_new: { name: "Untitled", saved: false, body_url: DECK_URL } } });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
  const frame = page.frameLocator('iframe[title^="Presentation"]');
  await expect(frame.locator(".sorter-item")).toHaveCount(2);
  await expect(frame.locator(".sorter-item .slide-frame[role=img]")).toHaveCount(2);
});
