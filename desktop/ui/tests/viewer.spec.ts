// The Viewer as a white window (board PvViewer, the "Viewer window"): the
// file's text is a white page with a hairline edge on a grey desk, in ink;
// find and "Show more" sit in white bars. The host's answers are canned
// (src/lib/mock-appbridge.ts replies); the real host is Rust.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, mountApp, setReply } from "./harness";

const TEXT = [
  "Oven guide",
  "",
  "Heat the oven for 40 minutes before the first tray. Keep the door closed while the bread rises.",
  "",
  "Sourdough bakes for 45 minutes. Focaccia needs 25. Turn the trays once, halfway through.",
  "",
  "Let the oven cool before you clean it.",
].join("\n");

const INFO = { name: "Oven guide.txt", encoding: "UTF-8", binary: false, size: TEXT.length };

async function open(page: Page, chunk: { next: number | null; lossy: boolean } = { next: null, lossy: false }) {
  await mountApp(page, "viewer", { replies: { viewer_info: INFO, viewer_text: { text: TEXT, ...chunk } } });
  await expect(page.getByRole("region", { name: "File text" })).toContainText("Let the oven cool");
}

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

test("the text is a white page in ink on a grey desk", async ({ page }) => {
  await open(page);
  const look = await page.evaluate(() => {
    const css = (sel: string) => getComputedStyle(document.querySelector(sel)!);
    return {
      frame: css(".app-frame").backgroundColor,
      desk: css(".scroll").backgroundColor,
      page: css(".text").backgroundColor,
      edge: css(".text").borderTopColor,
      ink: css(".text").color,
    };
  });
  expect(look).toEqual({
    frame: "rgb(255, 255, 255)",
    desk: "rgb(245, 246, 248)",
    page: "rgb(255, 255, 255)",
    edge: "rgb(232, 234, 239)",
    ink: "rgb(18, 21, 28)",
  });
});

test("a page of prose (.txt, .md) is in the interface font", async ({ page }) => {
  await open(page);
  await expect(page.locator(".text")).toHaveAttribute("data-kind", "prose");
  expect(await page.evaluate(() => getComputedStyle(document.querySelector(".text")!).fontFamily)).toMatch(/^Inter,/);
});

test("code keeps the code font, so columns line up", async ({ page }) => {
  await mountApp(page, "viewer", {
    replies: { viewer_info: { ...INFO, name: "bake.rs" }, viewer_text: { text: "fn main() {}", next: null, lossy: false } },
  });
  await expect(page.getByRole("region", { name: "File text" })).toContainText("fn main");
  await expect(page.locator(".text")).toHaveAttribute("data-kind", "code");
  expect(await page.evaluate(() => getComputedStyle(document.querySelector(".text")!).fontFamily)).toMatch(/IBM Plex Mono/);
});

test("find and Show more sit in white bars, Show more the one blue button", async ({ page }) => {
  await open(page, { next: 2 * 1024 * 1024, lossy: true });
  await page.getByRole("region", { name: "File text" }).focus();
  await page.keyboard.press("Control+f");
  await page.getByLabel("Find in this page").fill("oven");
  await expect(page.getByRole("status").filter({ hasText: /^1 of 3$/ })).toBeVisible();
  const look = await page.evaluate(() => {
    const css = (sel: string) => getComputedStyle(document.querySelector(sel)!);
    return {
      find: css(".find").backgroundColor,
      field: css(".find input").backgroundColor,
      count: css(".count").color,
      bar: css(".bar").backgroundColor,
      more: [css(".primary").backgroundColor, css(".primary").color],
      lossy: css(".lossy").color,
    };
  });
  expect(look).toEqual({
    find: "rgb(255, 255, 255)",
    field: "rgb(245, 246, 248)",
    count: "rgb(102, 109, 124)",
    bar: "rgb(255, 255, 255)",
    more: ["rgb(31, 79, 196)", "rgb(255, 255, 255)"],
    lossy: "rgb(102, 109, 124)",
  });
  expect(await serious(page)).toEqual([]);
});

test("viewer golden", async ({ page }) => {
  await open(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("viewer.png");
  expect(await serious(page)).toEqual([]);
});

test("Edit opens this file in the text editor, or says why not", async ({ page }) => {
  await open(page);
  await setReply(page, "viewer_edit", null);
  const edit = page.getByRole("button", { name: "Edit" });
  await edit.click();
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "viewer_edit")).toEqual([{ call: "viewer_edit" }]);
  await setReply(page, "viewer_edit", { err: "The text editor didn't start, so this file can't be edited now." });
  await edit.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toHaveText("The text editor didn't start, so this file can't be edited now.");
});

test("a file that isn't text has no Edit", async ({ page }) => {
  await mountApp(page, "viewer", { replies: { viewer_info: { ...INFO, binary: true } } });
  await expect(page.getByText("This file isn't text")).toBeVisible();
  await expect(page.getByRole("button", { name: "Edit" })).toHaveCount(0);
});

test("a word typed in the find box stays whole", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Control+f");
  await page.keyboard.type("oven");
  await expect(page.getByLabel("Find in this page")).toHaveValue("oven");
  await expect(page.getByRole("status").filter({ hasText: /^1 of 3$/ })).toBeVisible();
});

test("the match is marked in the text, and the mark moves and goes", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Control+f");
  await expect(page.getByLabel("Find in this page")).toBeFocused();
  const picture = async () => (await page.locator(".text").screenshot()).toString("base64");
  const plain = await picture();
  await page.keyboard.type("oven");
  await expect.poll(picture).not.toBe(plain);
  const first = await picture();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("status").filter({ hasText: /^2 of 3$/ })).toBeVisible();
  await expect.poll(picture).not.toBe(first);
  expect(await picture()).not.toBe(plain);
  await page.getByLabel("Find in this page").fill("");
  await expect.poll(picture).toBe(plain);
});
