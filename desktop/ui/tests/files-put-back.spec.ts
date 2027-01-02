// Files: putting things back from the Bin (#337), when some are refused, all
// work, or all fail.
import { expect, test } from "@playwright/test";
import { filesView, NOW } from "./files-view";
import { mountApp, setReply } from "./harness";

test.use({ timezoneId: "UTC" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "files", { fs: filesView() });
  await expect(page.getByRole("option", { name: "Goa trip.zip," })).toBeVisible();
});

test("putting back two things with one refused says that one is still in the Bin", async ({ page }) => {
  await page.evaluate(() => {
    const m = window.__mockApp!;
    m.fs!.bin.push({ token: "c0000000000000000000000000000201", name: "Recipe.txt", parent: m.fs!.places[0]!.token, is_dir: false });
    // The host refuses the first and puts back the second.
    let n = 0;
    Object.defineProperty(m.replies, "files_bin_restore", {
      enumerable: true,
      get: () => (++n === 1 ? { err: "Something with that name is already there." } : { message: "Put back.", count: 1, failed: 0, undoable: false }),
    });
  });
  await page.getByRole("button", { name: /^Bin/ }).click();
  await page.getByRole("option", { name: /^Recipe\.txt/ }).click();
  await page.getByRole("option", { name: /^Old notes\.txt/ }).click({ modifiers: ["Control"] });
  await page.getByRole("button", { name: "Put back", exact: true }).click();
  await expect(page.getByRole("status", { name: "Files" })).toHaveText(
    "Put back 1 item. 1 item is still in the Bin: Something with that name is already there.",
  );
});

test("putting back things that all work, or all fail, says what it said before", async ({ page }) => {
  await page.evaluate(() => {
    const m = window.__mockApp!;
    m.fs!.bin.push({ token: "c0000000000000000000000000000201", name: "Recipe.txt", parent: m.fs!.places[0]!.token, is_dir: false });
  });
  const putBack = async () => {
    await page.getByRole("option", { name: /^Recipe\.txt/ }).click();
    await page.getByRole("option", { name: /^Old notes\.txt/ }).click({ modifiers: ["Control"] });
    await page.getByRole("button", { name: "Put back", exact: true }).click();
  };
  await page.getByRole("button", { name: /^Bin/ }).click();
  await setReply(page, "files_bin_restore", { message: "Put back.", count: 1, failed: 0, undoable: false });
  await putBack();
  await expect(page.getByRole("status", { name: "Files" })).toHaveText("Put back.");
  await setReply(page, "files_bin_restore", { err: "That folder isn't there any more." });
  await putBack();
  await expect(page.getByRole("status", { name: "Files" })).toHaveText("That folder isn't there any more.");
});
