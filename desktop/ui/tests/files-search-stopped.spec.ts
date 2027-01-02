// Files: a search or smart folder that stopped before it looked everywhere says so (#480), and
// "Nothing found." alone never stands for a search that was cut short.
import { expect, test, type Page } from "@playwright/test";
import { DOCUMENTS, filesView, NOW, showDocuments } from "./files-view";
import { mountApp, setReply, type MockFs } from "./harness";

test.use({ timezoneId: "UTC" });

const STOPPED = "The search stopped early, so some files may be missing.";
const NOTHING_BUT_STOPPED = "Nothing found, but the search stopped early, so some files may be missing.";

async function open(page: Page, stopped: MockFs["stopped"]) {
  await page.clock.setFixedTime(NOW);
  const fs = filesView();
  // A hidden file that a search finds; the list doesn't show it while hidden files are hidden.
  fs.items.push({ token: "c0000000000000000000000000000300", name: ".hidden goal.txt", parent: DOCUMENTS, is_dir: false });
  await mountApp(page, "files", { fs: { ...fs, stopped } });
  await showDocuments(page);
}

async function search(page: Page, text: string) {
  await page.getByRole("button", { name: "Search this folder" }).click();
  await page.keyboard.type(text);
  await page.keyboard.press("Enter");
  await expect(page.locator('.crumb[aria-current="page"]')).toHaveText(`Results for "${text}"`);
}

const line = (page: Page) => page.getByRole("status").filter({ hasText: "stopped early" });

test("a search cut short with nothing found never says only Nothing found", async ({ page }) => {
  await open(page, "depth");
  await search(page, "nowhere");
  await expect(line(page)).toHaveText(NOTHING_BUT_STOPPED);
  await expect(page.getByText("Nothing found.", { exact: true })).toHaveCount(0);
});

test("a search cut short with matches shows them and says some may be missing", async ({ page }) => {
  await open(page, "results");
  await search(page, "page");
  await expect(page.getByRole("option", { name: "Page 1.txt," }).first()).toBeVisible();
  await expect(line(page)).toHaveText(STOPPED);
});

test("a search that looked everywhere says Nothing found, and no more", async ({ page }) => {
  await open(page, undefined);
  await search(page, "nowhere");
  await expect(page.getByText("Nothing found.", { exact: true })).toBeVisible();
  await expect(line(page)).toHaveCount(0);
});

test("a smart folder cut short says so, and a folder after it doesn't", async ({ page }) => {
  await open(page, "time");
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "All documents", exact: true }).click();
  await expect(page.locator('.crumb[aria-current="page"]')).toHaveText("All documents");
  await expect(line(page)).toHaveText(STOPPED);
  await page.getByRole("navigation", { name: "Places" }).getByRole("button", { name: "Downloads", exact: true }).click();
  await expect(page.locator('.crumb[aria-current="page"]')).toHaveText("Downloads");
  await expect(line(page)).toHaveCount(0);
});

test("a search cut short that found only hidden files says so", async ({ page }) => {
  await open(page, "depth");
  await search(page, "goal");
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(line(page)).toHaveText("Only hidden files were found, and the search stopped early, so some files may be missing.");
  await expect(page.getByText("Nothing found.", { exact: true })).toHaveCount(0);
});

test("a folder's page without the stopped field never shows the line", async ({ page }) => {
  await open(page, undefined);
  // As an older host would answer: no `stopped` at all.
  await setReply(page, "files_list", { crumbs: [{ label: "Downloads", token: "c0000000000000000000000000000003" }], entries: [], next_offset: null });
  await page.getByRole("navigation", { name: "Places" }).getByRole("button", { name: "Downloads", exact: true }).click();
  await expect(page.getByText("This folder is empty.")).toBeVisible();
  await expect(line(page)).toHaveCount(0);
});
