// How Plutos Browser looks (the approved drawing of 2026-12-25): white windows
// with the tabs over one rounded address field, a new tab page made only of
// this computer's own history and bookmarks, and a private window that is dark
// and says what it keeps. The host is src/lib/mock-appbridge.ts; every site
// and page here is a sample.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { BrowserStart } from "../src/gen/apps/BrowserStart";
import type { BrowserState } from "../src/gen/apps/BrowserState";
import type { BrowserTools } from "../src/gen/apps/BrowserTools";
import type { TabView } from "../src/gen/apps/TabView";
import { appCalls, emitApp, mountApp } from "./harness";

// A Wednesday, so that a page read on Monday has a weekday's name.
const NOW = new Date("2026-06-10T12:00:00");
const daysAgo = (n: number) => NOW.getTime() - n * 24 * 60 * 60 * 1000;

const tab = (t: Partial<TabView> = {}): TabView => ({
  id: 1,
  title: "",
  url: "",
  loading: false,
  security: "not_secure",
  can_back: false,
  can_forward: false,
  pinned: false,
  muted: false,
  group: null,
  note: null,
  needs_firefox: null,
  readable: false,
  blank: false,
  ...t,
});

const TOOLS: BrowserTools = {
  zoom: 1,
  find: null,
  ask: null,
  popover: null,
  downloads: [],
  bookmarks: [],
  bookmarked: false,
  reader: false,
};

const state = (s: Partial<BrowserState> = {}): BrowserState => ({
  window: 1,
  private: false,
  tabs: [tab({ blank: true })],
  front: 1,
  refused: false,
  web_app: null,
  tools: TOOLS,
  ...s,
});

const TWO = state({
  tabs: [
    tab({
      title: "Bread prices this week",
      url: "https://bread.example/prices",
      security: "secure",
      can_back: true,
    }),
    tab({ id: 2, title: "City library", url: "https://library.example/", security: "secure" }),
  ],
});

const START: BrowserStart = {
  sites: [
    { url: "https://library.example/", name: "City library" },
    { url: "https://bread.example/", name: "Bread prices" },
    { url: "https://trains.example/", name: "Trains" },
    { url: "https://recipes.example/", name: "Recipes" },
    { url: "https://weather.example/", name: "weather.example" },
    { url: "https://bank.example/", name: "My bank" },
  ],
  reading: [
    { url: "https://bread.example/loaf", title: "How to price a loaf", site: "bread.example", last_ms: daysAgo(0) },
    { url: "https://library.example/hours", title: "Opening hours", site: "library.example", last_ms: daysAgo(1) },
    { url: "https://trains.example/north", title: "Trains to the north", site: "trains.example", last_ms: daysAgo(2) },
  ],
};

async function open(page: Page, first: BrowserState, start: BrowserStart = START) {
  await page.clock.setFixedTime(NOW);
  await mountApp(page, "browser", {
    replies: { browser_ready: first, browser_start: start, pap_open: { on: true } },
  });
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "browser_ready"));
}

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const big = (page: Page) => page.getByRole("combobox", { name: "Search the web" });
const opened = async (page: Page) =>
  (await appCalls(page)).flatMap((c) => (c.call === "browser_navigate" ? [c.args.input] : []));
const ground = (page: Page) =>
  page.locator(".browser").evaluate((e) => getComputedStyle(e).backgroundColor);

test("a new tab shows the person's sites and what they read last", async ({ page }) => {
  await open(page, state());
  await expect(page.getByRole("heading", { name: "Carry on reading" })).toBeVisible();
  expect(await ground(page)).toBe("rgb(255, 255, 255)");
  const sites = page.getByRole("list", { name: "Your sites" });
  await expect(sites.getByRole("button")).toHaveCount(6);
  const reading = page.getByRole("list", { name: "Carry on reading" });
  await expect(reading.getByRole("button")).toHaveText([
    "How to price a loafbread.example, today",
    "Opening hourslibrary.example, yesterday",
    "Trains to the northtrains.example, Monday",
  ]);
  await expect(page).toHaveScreenshot("browser-newtab.png");
  expect(await serious(page)).toEqual([]);

  await sites.getByRole("button", { name: "Trains" }).click();
  await reading.getByRole("button", { name: /Opening hours/ }).click();
  await big(page).fill("bread prices");
  await big(page).press("Enter");
  expect(await opened(page)).toEqual(["https://trains.example/", "https://library.example/hours", "bread prices"]);

  // Once a page is on its way, the page area is the page's.
  await emitApp(page, { event: "browser_state", data: TWO });
  await expect(big(page)).toHaveCount(0);
});

test("the big field suggests like the address bar", async ({ page }) => {
  await open(page, state());
  await page.evaluate(() => {
    window.__mockApp!.replies.browser_suggest = [
      { kind: "open", url: "https://bread.example/", title: "Bread prices" },
      { kind: "search", words: "bread" },
    ];
  });
  await big(page).fill("bread");
  await expect(page.getByRole("option")).toHaveCount(2);
  await big(page).press("ArrowDown");
  await expect(page.getByRole("option").first()).toHaveAttribute("aria-selected", "true");
  // Escape closes the list and keeps the words.
  await big(page).press("Escape");
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(big(page)).toHaveValue("bread");
  await big(page).fill("bread ");
  await expect
    .poll(async () => (await appCalls(page)).flatMap((c) => (c.call === "browser_suggest" ? [c.args.text] : [])))
    .toEqual(["bread", "bread "]);
  // The line chosen before Escape isn't chosen any more.
  await expect(page.getByRole("option", { selected: true })).toHaveCount(0);
  await big(page).press("ArrowDown");
  await expect(page.getByRole("option").first()).toHaveAttribute("aria-selected", "true");
  await big(page).press("Enter");
  expect(await opened(page)).toEqual(["https://bread.example/"]);
});

test("a new person is told what will be here", async ({ page }) => {
  await open(page, state(), { sites: [], reading: [] });
  await expect(page.getByText("Sites you bookmark or open often show here")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Carry on reading" })).toHaveCount(0);
  await expect(big(page)).toHaveAttribute("placeholder", "Search or type an address");
  expect(await serious(page)).toEqual([]);
});

test("the assistant never hears which sites and pages a new tab shows", async ({ page }) => {
  await open(page, state());
  await expect(page.getByRole("heading", { name: "Carry on reading" })).toBeVisible();
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "pap_open"));
  await emitApp(page, { event: "pap_observed", data: { on: true } });
  const told = async () => JSON.stringify((await appCalls(page)).filter((c) => c.call === "pap_frame"));
  await expect.poll(told).toContain("browser.search");
  for (const s of START.sites) {
    expect(await told()).not.toContain(s.name);
    expect(await told()).not.toContain(s.url);
  }
  for (const r of START.reading) {
    expect(await told()).not.toContain(r.title);
    expect(await told()).not.toContain(r.site);
  }
});

test("two tabs over a page, and one ring round the address field", async ({ page }) => {
  await open(page, TWO);
  await expect(page.getByRole("tab", { name: "Bread prices this week" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("combobox", { name: "Address" })).toHaveValue("https://bread.example/prices");
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await expect(page).toHaveScreenshot("browser-two-tabs.png");
  expect(await serious(page)).toEqual([]);

  await page.locator("body").press("Control+l");
  await expect(page.getByRole("combobox", { name: "Address" })).toBeFocused();
  const outline = (sel: string) => page.locator(sel).evaluate((e) => getComputedStyle(e).outlineStyle);
  expect(await outline(".br-field")).toBe("solid");
  expect(await outline(".br-field .br-input")).toBe("none");
});

test("Downloads opens the downloads, and closes them", async ({ page }) => {
  await open(page, TWO);
  const key = page.getByRole("button", { name: "Downloads" });
  await key.click();
  await emitApp(page, {
    event: "browser_state",
    data: { ...TWO, tools: { ...TOOLS, popover: "downloads" } },
  });
  await expect(key).toHaveAttribute("aria-expanded", "true");
  await key.click();
  expect((await appCalls(page)).flatMap((c) => (c.call === "browser_menu" ? [c.args.item] : []))).toEqual([
    "downloads",
    "close",
  ]);
});

test("a private window is dark, says what it keeps, and asks for no history", async ({ page }) => {
  await open(page, state({ private: true }));
  await expect(page.getByRole("heading", { name: "Private window" })).toBeVisible();
  await expect(page.getByText("Private", { exact: true })).toBeVisible();
  await expect(page.getByText("Files you download stay on this computer.")).toBeVisible();
  expect(await ground(page)).toBe("rgb(18, 21, 28)");
  await expect(page).toHaveScreenshot("browser-private.png");
  expect(await serious(page)).toEqual([]);
  expect((await appCalls(page)).map((c) => c.call)).not.toContain("browser_start");
});

test("the More menu is a white card, and dark in a private window", async ({ page }) => {
  const menu = { ...TOOLS, popover: "menu" as const };
  await mountApp(page, "browser/popover", { replies: { browser_ready: { ...TWO, tools: menu } } });
  await expect(page.getByRole("menu", { name: "Browser menu" })).toBeVisible();
  const card = () => page.locator(".bt-pop").evaluate((e) => getComputedStyle(e).backgroundColor);
  expect(await card()).toBe("rgb(255, 255, 255)");
  await expect(page).toHaveScreenshot("browser-menu.png");
  expect(await serious(page)).toEqual([]);
  // The card ends after its last line, and a press under it closes it.
  await page.mouse.click(100, 580);
  expect((await appCalls(page)).flatMap((c) => (c.call === "browser_menu" ? [c.args.item] : []))).toEqual(["close"]);
  await emitApp(page, { event: "browser_state", data: { ...TWO, private: true, tools: menu } });
  await expect.poll(card).toBe("rgb(18, 21, 28)");
  expect(await serious(page)).toEqual([]);
});
