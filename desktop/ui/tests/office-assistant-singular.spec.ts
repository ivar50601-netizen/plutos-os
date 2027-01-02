// The assistant's panels in Docs and Sheets read "1 change" and "1 character",
// not "1 changes" or "1 characters".
import { expect, test, type Page } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const BOOK = { name: "Untitled", saved: false, dirty: false, sheets: [{ name: "Sheet1", rows: 100, cols: 26 }] };

async function open(page: Page, kind: "document" | "spreadsheet", replies: Record<string, unknown>) {
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      docs_new: { name: "Untitled", saved: false },
      sheets_current: { open: false },
      sheets_new: BOOK,
      ...replies,
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await page.getByRole("button", { name: `New ${kind}`, exact: true }).click();
}

test("Sheets: one suggested change, and one left out, are said in the singular", async ({ page }) => {
  await open(page, "spreadsheet", { sheets_ask: { edits: [{ row: 0, col: 0, input: "9", before: "1" }], dropped: 1 } });
  const sheets = page.frameLocator('iframe[title^="Spreadsheet"]');
  await expect(sheets.getByText("Opening…")).toHaveCount(0);
  await sheets.getByRole("button", { name: "Ask Plutos", exact: true }).click();
  const panel = sheets.getByRole("complementary", { name: "Ask the assistant" });
  await panel.getByRole("textbox").fill("Make it nine");
  await panel.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(panel.getByText("1 change", { exact: true })).toBeVisible();
  await expect(panel.getByText("1 suggested change couldn't be used and was left out.")).toBeVisible();
});

test("Docs: one selected character is said in the singular", async ({ page }) => {
  await open(page, "document", {});
  const docs = page.frameLocator('iframe[title^="Document"]');
  const editor = docs.locator(".ProseMirror");
  await editor.click({ force: true });
  await page.keyboard.type("a");
  await page.keyboard.press("Shift+ArrowLeft");
  await docs.getByRole("button", { name: "Ask Plutos", exact: true }).click();
  await expect(docs.getByText("1 character selected.", { exact: true })).toBeVisible();
});
