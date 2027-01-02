// Files: Delete on a drive that has no Bin (#478) asks, then deletes for good exactly what
// couldn't go to the Bin. What did go stays in the Bin.
import { expect, test, type Page } from "@playwright/test";
import { DOCUMENTS, filesView, NOW, showDocuments } from "./files-view";
import { appCalls, mountApp } from "./harness";

test.use({ timezoneId: "UTC" });

const BAKERY_PLAN = "c0000000000000000000000000000100";
const MARCH = "c0000000000000000000000000000102";
const MENU = "c0000000000000000000000000000104";

/** Bakery plan.docx and March orders.xlsx are on a drive with no Bin; the rest has one. */
async function open(page: Page, noBinDrives = 1) {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "files", { fs: { ...filesView(), noBin: [BAKERY_PLAN, MARCH], noBinDrives } });
  await showDocuments(page);
}

/** The names left in Documents, and in the Bin. */
const left = (page: Page) =>
  page.evaluate((docs) => {
    const fs = window.__mockApp!.fs!;
    return {
      documents: fs.items.filter((x) => x.parent === docs && !x.is_dir).map((x) => x.name),
      bin: fs.bin.map((x) => x.name),
    };
  }, DOCUMENTS);

const forever = (page: Page) => appCalls(page).then((cs) => cs.filter((c) => c.call === "files_delete_forever").map((c) => c.args));

test("two items with no Bin: one question, then exactly those two are deleted", async ({ page }) => {
  await open(page);
  await page.getByRole("option", { name: "March orders.xlsx," }).click({ modifiers: ["Control"] });
  await page.keyboard.press("Delete");
  const ask = page.getByRole("heading", { name: "This drive has no Bin. Delete 2 items for good? This can't be undone." });
  await expect(ask).toBeVisible();
  // Nothing is gone before the answer.
  expect((await left(page)).documents).toContain("Bakery plan.docx");
  await page.getByRole("button", { name: "Delete forever" }).click();
  await expect(ask).toBeHidden();
  expect(await forever(page)).toEqual([{ tokens: [BAKERY_PLAN, MARCH] }]);
  expect(await left(page)).toEqual({
    documents: ["Holiday budget 2027.xlsx", "Rental contract 2026.docx", "Menu, winter.pdf", "Letter to landlord.docx"],
    bin: ["Old notes.txt"],
  });
  await expect(page.getByRole("option", { name: "Bakery plan.docx," })).toHaveCount(0);
});

test("one with a Bin, one without: the one is binned, the other asked about alone", async ({ page }) => {
  await open(page);
  await page.getByRole("option", { name: "Menu, winter.pdf," }).click({ modifiers: ["Control"] });
  await page.keyboard.press("Delete");
  await expect(page.getByRole("heading", { name: "This drive has no Bin. Delete 1 item for good? This can't be undone." })).toBeVisible();
  // The message says what went to the Bin; that there is no Bin is said once, in the question.
  const toast = page.getByRole("status", { name: "Files" });
  await expect(toast).toContainText("Moved 1 item to the Bin.");
  await expect(toast).not.toContainText("no Bin");
  await expect(page.getByText("has no Bin")).toHaveCount(1);
  expect((await left(page)).bin).toEqual(["Old notes.txt", "Menu, winter.pdf"]);
  await page.getByRole("button", { name: "Delete forever" }).click();
  expect(await forever(page)).toEqual([{ tokens: [BAKERY_PLAN] }]);
  const after = await left(page);
  expect(after.documents).not.toContain("Bakery plan.docx");
  expect(after.documents).toContain("March orders.xlsx");
  // What went to the Bin stays there.
  expect(after.bin).toEqual(["Old notes.txt", "Menu, winter.pdf"]);
});

test("Keep it deletes nothing", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Delete");
  await expect(page.getByRole("heading", { name: "This drive has no Bin. Delete 1 item for good? This can't be undone." })).toBeVisible();
  await expect(page.getByText("has no Bin")).toHaveCount(1);
  await page.getByRole("button", { name: "Keep it", exact: true }).click();
  expect(await forever(page)).toEqual([]);
  expect((await left(page)).documents).toContain("Bakery plan.docx");
  await expect(page.getByRole("option", { name: "Bakery plan.docx," })).toBeVisible();
});

test("items on two drives without a Bin: the question doesn't say This drive", async ({ page }) => {
  await open(page, 2);
  await page.getByRole("option", { name: "March orders.xlsx," }).click({ modifiers: ["Control"] });
  await page.keyboard.press("Delete");
  await expect(page.getByRole("heading", { name: "These drives have no Bin. Delete 2 items for good? This can't be undone." })).toBeVisible();
  await page.getByRole("button", { name: "Keep them", exact: true }).click();
  expect(await forever(page)).toEqual([]);
});

const hold = (page: Page) => page.evaluate(() => window.__mockApp!.held.push("files_delete_forever"));
const release = (page: Page) => page.evaluate(() => window.__mockApp!.release("files_delete_forever"));

test("while it deletes, Keep and Escape leave the card, which closes when it is done", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Delete");
  const ask = page.getByRole("heading", { name: "This drive has no Bin. Delete 1 item for good? This can't be undone." });
  await expect(ask).toBeVisible();
  await hold(page);
  await page.getByRole("button", { name: "Delete forever" }).click();
  // A press on Keep (aria-disabled: Playwright would wait for it to be enabled, so the
  // pointer presses it anyway), then Escape from it: the card stays.
  const keep = page.getByRole("button", { name: "Keep it", exact: true });
  await keep.click({ force: true });
  await expect(ask).toBeVisible();
  await keep.focus();
  await page.keyboard.press("Escape");
  await expect(ask).toBeVisible();
  await expect(keep).toBeFocused();
  await expect(keep).toHaveAttribute("aria-disabled", "true");
  await expect(page.getByRole("button", { name: "Deleting…" })).toBeVisible();
  // The host hasn't answered: the file is still there.
  expect((await left(page)).documents).toContain("Bakery plan.docx");
  await release(page);
  await expect(ask).toBeHidden();
  await expect(page.getByRole("status", { name: "Files" })).toContainText("Deleted 1 item.");
  expect((await left(page)).documents).not.toContain("Bakery plan.docx");
  expect(await forever(page)).toEqual([{ tokens: [BAKERY_PLAN] }]);
});

test("the Bin's Delete forever card stays too while it deletes", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: /^Bin/ }).click();
  await page.getByRole("option", { name: /^Old notes\.txt/ }).click();
  await page.keyboard.press("Delete");
  const ask = page.getByRole("heading", { name: /^Delete 1 item forever\?/ });
  await expect(ask).toBeVisible();
  await hold(page);
  await page.getByRole("button", { name: "Delete forever" }).click();
  await page.keyboard.press("Escape");
  await expect(ask).toBeVisible();
  await page.getByRole("button", { name: "Keep it", exact: true }).click({ force: true });
  await expect(ask).toBeVisible();
  await expect(page.getByRole("button", { name: "Deleting…" })).toBeVisible();
  expect((await left(page)).bin).toEqual(["Old notes.txt"]);
  await release(page);
  await expect(ask).toBeHidden();
  expect((await left(page)).bin).toEqual([]);
});

/** In the Bin, Old notes.txt chosen, and its Delete forever under way (held). */
async function deletingInTheBin(page: Page) {
  await open(page);
  await page.getByRole("button", { name: /^Bin/ }).click();
  const row = page.getByRole("option", { name: /^Old notes\.txt/ });
  await row.click();
  await page.keyboard.press("Delete");
  await expect(page.getByRole("heading", { name: /^Delete 1 item forever\?/ })).toBeVisible();
  await hold(page);
  await page.getByRole("button", { name: "Delete forever" }).click();
  await expect(page.getByRole("button", { name: "Deleting…" })).toBeVisible();
  return row;
}

test("a second Delete while it deletes asks nothing new, and no question is left up", async ({ page }) => {
  const row = await deletingInTheBin(page);
  await row.click();
  await page.keyboard.press("Delete");
  await expect(page.getByRole("button", { name: "Deleting…" })).toBeVisible();
  await release(page);
  await expect(page.getByRole("heading", { name: /forever\?/ })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Delete forever" })).toHaveCount(0);
  expect((await left(page)).bin).toEqual([]);
  expect(await forever(page)).toEqual([{ tokens: ["c0000000000000000000000000000200"] }]);
});

test("Empty Bin while it deletes asks nothing, and no question is left up", async ({ page }) => {
  await deletingInTheBin(page);
  await page.getByRole("button", { name: "Empty Bin" }).click();
  await expect(page.getByRole("button", { name: "Deleting…" })).toBeVisible();
  expect((await appCalls(page)).filter((c) => c.call === "files_bin_empty_request")).toEqual([]);
  await release(page);
  await expect(page.getByRole("heading", { name: /forever\?/ })).toHaveCount(0);
  await expect(page.locator(".cardwrap")).toHaveCount(0);
});
