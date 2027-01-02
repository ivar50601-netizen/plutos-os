// The page of a Slides window starts again while the program goes on (its web
// process died, or the app was hidden): the window's own unsaved deck is still
// kept, and the page asks for it before it makes or opens anything.
import { expect, test, type Page } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const NEW_URL = "/__fixture/new.js";
const OWN_URL = "/__fixture/own.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const deck = (title: string) => ({ format_version: 1, title: "", theme: "Pikko", slides: [{ layout: "Title", title: [run(title)], body: [], right: [], image: null, notes: "" }] });

const count = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call).length;
const frame = (page: Page) => page.frameLocator('iframe[title^="Presentation"]');
/** The slide's title, written on the slide (#702). */
const title = (page: Page) => frame(page).getByRole("textbox", { name: "Title", exact: true });

async function start(page: Page, replies: Record<string, unknown>) {
  for (const [url, title] of [[NEW_URL, "A new deck"], [OWN_URL, "My own deck"]] as const) {
    await page.route(`**${url}`, (r) => r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(deck(title))};` }));
  }
  await mountApp(page, "office", {
    replies: { office_recent: { files: [] }, slides_new: { name: "Untitled", saved: false, body_url: NEW_URL }, slides_save_begin: { upload: 1 }, ...replies },
  });
  await expect.poll(() => count(page, "office_dirty")).toBeGreaterThan(0);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
}

test("Slides: a restarted page gets its own unsaved deck back before anything is made", async ({ page }) => {
  await start(page, {
    slides_recover_find: { found: false, own: true },
    slides_recover_take: { name: "Plan", saved: true, resumed: true, body_url: OWN_URL, pictures_lost: 1 },
  });
  await expect(title(page)).toHaveText("My own deck");
  expect(await count(page, "slides_recover_take")).toBe(1);
  // Nothing took its place: the host would have thrown the kept deck away.
  expect(await count(page, "slides_new")).toBe(0);
  // It is unsaved, with a word about the picture that couldn't come back.
  await expect(frame(page).getByText("Not saved yet")).toBeVisible();
  await expect(frame(page).getByText("Some pictures couldn't be kept; a slide that had one shows none.")).toBeVisible();
  // No offer to open or throw away what is already open.
  await expect(frame(page).getByRole("button", { name: "Open it" })).toHaveCount(0);
  // And it is kept again from here.
  await expect.poll(() => count(page, "slides_draft_end"), { timeout: 9000 }).toBe(1);
});

test("Slides: a deck of its own that can't be read is said, and a new deck is made", async ({ page }) => {
  await start(page, {
    slides_recover_find: { found: false, own: true },
    slides_recover_take: { err: "Your unsaved deck couldn't be read, so I left it where it is." },
  });
  await expect(title(page)).toHaveText("A new deck");
  await expect(frame(page).getByText("Your unsaved deck couldn't be read, so I left it where it is.")).toBeVisible();
  expect(await count(page, "slides_new")).toBe(1);
});

test("Slides: a page with nothing of its own kept starts a new deck as before", async ({ page }) => {
  await start(page, { slides_recover_find: { found: false } });
  await expect(title(page)).toHaveText("A new deck");
  expect(await count(page, "slides_recover_take")).toBe(0);
});
