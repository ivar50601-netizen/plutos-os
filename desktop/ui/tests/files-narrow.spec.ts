// Files: in a narrow window the names stay readable (#490). The preview gives way first (it moves
// under the list), then the kind and date columns; the size goes last.
import { expect, test, type Page } from "@playwright/test";
import { filesView, NOW, showDocuments } from "./files-view";
import { mountApp } from "./harness";

test.use({ timezoneId: "UTC" });

/** The least width a name gets, in CSS pixels. */
const READABLE = 120;

async function open(page: Page, width: number, byKind: boolean) {
  await page.clock.setFixedTime(NOW);
  // mountApp gives Files its 1200 px window; the window is then made narrower.
  await mountApp(page, "files", { fs: filesView() });
  await page.setViewportSize({ width, height: 800 });
  expect(await page.evaluate(() => window.innerWidth)).toBe(width);
  await showDocuments(page);
  if (byKind) {
    await page.getByRole("button", { name: "More", exact: true }).click();
    await page.getByRole("menuitem", { name: "Kind", exact: true }).click();
    await expect(page.locator(".list.rows.kinds")).toHaveCount(1);
  }
}

/** Each row's box for `cell`, for the rows that have one shown. */
const boxes = (page: Page, cell: string) =>
  page.locator(`.list.rows .item > ${cell}`).evaluateAll((els) =>
    els
      .map((e) => e.getBoundingClientRect())
      .filter((r) => r.width > 1 && r.height > 1)
      .map((r) => ({ x: Math.round(r.x), right: Math.round(r.right), width: r.width })),
  );

for (const width of [1200, 800, 683, 640]) {
  for (const byKind of [false, true]) {
    test(`at ${width} px${byKind ? ", sorted by kind," : ""} every name is readable and the columns line up`, async ({ page }) => {
      await open(page, width, byKind);
      const name = page.getByRole("option", { name: "Rental contract 2026.docx," }).locator(".name");
      await expect(name).toBeVisible();
      await expect(name).toHaveText("Rental contract 2026.docx");
      const names = await boxes(page, ".name");
      expect(names.length).toBeGreaterThan(5);
      for (const n of names) expect(n.width).toBeGreaterThanOrEqual(READABLE);
      // Each column starts at the same place in every row, and after the name.
      for (const cell of [".size", ".kind", ".date"]) {
        const cells = await boxes(page, cell);
        expect(new Set(cells.map((c) => c.x)).size, cell).toBeLessThanOrEqual(1);
        for (const c of cells) expect(c.x, cell).toBeGreaterThanOrEqual(names[0]!.right);
      }
      // The size stays at every width here.
      expect((await boxes(page, ".size")).length).toBeGreaterThan(5);
    });
  }
}

test("the preview is beside the list in a wide window and moves under it in a narrow one", async ({ page }) => {
  await open(page, 1200, false);
  const preview = page.locator("aside.preview");
  const list = page.locator(".listwrap");
  await expect(preview).toBeVisible();
  let [p, l] = [(await preview.boundingBox())!, (await list.boundingBox())!];
  expect(p.x).toBeGreaterThanOrEqual(l.x + l.width - 1);
  await page.setViewportSize({ width: 800, height: 800 });
  // Still there, with what it says about the chosen file, under the list.
  await expect(preview).toBeVisible();
  await expect(preview.getByRole("heading", { name: "Bakery plan.docx" })).toBeVisible();
  [p, l] = [(await preview.boundingBox())!, (await list.boundingBox())!];
  expect(p.y).toBeGreaterThanOrEqual(l.y + l.height - 1);
  expect(p.width).toBeGreaterThan(400);
  // The date is still there at 800 px.
  expect((await boxes(page, ".date")).length).toBeGreaterThan(5);
});
