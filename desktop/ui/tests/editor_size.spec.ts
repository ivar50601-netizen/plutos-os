// How the text editor does with big texts. The limits in src/apps/editor/limits.ts come from here.
import { expect, test, type Page } from "@playwright/test";
import { MAX_LINE, MAX_LINES, MAX_TEXT } from "../src/apps/editor/limits";
import { mountApp } from "./harness";

const FILE = { name: "big.txt", saved: true, encoding: "UTF-8", lines: "unix", mixed: false, lossy: false };
const LINE = "2026-12-23 10:41:07 oven 3 door open, 214 degrees, 12 loaves\n";
/** The most a key may take to show, in milliseconds: typing still feels quick. */
const QUICK = 50;

const log = (bytes: number) => LINE.repeat(Math.ceil(bytes / LINE.length)).slice(0, bytes);

async function open(page: Page, text: string) {
  await mountApp(page, "editor", { replies: { editor_open: { file: FILE, text, unsaved: false, kept: false, problem: null } } });
  await page.setViewportSize({ width: 960, height: 640 });
  await expect(page.getByRole("textbox", { name: "Text", exact: true })).toBeFocused();
  await page.evaluate((length) => {
    const mock = window.__mockApp!;
    let len = length;
    Object.defineProperty(mock.replies, "editor_change", {
      get() {
        const { del, text } = (mock.calls.at(-1) as unknown as { args: { del: number; text: string } }).args;
        len += text.length - del;
        return { len, unsaved: true };
      },
    });
  }, text.length);
}

/** How long each of `keys` takes until it is on the screen: the middle one and the slowest. */
async function time(page: Page, keys: string[]): Promise<{ middle: number; slowest: number }> {
  await page.evaluate(() => {
    const times: number[] = [];
    (window as unknown as { times: number[] }).times = times;
    window.addEventListener(
      "keydown",
      () => {
        const from = performance.now();
        const { port1, port2 } = new MessageChannel();
        port1.onmessage = () => times.push(performance.now() - from);
        requestAnimationFrame(() => port2.postMessage(null));
      },
      true,
    );
  });
  for (let i = 0; i < keys.length; i++) {
    await page.keyboard.press(keys[i]!);
    await page.waitForFunction((n) => (window as unknown as { times: number[] }).times.length > n, i);
  }
  const times = (await page.evaluate(() => (window as unknown as { times: number[] }).times)).sort((a, b) => a - b);
  return { middle: Math.round(times[times.length >> 1]!), slowest: Math.round(times.at(-1)!) };
}

// Each letter goes over a chosen one, so the text never grows past the limit.
const typing = Array.from({ length: 12 }, () => ["Shift+ArrowRight", "x"]).flat();

for (const [name, text, held] of [
  ["half the limit", () => log(MAX_TEXT / 2), true],
  ["the limit", () => log(MAX_TEXT), true],
  ["twice the limit", () => log(MAX_TEXT * 2), false],
  ["the most lines", () => "ab\n".repeat(MAX_LINES - 1), true],
  ["the longest line", () => `${"word ".repeat(MAX_LINE / 5)}\n`.repeat(3), true],
] as const) {
  test(`typing in ${name} is quick`, async ({ page }) => {
    const body = text();
    const from = Date.now();
    await open(page, body);
    const opened = Date.now() - from;
    const start = await time(page, typing);
    await page.keyboard.press("Control+End");
    const end = await time(page, ["Shift+ArrowLeft", "x", "ArrowLeft", "Shift+ArrowLeft", "x", "ArrowUp"]);
    console.log(`${name}: ${body.length} characters, open ${opened} ms, a key ${start.middle} ms (${start.slowest}), at the end ${end.middle} ms (${end.slowest})`);
    if (!held) return;
    expect(start.middle).toBeLessThan(QUICK);
    expect(end.middle).toBeLessThan(QUICK);
  });
}

test("a text past the limit is refused in plain words", async ({ page }) => {
  await open(page, log(MAX_TEXT));
  await page.keyboard.type("x");
  await expect(page.getByRole("alert")).toContainText("That would make the text too long. The most is 10 MB.");
});

test("the most lines: the end can be reached, and a zoom that WebKit can't lay out is refused", async ({ page }) => {
  await open(page, "ab\n".repeat(MAX_LINES - 1));
  await page.evaluate(() => document.documentElement.style.setProperty("--text-scale", "1.5"));
  const caretSeen = () =>
    page.evaluate(() => {
      const s = document.getSelection()!;
      const r = (s.focusNode as Element).lastElementChild!.getBoundingClientRect();
      const box = document.querySelector(".scroll")!.getBoundingClientRect();
      return r.top >= box.top && r.bottom <= box.bottom;
    });
  await page.keyboard.press("Control+End");
  await expect(page.locator(".footer .where")).toHaveText("Line 500,000, column 1");
  expect(await caretSeen()).toBe(true);
  for (let i = 0; i < 10; i++) await page.keyboard.press("Control+=");
  await expect(page.getByText("This text is too long to show any larger.")).toBeVisible();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Control+End");
  expect(await caretSeen()).toBe(true);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toContainText("That would make too many lines. The most is 500,000.");
});
