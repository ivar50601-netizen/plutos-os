// Files as a white window (board PvFiles, the "Files window"): the places on
// the left with the chosen one on the chosen fill, the folder's name as its
// heading, folders blue and files quiet, the chosen row on the chosen fill.
// What Files does is in files-zip.spec.ts and pap-apps.spec.ts; its
// accessibility (axe, high contrast, motion) in a11y.spec.ts.
import { expect, test } from "@playwright/test";
import { DOCUMENTS, filesView, NOW, showDocuments, showZipLines } from "./files-view";
import { mountApp } from "./harness";

// Dates are said as they are on the drawing's day.
test.use({ timezoneId: "UTC" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "files", { fs: filesView() });
  await expect(page.getByRole("option", { name: "Goa trip.zip," })).toBeVisible();
});

test("the page is white, and the chosen place and row are on the chosen fill", async ({ page }) => {
  await showDocuments(page);
  const look = await page.evaluate(() => {
    const bg = (sel: string) => getComputedStyle(document.querySelector(sel)!).backgroundColor;
    return {
      frame: bg(".app-frame"),
      place: bg('.place[aria-current="true"]'),
      row: bg(".item.sel"),
      side: getComputedStyle(document.querySelector(".side")!).width,
      heading: getComputedStyle(document.querySelector('.crumb[aria-current="page"]')!).fontSize,
    };
  });
  expect(look).toEqual({ frame: "rgb(255, 255, 255)", place: "rgb(231, 238, 252)", row: "rgb(231, 238, 252)", side: "170px", heading: "17px" });
});

// The grid's class is `list grid` and the list's `list rows`: a rule for the
// list mustn't reach the grid.
test("the grid lays its items out side by side, and the list one row under another", async ({ page }) => {
  await showDocuments(page);
  const look = () =>
    page.evaluate(() => {
      const list = document.querySelector<HTMLElement>('[data-pap-key="files.list"]')!;
      const items = [...list.querySelectorAll<HTMLElement>(".item")].slice(0, 2).map((i) => i.getBoundingClientRect());
      return {
        display: getComputedStyle(list).display,
        sideBySide: items[0].top === items[1].top,
        narrow: items[0].width < list.clientWidth / 2,
      };
    });
  expect(await look()).toEqual({ display: "flex", sideBySide: false, narrow: false });
  await page.getByRole("button", { name: "Grid", exact: true }).click();
  expect(await look()).toEqual({ display: "grid", sideBySide: true, narrow: true });
});

test("how many things a folder holds, and dates in a word", async ({ page }) => {
  await showDocuments(page);
  const row = async (name: string) => page.getByRole("option", { name: `${name},` }).locator(".col").allTextContents();
  expect(await row("Bakery")).toEqual(["8 items", "Today"]);
  expect(await row("Taxes 2026")).toEqual(["12 items", "Monday"]);
  expect(await row("Bakery plan.docx")).toEqual(["48 KB", "9:32"]);
  expect(await row("Holiday budget 2027.xlsx")).toEqual(["22 KB", "Yesterday"]);
  expect(await row("Rental contract 2026.docx")).toEqual(["64 KB", "2 Dec"]);
  // The exact date is in the side panel, and a pointer's rest away.
  await expect(page.getByRole("complementary", { name: "Preview" })).toContainText("17 Dec 2026, 9:32");
  await expect(page.getByRole("option", { name: "Menu, winter.pdf," }).locator(".date")).toHaveAttribute("title", "28 Nov 2026, 12:00");
  // Home's files are from 2023: the year is said.
  await page.getByRole("button", { name: "Home", exact: true }).first().click();
  await expect(page.getByRole("option", { name: "Goa trip.zip," }).locator(".date")).toHaveText("14 Nov 2023");
});

test("Recent is the first place in the side bar", async ({ page }) => {
  const places = page.getByRole("navigation", { name: "Places" });
  await expect(places.getByRole("button").first()).toHaveText("Recent");
  await expect(places.getByRole("button", { name: "Recent" })).toHaveCount(1);
  await places.getByRole("button", { name: "Recent" }).click();
  await expect(places.getByRole("button", { name: "Recent" })).toHaveAttribute("aria-current", "true");
  await expect(page.getByRole("option", { name: "Bakery plan.docx," })).toBeVisible();
});

test("search is a button that opens a field, by the pointer and by Ctrl+F", async ({ page }) => {
  await showDocuments(page);
  const field = page.getByRole("searchbox", { name: "Filter this folder" });
  const button = page.getByRole("button", { name: "Search this folder" });
  await expect(field).toHaveCount(0);
  await button.click();
  await expect(field).toBeFocused();
  await page.keyboard.type("bakery");
  await expect(page.getByRole("option")).toHaveCount(2);
  // Escape clears it and gives the list the keyboard; the button is back.
  await page.keyboard.press("Escape");
  await expect(page.getByRole("option")).toHaveCount(8);
  await expect(page.getByRole("listbox", { name: "Files" })).toBeFocused();
  await expect(button).toBeVisible();
  await page.keyboard.press("Control+f");
  await expect(field).toBeFocused();
  // Left empty, it goes; with words in it, it stays.
  await page.keyboard.press("Tab");
  await expect(field).toHaveCount(0);
  await page.keyboard.press("Control+f");
  await expect(field).toBeFocused();
  await page.keyboard.type("menu");
  await page.keyboard.press("Tab");
  await expect(field).toHaveValue("menu");
});

test("More has New folder, the sorting and the folders from everywhere", async ({ page }) => {
  await showDocuments(page);
  const more = page.getByRole("button", { name: "More", exact: true });
  const item = (name: string) => page.getByRole("menuitem", { name, exact: true });
  const names = () => page.getByRole("option").locator(".name").allTextContents();

  // By the keyboard: the menu opens on its first item, and Escape gives the button back.
  await more.press("Enter");
  await expect(item("New folder")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(more).toBeFocused();

  await more.click();
  await item("Size").click();
  await more.click();
  await item("Smallest or oldest first ✓").click();
  expect((await names()).slice(2, 4)).toEqual(["Menu, winter.pdf", "Rental contract 2026.docx"]);
  // Sorted by kind, the list says each one's kind.
  await expect(page.locator(".col.kind")).toHaveCount(0);
  await more.click();
  await item("Kind").click();
  await expect(page.getByRole("option", { name: "Menu, winter.pdf," }).locator(".kind")).toHaveText("PDF");

  await more.click();
  await item("New folder").click();
  await expect(page.getByRole("textbox", { name: "New name" })).toBeFocused();
  await page.keyboard.press("Escape");

  await more.click();
  await item("All documents").click();
  await expect(page.locator('.crumb[aria-current="page"]')).toHaveText("All documents");
  await expect(page.getByRole("option", { name: "March orders.xlsx," })).toHaveCount(0);
  await expect(page.getByRole("option", { name: "Menu, winter.pdf," })).toBeVisible();

  // A press anywhere else closes the menu.
  await more.click();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.getByRole("listbox", { name: "Files" }).click({ position: { x: 20, y: 400 } });
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("golden files-list", async ({ page }) => {
  await showDocuments(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("files-list.png");
});

test("golden files-grid", async ({ page }) => {
  await showDocuments(page);
  await page.getByRole("button", { name: "Grid", exact: true }).click();
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("files-grid.png");
});

test("golden files-zip-lines", async ({ page }) => {
  await showZipLines(page);
  await expect(page.getByRole("region", { name: "Zip files" })).toContainText("Photos 2025 is ready.");
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("files-zip-lines.png");
});

test("golden files-high-contrast", async ({ page }) => {
  await page.emulateMedia({ contrast: "more" });
  await expect(page.locator("html")).toHaveAttribute("data-hc", "");
  await showDocuments(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("files-high-contrast.png");
});

test("a size just under the next unit is said in that unit", async ({ page }) => {
  await page.evaluate((parent) => {
    const fs = window.__mockApp!.fs!;
    const file = (n: number, name: string, size: number) => ({ token: `c00000000000000000000000000003${String(n).padStart(2, "0")}`, name, parent, is_dir: false, size });
    fs.items.push(file(0, "Almost a megabyte.bin", 999_600), file(1, "Almost a gigabyte.bin", 999_600_000), file(2, "Small.txt", 1_500));
  }, DOCUMENTS);
  await showDocuments(page);
  const size = (name: string) => page.getByRole("option", { name: `${name},` }).locator(".size");
  await expect(size("Almost a megabyte.bin")).toHaveText("1.0 MB");
  await expect(size("Almost a gigabyte.bin")).toHaveText("1.0 GB");
  await expect(size("Small.txt")).toHaveText("1.5 KB");
});
