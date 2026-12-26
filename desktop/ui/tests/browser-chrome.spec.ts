// Plutos Browser's chrome (Task 45b): the browser's own buttons, a Plutos web
// app above the page. The page itself is a native WebKit view the browser
// places over the page area this page reports; here the host is
// src/lib/mock-appbridge.ts (the real one is pikko-browser, tested in the rig:
// desktop/docker/cc-tests/t_browser_window.sh).
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { BrowserState } from "../src/gen/apps/BrowserState";
import type { TabView } from "../src/gen/apps/TabView";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

const tab = (t: Partial<TabView> = {}): TabView => ({
  id: 1,
  title: "Example Domain",
  url: "https://example.com/",
  loading: false,
  security: "secure",
  can_back: false,
  can_forward: false,
  ...t,
});

const state = (t: Partial<TabView> = {}, refused = false): BrowserState => ({
  tabs: refused ? [] : [tab(t)],
  front: 1,
  refused,
});

const EMPTY: BrowserState = { tabs: [tab({ title: "", url: "", security: "not_secure", blank: true })], front: 1, refused: false };

async function open(page: Page, first: BrowserState = EMPTY) {
  await mountApp(page, "browser", { replies: { browser_ready: first } });
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "browser_ready"));
}

// A combobox: the address bar suggests from history and bookmarks (Task 45c).
const address = (page: Page) => page.getByRole("combobox", { name: "Address" });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const security = (page: Page) => page.getByTestId("security");

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

test("the address bar opens what was typed and shows where the page is", async ({ page }) => {
  await open(page);
  // A new window waits for an address, with the bar ready to type in.
  await expect(address(page)).toBeFocused();
  await expect(page.getByRole("combobox", { name: "Search the web" })).toBeVisible();
  await address(page).fill("https://example.com/");
  await address(page).press("Enter");
  expect((await appCalls(page)).filter((c) => c.call === "browser_navigate")).toEqual([
    { call: "browser_navigate", args: { input: "https://example.com/" } },
  ]);
  await emitApp(page, { event: "browser_state", data: state({ loading: true, title: "" }) });
  await expect(address(page)).toHaveValue("https://example.com/");
  await emitApp(page, { event: "browser_state", data: state() });
  await expect(page.getByRole("combobox", { name: "Search the web" })).toBeHidden();
  // While the person edits, a new state never overwrites what they type.
  await address(page).fill("https://exa");
  await emitApp(page, { event: "browser_state", data: state({ title: "Example again" }) });
  await expect(address(page)).toHaveValue("https://exa");
  // Escape puts the page's own address back.
  await address(page).press("Escape");
  await expect(address(page)).toHaveValue("https://example.com/");
});

test("a refused address says why in plain words", async ({ page }) => {
  await open(page);
  await setReply(page, "browser_navigate", { err: "Type a full web address, starting with https://." });
  await address(page).fill("example");
  await address(page).press("Enter");
  await expect(page.getByRole("alert")).toHaveText("Type a full web address, starting with https://.");
  // Typing again clears it.
  await address(page).press("End");
  await address(page).type(".com");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("back, forward, reload and stop follow the page", async ({ page }) => {
  await open(page, state());
  await expect(button(page, "Back")).toBeDisabled();
  await expect(button(page, "Forward")).toBeDisabled();
  await expect(button(page, "Reload")).toBeEnabled();
  await emitApp(page, { event: "browser_state", data: state({ can_back: true, can_forward: true }) });
  await button(page, "Back").click();
  await button(page, "Forward").click();
  await button(page, "Reload").click();
  // While it loads, Reload becomes Stop.
  await emitApp(page, { event: "browser_state", data: state({ loading: true, can_back: true }) });
  await expect(button(page, "Reload")).toHaveCount(0);
  await button(page, "Stop").click();
  const sent = (await appCalls(page)).map((c) => c.call).filter((c) => c.startsWith("browser_") && c !== "browser_page_area");
  expect(sent).toEqual(["browser_ready", "browser_back", "browser_forward", "browser_reload", "browser_stop"]);
  // The keys do the same from the chrome.
  await emitApp(page, { event: "browser_state", data: state({ can_back: true, can_forward: true }) });
  await page.locator("body").press("Alt+ArrowLeft");
  await page.locator("body").press("Alt+ArrowRight");
  await page.locator("body").press("Control+r");
  await page.locator("body").press("Control+l");
  await expect(address(page)).toBeFocused();
  const keys = (await appCalls(page)).map((c) => c.call).filter((c) => c.startsWith("browser_") && c !== "browser_page_area");
  expect(keys.slice(5)).toEqual(["browser_back", "browser_forward", "browser_reload"]);
});

// An effect runs a frame after the page is drawn, and a key can arrive first.
test("a key pressed just as Forward comes on still counts", async ({ page }) => {
  await open(page, state());
  await expect(button(page, "Forward")).toBeDisabled();
  await page.evaluate(async (e) => {
    const forward = document.querySelector<HTMLButtonElement>('button[aria-label="Forward"]')!;
    const on = new Promise<void>((done) => {
      const seen = new MutationObserver(() => {
        if (forward.disabled) return;
        seen.disconnect();
        done();
      });
      seen.observe(forward, { attributes: true });
    });
    window.__pikko!.onEvent(JSON.stringify(e));
    await on;
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", altKey: true, bubbles: true, cancelable: true }));
  }, { event: "browser_state", data: state({ can_forward: true }) });
  await expect.poll(async () => (await appCalls(page)).map((c) => c.call)).toContain("browser_forward");
});

test("the lock says how safe the connection is", async ({ page }) => {
  await open(page, state());
  await expect(security(page)).toHaveAttribute("data-security", "secure");
  await expect(security(page)).toHaveAccessibleName("Secure connection");
  await emitApp(page, { event: "browser_state", data: state({ url: "http://example.com/", security: "not_secure" }) });
  await expect(security(page)).toHaveAttribute("data-security", "not_secure");
  await expect(security(page)).toHaveText("Not secure");
  await emitApp(page, {
    event: "browser_state",
    data: state({ url: "https://self-signed.example/", security: "error", title: "" }),
  });
  await expect(security(page)).toHaveAttribute("data-security", "error");
  await expect(security(page)).toHaveText("Not safe");
  // No address, no lock.
  await emitApp(page, { event: "browser_state", data: EMPTY });
  await expect(security(page)).toHaveCount(0);
});

test("the page area is reported to the host, and again when the window changes", async ({ page }) => {
  await open(page, state());
  const areas = async () =>
    (await appCalls(page)).filter((c) => c.call === "browser_page_area").map((c) => ("args" in c ? c.args : null));
  await expect.poll(async () => (await areas()).length).toBeGreaterThan(0);
  const first = (await areas()).at(-1) as { rect: { x: number; y: number; width: number; height: number } };
  const area = await page.getByTestId("page-area").boundingBox();
  expect(first.rect).toEqual({
    x: Math.round(area!.x),
    y: Math.round(area!.y),
    width: Math.round(area!.width),
    height: Math.round(area!.height),
  });
  // Below the buttons, the window's whole width.
  expect(first.rect.y).toBeGreaterThan(0);
  expect(first.rect.width).toBe(1200);
  await page.setViewportSize({ width: 900, height: 600 });
  await expect.poll(async () => ((await areas()).at(-1) as { rect: { width: number } }).rect.width).toBe(900);
});

test("the refusal screen offers Firefox and nothing else", async ({ page }) => {
  await open(page, state({}, true));
  await expect(page.getByRole("heading", { name: "This computer can't run web pages safely." })).toBeVisible();
  await expect(address(page)).toBeDisabled();
  await expect(button(page, "Back")).toBeDisabled();
  await expect(button(page, "Reload")).toBeDisabled();
  await button(page, "Open Firefox").click();
  const sent = (await appCalls(page)).map((c) => c.call);
  expect(sent).toContain("browser_open_firefox");
  expect(sent).not.toContain("browser_page_area");
  expect(await serious(page)).toEqual([]);
});

test("the refusal screen says when Firefox can't start", async ({ page }) => {
  await open(page, state({}, true));
  await setReply(page, "browser_open_firefox", { err: "Firefox isn't installed." });
  await button(page, "Open Firefox").click();
  await expect(page.getByRole("alert")).toHaveText("Firefox isn't installed.");
});

test("no serious accessibility problems", async ({ page }) => {
  await open(page, state({ can_back: true }));
  expect(await serious(page)).toEqual([]);
});
