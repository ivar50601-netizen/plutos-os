// Slides keeps a deck that was changed but not saved, and offers it again
// after a crash, the way Docs and Sheets do. The host is
// src/lib/mock-appbridge.ts; the real one is Rust (apps/office).
import { expect, test, type Page } from "@playwright/test";
import { appCalls, fileCommand, mountApp } from "./harness";

const DECK_URL = "/__fixture/deck.js";
const KEPT_URL = "/__fixture/kept.js";
const run = (text: string) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null });
const deck = (title: string) => ({ format_version: 1, title: "", theme: "Pikko", slides: [{ layout: "Title", title: [run(title)], body: [], right: [], image: null, notes: "" }] });

const count = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call).length;
const frame = (page: Page) => page.frameLocator('iframe[title^="Presentation"]');
/** The slide's title, written on the slide (#702). */
const title = (page: Page) => frame(page).getByRole("textbox", { name: "Title", exact: true });
/** Writes `text` over the title, as a person would. */
async function write(page: Page, text: string) {
  await title(page).click();
  await page.keyboard.press("Control+a");
  await page.keyboard.type(text);
}

async function open(page: Page, replies: Record<string, unknown> = {}) {
  for (const [url, title] of [[DECK_URL, "Hello"], [KEPT_URL, "Kept deck"]] as const) {
    await page.route(`**${url}`, (r) => r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(deck(title))};` }));
  }
  await mountApp(page, "office", {
    replies: { office_recent: { files: [] }, slides_new: { name: "Untitled", saved: false, body_url: DECK_URL }, slides_save_begin: { upload: 1 }, ...replies },
  });
  await expect.poll(() => count(page, "office_dirty")).toBeGreaterThan(0);
  await page.getByRole("button", { name: "New presentation", exact: true }).click();
  await expect(title(page)).toHaveText("Hello");
}

test("Slides: a deck that was changed is kept in a few seconds, and says when", async ({ page }) => {
  await open(page);
  expect(await count(page, "slides_draft_end")).toBe(0);
  await write(page, "Changed");
  await expect.poll(() => count(page, "slides_draft_end"), { timeout: 9000 }).toBe(1);
  // The text went up as a draft, not as a save.
  expect(await count(page, "slides_save_end")).toBe(0);
  await expect(frame(page).getByText(/^Autosaved at \d\d:\d\d$/)).toBeVisible();
});

test("Slides: a deck nobody changed is not kept", async ({ page }) => {
  await open(page);
  await page.waitForTimeout(6500);
  expect(await count(page, "slides_draft_end")).toBe(0);
});

test("Slides: a deck too big for the draft journal says autosave is off", async ({ page }) => {
  await open(page, { slides_draft_end: { err: "Autosave is off for this large deck." } });
  await write(page, "Changed");
  await expect(frame(page).getByText("Autosave is off for this large deck.")).toBeVisible({ timeout: 9000 });
});

test("Slides: text the person said not to save is thrown away, and kept again if they stay", async ({ page }) => {
  await open(page, { slides_pick_open: { cancelled: true } });
  await write(page, "Changed");
  await fileCommand(frame(page), "Open");
  await frame(page).getByRole("button", { name: "Don't save" }).click();
  await expect.poll(() => count(page, "slides_pick_open")).toBe(1);
  expect(await count(page, "slides_draft_clear")).toBe(1);
  // They stay after all: it is kept again.
  await expect.poll(() => count(page, "slides_draft_end"), { timeout: 9000 }).toBe(1);
});

test("Slides: a deck kept from an earlier run is offered and opens as an unsaved deck", async ({ page }) => {
  await open(page, {
    slides_recover_find: { found: true, message: "I kept your unsaved deck." },
    slides_recover_take: { name: "Recovered deck", saved: false, body_url: KEPT_URL, pictures_lost: 2 },
  });
  const banner = frame(page).getByRole("status").filter({ hasText: "I kept your unsaved deck." });
  await expect(banner).toBeVisible();
  await banner.getByRole("button", { name: "Open it" }).click();
  await expect(title(page)).toHaveText("Kept deck");
  await expect(banner).toHaveCount(0);
  expect(await count(page, "slides_recover_take")).toBe(1);
  // Opened as a new deck that still has to be saved, and kept again from now on.
  await expect(frame(page).getByText("Not saved yet")).toBeVisible();
  await expect(frame(page).getByText("Some pictures couldn't be kept; a slide that had one shows none.")).toBeVisible();
  await expect.poll(() => count(page, "slides_draft_end"), { timeout: 9000 }).toBe(1);
});

test("Slides: a kept deck can be thrown away", async ({ page }) => {
  await open(page, { slides_recover_find: { found: true, message: "I kept your unsaved deck." } });
  const banner = frame(page).getByRole("status").filter({ hasText: "I kept your unsaved deck." });
  await banner.getByRole("button", { name: "Throw it away" }).click();
  await expect(banner).toHaveCount(0);
  expect(await count(page, "slides_recover_drop")).toBe(1);
  expect(await count(page, "slides_recover_take")).toBe(0);
});

test("Slides: nothing is offered when nothing was kept", async ({ page }) => {
  await open(page, { slides_recover_find: { found: false } });
  await expect(frame(page).getByRole("button", { name: "Open it" })).toHaveCount(0);
  expect(await count(page, "slides_recover_find")).toBeGreaterThan(0);
});
