// Files: Delete with the filter on (#479) moves only what is shown to the Bin.
import { expect, test } from "@playwright/test";
import { filesView, NOW, showDocuments } from "./files-view";
import { appCalls, mountApp } from "./harness";

test.use({ timezoneId: "UTC" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "files", { fs: filesView() });
  await expect(page.getByRole("option", { name: "Goa trip.zip," })).toBeVisible();
});

test("Delete bins only what the filter shows", async ({ page }) => {
  await showDocuments(page);
  await page.keyboard.press("Control+f");
  await page.keyboard.type("menu");
  await expect(page.getByRole("option")).toHaveCount(1);
  const list = page.getByRole("listbox", { name: "Files" });
  await list.focus();
  await page.keyboard.press("Delete");
  // Bakery plan.docx is still chosen but not on screen: nothing goes to the Bin.
  await page.getByRole("option", { name: "Menu, winter.pdf," }).click({ modifiers: ["Control"] });
  await page.keyboard.press("Delete");
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "files_trash").map((c) => c.args)).toEqual([
    { tokens: ["c0000000000000000000000000000104"] },
  ]);
  const bin = await page.evaluate(() => window.__mockApp!.fs!.bin.map((b) => b.name));
  expect(bin).toEqual(["Old notes.txt", "Menu, winter.pdf"]);
});
