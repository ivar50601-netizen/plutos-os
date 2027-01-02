// Plutos Browser's tools (Task 45d): the menu, the downloads and the bookmarks in the popover
// (dist/apps/browser/popover, the small chrome view laid over the page), and the find bar and the
// permission bar in the chrome. The host is src/lib/mock-appbridge.ts here; the real one is Rust
// (desktop/apps/browser), tested in the rig by docker/cc-tests/t_browser_tools.sh.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { BrowserState } from "../src/gen/apps/BrowserState";
import type { BrowserTools } from "../src/gen/apps/BrowserTools";
import { appCalls, emitApp, mountApp } from "./harness";

function state(tools: Partial<BrowserTools> = {}): BrowserState {
  return {
    tabs: [
      {
        id: 1,
        title: "Example",
        url: "https://example.com/news",
        loading: false,
        security: "secure",
        can_back: false,
        can_forward: false,
      },
    ],
    front: 1,
    refused: false,
    tools: {
      zoom: 1,
      find: null,
      ask: null,
      popover: null,
      downloads: [],
      bookmarks: [],
      bookmarked: false,
      reader: false,
      ...tools,
    },
  };
}

const show = (page: Page, tools: Partial<BrowserTools>) =>
  emitApp(page, { event: "browser_state", data: state(tools) });

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const callsNamed = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name);

test("the menu's items each ask the host", async ({ page }) => {
  await mountApp(page, "browser/popover", { replies: { browser_ready: state({ popover: "menu", zoom: 1.25 }) } });
  const menu = page.getByRole("menu", { name: "Browser menu" });
  await expect(menu).toBeVisible();
  // The first item has focus, so the keyboard works at once.
  await expect(page.getByRole("menuitem", { name: "Find in page" })).toBeFocused();
  await expect(page.getByRole("menuitem", { name: /Zoom 125%/ })).toHaveText("125%");

  await page.getByRole("menuitem", { name: "Find in page" }).click();
  await page.getByRole("menuitem", { name: "Zoom in" }).click();
  await page.getByRole("menuitem", { name: "Zoom out" }).click();
  await page.getByRole("menuitem", { name: /Zoom 125%/ }).click();
  await page.getByRole("menuitemcheckbox", { name: "Reader view" }).click();
  await page.getByRole("menuitem", { name: "Print…" }).click();
  await page.getByRole("menuitem", { name: "Downloads" }).click();
  await page.getByRole("menuitem", { name: "Bookmarks" }).click();
  const items = (await callsNamed(page, "browser_menu")).map((c) => (c as { args: { item: string } }).args.item);
  expect(items).toEqual(["find", "zoom_in", "zoom_out", "zoom_reset", "reader", "print", "downloads", "bookmarks"]);

  // Escape closes it.
  await page.keyboard.press("Escape");
  const last = (await callsNamed(page, "browser_menu")).at(-1) as { args: { item: string } };
  expect(last.args.item).toBe("close");

  // Reader view shows whether it is on.
  await show(page, { popover: "menu", reader: true });
  await expect(page.getByRole("menuitemcheckbox", { name: "Reader view" })).toHaveAttribute("aria-checked", "true");
  expect(await serious(page)).toEqual([]);
});

test("the menu answers the arrow keys", async ({ page }) => {
  await mountApp(page, "browser/popover", { replies: { browser_ready: state({ popover: "menu" }) } });
  await expect(page.getByRole("menuitem", { name: "Find in page" })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menuitem", { name: "Zoom out" })).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(page.getByRole("menuitem", { name: "About Plutos Browser" })).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(page.getByRole("menuitem", { name: "Bookmarks" })).toBeFocused();
  await page.keyboard.press("Home");
  await expect(page.getByRole("menuitem", { name: "Find in page" })).toBeFocused();
});

test("a running download of known size has a progress bar, an unknown size has none", async ({ page }) => {
  await mountApp(page, "browser/popover", {
    replies: {
      browser_ready: state({
        popover: "downloads",
        downloads: [
          { id: 1, name: "photos.zip", state: "running", received: 250, total: 1000, note: null },
          { id: 2, name: "live.mp4", state: "running", received: 5000, total: null, note: null },
          { id: 3, name: "empty.bin", state: "running", received: 0, total: 0, note: null },
          { id: 4, name: "report.pdf", state: "done", received: 2000, total: 2000, note: null },
        ],
      }),
    },
  });
  const list = page.getByRole("region", { name: "Downloads" });
  const bar = list.getByRole("progressbar", { name: "photos.zip" });
  await expect(bar).toHaveCount(1);
  await expect(bar).toHaveAttribute("aria-valuemin", "0");
  await expect(bar).toHaveAttribute("aria-valuemax", "100");
  await expect(bar).toHaveAttribute("aria-valuenow", "25");
  // The bar says the percentage; the words beside it are not read out a second time.
  await expect(list.getByText("Downloading, 25%")).toBeVisible();
  await expect(list.getByText("Downloading, 25%")).toHaveAttribute("aria-hidden", "true");
  // Without a bar the words are the only status, so they are read.
  await expect(list.getByText("Downloading, 5 KB")).not.toHaveAttribute("aria-hidden", "true");
  await expect(list.getByText("Done, 2 KB")).not.toHaveAttribute("aria-hidden", "true");
  // High contrast draws the track as an ink outline and the fill in ink.
  await page.evaluate(() => document.documentElement.setAttribute("data-hc", ""));
  const track = await bar.evaluate((el) => {
    const t = getComputedStyle(el);
    const f = getComputedStyle(el.firstElementChild!);
    return { trackBg: t.backgroundColor, trackEdge: t.boxShadow, fillBg: f.backgroundColor };
  });
  expect(track.trackBg).toBe("rgba(0, 0, 0, 0)");
  expect(track.trackEdge).not.toBe("none");
  expect(track.fillBg).not.toBe("rgba(0, 0, 0, 0)");
  // Unknown size: no bar, so no made-up percentage.
  await expect(list.getByRole("progressbar", { name: "live.mp4" })).toHaveCount(0);
  await expect(list.getByRole("progressbar", { name: "empty.bin" })).toHaveCount(0);
  await expect(list.getByText("Downloading, 4 KB")).toHaveCount(0);
  await expect(list.getByText("Downloading, 5 KB")).toBeVisible();
  // A finished download is not a bar.
  await expect(list.getByRole("progressbar", { name: "report.pdf" })).toHaveCount(0);
  await expect(list.getByRole("progressbar")).toHaveCount(1);
  expect(await serious(page)).toEqual([]);
});

test("downloads show names only, and open on a click", async ({ page }) => {
  await mountApp(page, "browser/popover", {
    replies: {
      browser_ready: state({
        popover: "downloads",
        downloads: [
          { id: 1, name: "report (1).pdf", state: "done", received: 2_400_000, total: 2_400_000, note: null },
          { id: 2, name: "photos.zip", state: "running", received: 500, total: 1000, note: null },
          { id: 3, name: "broken.iso", state: "failed", received: 10, total: null, note: null },
        ],
      }),
    },
  });
  const list = page.getByRole("region", { name: "Downloads" });
  await expect(list.getByText("report (1).pdf")).toBeVisible();
  await expect(list.getByText("Done, 2.4 MB")).toBeVisible();
  await expect(list.getByText("Downloading, 50%")).toBeVisible();
  await expect(list.getByText("Stopped")).toBeVisible();
  // No folder is ever shown: the host sends none.
  await expect(list).not.toContainText("/");

  await page.getByRole("button", { name: "Open report (1).pdf" }).click();
  await page.getByRole("button", { name: "Cancel photos.zip" }).click();
  await page.getByRole("button", { name: "Show broken.iso in its folder" }).click();
  await page.getByRole("button", { name: "Clear list" }).click();
  const ops = (await callsNamed(page, "browser_downloads")).map((c) => (c as { args: { op: unknown } }).args.op);
  expect(ops).toEqual([{ kind: "open", id: 1 }, { kind: "cancel", id: 2 }, { kind: "show", id: 3 }, { kind: "clear" }]);
  // A running download can't be opened.
  await expect(page.getByRole("button", { name: "Open photos.zip" })).toHaveCount(0);

  await page.getByRole("button", { name: "‹ Menu" }).click();
  expect(((await callsNamed(page, "browser_menu")).at(-1) as { args: { item: string } }).args.item).toBe("show");
  expect(await serious(page)).toEqual([]);

  await show(page, { popover: "downloads", downloads: [] });
  await expect(page.getByText("Nothing downloaded yet.")).toBeVisible();
});

test("bookmarks open and go", async ({ page }) => {
  await mountApp(page, "browser/popover", {
    replies: {
      browser_ready: state({
        popover: "bookmarks",
        bookmarks: [
          { id: 4, title: "தமிழ் செய்திகள்", url: "https://news.example.org/" },
          { id: 9, title: "Maps", url: "https://maps.example.com/" },
        ],
      }),
    },
  });
  await expect(page.getByRole("region", { name: "Bookmarks" })).toBeVisible();
  await page.getByRole("button", { name: /^தமிழ் செய்திகள் / }).click();
  await page.getByRole("button", { name: "Remove Maps" }).click();
  const ops = (await callsNamed(page, "browser_bookmark")).map((c) => (c as { args: { op: unknown } }).args.op);
  expect(ops).toEqual([{ kind: "open", id: 4 }, { kind: "remove", id: 9 }]);
  expect(await serious(page)).toEqual([]);
});

// The tracker list, EasyPrivacy (ADR-0037), is credited where the person can read it: the
// browser's About page names the list, its authors and its licences.
test("About credits the tracker list", async ({ page }) => {
  await mountApp(page, "browser/popover", { replies: { browser_ready: state({ popover: "menu" }) } });
  await page.getByRole("menuitem", { name: "About Plutos Browser" }).click();
  const last = (await callsNamed(page, "browser_menu")).at(-1) as { args: { item: string } };
  expect(last.args.item).toBe("about");

  await show(page, { popover: "about" });
  const about = page.getByRole("region", { name: "About Plutos Browser" });
  await expect(about).toBeVisible();
  await expect(about).toContainText("Plutos Browser");
  await expect(about).toContainText("Trackers are blocked with EasyPrivacy, by The EasyList authors (easylist.to)");
  await expect(about).toContainText("Creative Commons Attribution-ShareAlike 3.0");
  await expect(about).toContainText("GNU General Public License, version 3 or later");
  await expect(about).toContainText("Readability, by Mozilla");
  // Back to the menu, as from the other lists.
  await page.getByRole("button", { name: "‹ Menu" }).click();
  expect(((await callsNamed(page, "browser_menu")).at(-1) as { args: { item: string } }).args.item).toBe("show");
  expect(await serious(page)).toEqual([]);
});

test("nothing shows while the host says the popover is closed", async ({ page }) => {
  await mountApp(page, "browser/popover", { replies: { browser_ready: state({ popover: "menu" }) } });
  await expect(page.getByRole("menu")).toBeVisible();
  await show(page, { popover: null });
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("the find bar sends the text and shows the count", async ({ page }) => {
  await mountApp(page, "browser", {
    replies: { browser_ready: state({ find: { text: "", count: 0, found: true } }) },
  });
  const input = page.getByRole("searchbox", { name: "Find in page" });
  await expect(input).toBeFocused();
  await input.fill("apple");
  await show(page, { find: { text: "apple", count: 3, found: true } });
  await expect(page.getByRole("status")).toHaveText("3 matches");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Shift+Enter");
  await page.getByRole("button", { name: "Done" }).click();
  const finds = (await callsNamed(page, "browser_find")).map((c) => (c as { args: unknown }).args);
  expect(finds.at(0)).toEqual({ text: "apple", backwards: false });
  expect(finds.slice(-3)).toEqual([
    { text: "apple", backwards: false },
    { text: "apple", backwards: true },
    { text: "", backwards: false },
  ]);
  await show(page, { find: { text: "kiwi", count: 0, found: false } });
  await expect(page.getByRole("status")).toHaveText("Not on this page");
  expect(await serious(page)).toEqual([]);
});

test("a site's question is answered once, or remembered", async ({ page }) => {
  await mountApp(page, "browser", {
    replies: { browser_ready: state({ ask: { text: "maps.example.com wants to know your location.", can_remember: true } }) },
  });
  const bar = page.getByRole("alertdialog", { name: "Site permission" });
  await expect(bar).toContainText("maps.example.com wants to know your location.");
  await expect(bar.getByRole("checkbox", { name: "Remember for this site" })).not.toBeChecked();
  await bar.getByRole("button", { name: "Don't allow" }).click();
  await bar.getByRole("checkbox", { name: "Remember for this site" }).check();
  await bar.getByRole("button", { name: "Allow", exact: true }).click();
  const answers = (await callsNamed(page, "browser_permission")).map((c) => (c as { args: unknown }).args);
  expect(answers).toEqual([
    { allow: false, remember: false },
    { allow: true, remember: true },
  ]);
  expect(await serious(page)).toEqual([]);
  await show(page, { ask: null });
  await expect(bar).toHaveCount(0);
});

test("the star and the menu button in the chrome", async ({ page }) => {
  await mountApp(page, "browser", { replies: { browser_ready: state() } });
  await page.getByRole("button", { name: "Bookmark this page" }).click();
  await page.getByRole("button", { name: "Menu" }).click();
  expect((await callsNamed(page, "browser_bookmark")).map((c) => (c as { args: unknown }).args)).toEqual([
    { op: { kind: "toggle" } },
  ]);
  expect((await callsNamed(page, "browser_menu")).map((c) => (c as { args: unknown }).args)).toEqual([
    { item: "show" },
  ]);
  await show(page, { bookmarked: true, popover: "menu" });
  await expect(page.getByRole("button", { name: "Remove bookmark" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("button", { name: "Menu" })).toHaveAttribute("aria-expanded", "true");
});

test("a question that can't be remembered has no Remember box", async ({ page }) => {
  // A download nobody clicked, or any question in a private window.
  await mountApp(page, "browser", {
    replies: { browser_ready: state({ ask: { text: "example.com wants to download drive.txt.", can_remember: false } }) },
  });
  const bar = page.getByRole("alertdialog", { name: "Site permission" });
  await expect(bar).toContainText("example.com wants to download drive.txt.");
  await expect(bar.getByRole("checkbox")).toHaveCount(0);
  await bar.getByRole("button", { name: "Allow", exact: true }).click();
  expect((await callsNamed(page, "browser_permission")).map((c) => (c as { args: unknown }).args)).toEqual([
    { allow: true, remember: false },
  ]);
});

test("a download that couldn't be kept says why", async ({ page }) => {
  await mountApp(page, "browser/popover", {
    replies: {
      browser_ready: state({
        popover: "downloads",
        downloads: [{ id: 5, name: "x.pdf", state: "done", received: 40, total: 40, note: "Not opened: this isn't a PDF file." }],
      }),
    },
  });
  await expect(page.getByText("Not opened: this isn't a PDF file.")).toBeVisible();
});
