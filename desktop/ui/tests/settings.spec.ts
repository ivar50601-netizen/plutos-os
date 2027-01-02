// Settings' Wi-Fi and Displays pages, with src/lib/mock-appbridge.ts in
// place of the app host (the real backend is Rust: pikko-settings' net and
// displays modules, tested there and in the rig). The pages work nothing out:
// every list comes from the host, and every change is one call.
import { expect, test, type Page } from "@playwright/test";
import type { DisplayHeadView } from "../src/gen/apps/DisplayHeadView";
import type { DisplaysReply } from "../src/gen/apps/DisplaysReply";
import type { UpdateChannelReply } from "../src/gen/apps/UpdateChannelReply";
import type { UpdatesReply } from "../src/gen/apps/UpdatesReply";
import type { AiConnectorsReply } from "../src/gen/apps/AiConnectorsReply";
import type { WifiListReply } from "../src/gen/apps/WifiListReply";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

const WIFI: WifiListReply = {
  has_wifi: true,
  enabled: true,
  switched_off: false,
  networks: [
    { token: "n1", ssid: "Home", strength: 80, secure: true, active: true, saved: true, metered: false },
    { token: "n2", ssid: "Café", strength: 40, secure: false, active: false, saved: false, metered: false },
  ],
  saved: [
    { token: "s1", name: "Office", on: false, metered: false },
    { token: "s2", name: "Airport Free", on: false, metered: true },
  ],
  hotspot_on: false,
};

const BASE = {
  net_wired_list: [],
  net_vpn_list: [],
  net_proxy_get: { kind: "none" },
};

const wifiSection = (page: Page) => page.getByRole("list", { name: "Wi-Fi networks" });
const savedList = (page: Page) => page.getByRole("list", { name: "Saved networks" });

async function calls(page: Page, name: string) {
  return (await appCalls(page)).filter((c) => c.call === name);
}

test("saved networks out of range are listed and can be forgotten", async ({ page }) => {
  await mountApp(page, "settings", { page: "wifi", replies: { ...BASE, net_wifi_list: WIFI } });
  await expect(wifiSection(page).getByRole("button", { name: "Home", exact: true })).toBeVisible();
  await expect(savedList(page).getByRole("listitem")).toHaveCount(2);
  await expect(savedList(page)).toContainText("Office");

  // The host forgets it; the next list no longer has it.
  await setReply(page, "net_wifi_list", { ...WIFI, saved: WIFI.saved.slice(1) });
  await savedList(page).getByRole("button", { name: "Forget Office" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Forgot Office." })).toBeVisible();
  await expect(savedList(page).getByRole("listitem")).toHaveCount(1);
  expect(await calls(page, "net_wifi_forget")).toEqual([{ call: "net_wifi_forget", args: { token: "s1" } }]);
});

test("no saved-networks list when every saved network is in range", async ({ page }) => {
  await mountApp(page, "settings", { page: "wifi", replies: { ...BASE, net_wifi_list: { ...WIFI, saved: [] } } });
  await expect(wifiSection(page).getByRole("button", { name: "Home", exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Saved networks" })).toHaveCount(0);
});

test("saved networks stay listed while Wi-Fi is off", async ({ page }) => {
  await mountApp(page, "settings", {
    page: "wifi",
    replies: { ...BASE, net_wifi_list: { ...WIFI, enabled: false, networks: [] } },
  });
  await expect(page.getByText("Wi-Fi is off.")).toBeVisible();
  await expect(savedList(page).getByRole("listitem")).toHaveCount(2);
});

test("a network in range that was joined before can be forgotten", async ({ page }) => {
  await mountApp(page, "settings", { page: "wifi", replies: { ...BASE, net_wifi_list: WIFI } });
  await wifiSection(page).getByRole("button", { name: "Forget Home" }).click();
  await expect.poll(() => calls(page, "net_wifi_forget")).toEqual([{ call: "net_wifi_forget", args: { token: "n1" } }]);
  // A network never joined has nothing to forget.
  await expect(wifiSection(page).getByRole("button", { name: "Forget Café" })).toHaveCount(0);
});

test("the host's refusal is shown in its own words", async ({ page }) => {
  await mountApp(page, "settings", {
    page: "wifi",
    replies: { ...BASE, net_wifi_list: WIFI, net_wifi_forget: { err: "That network isn't in the list any more. Look again." } },
  });
  await savedList(page).getByRole("button", { name: "Forget Office" }).click();
  await expect(page.getByRole("alert").first()).toHaveText("That network isn't in the list any more. Look again.");
});

const MODE = { id: "1920x1080@60000", width: 1920, height: 1080, refresh_mhz: 60000, current: true, preferred: true };

function head(name: string, over: Partial<DisplayHeadView> = {}): DisplayHeadView {
  return {
    name,
    label: name === "eDP-1" ? "Built-in display" : "Dell U2720Q",
    internal: name === "eDP-1",
    enabled: true,
    main: false,
    mirroring: false,
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
    scale_milli: 1000,
    suggested_scale_milli: 1000,
    mode_id: MODE.id,
    modes: [MODE],
    ...over,
  };
}

const TWO: DisplaysReply = {
  heads: [head("eDP-1", { main: true }), head("HDMI-A-1", { x: 1920 })],
  main: "eDP-1",
  arrangeable: true,
};

const useAs = (page: Page, label: string) => page.getByRole("region", { name: label }).getByLabel("Use as");

test("each screen can be set to extend, mirror or be the only one", async ({ page }) => {
  await mountApp(page, "settings", { page: "displays", replies: { ...BASE, displays_list: TWO, displays_set_use: TWO } });
  await expect(useAs(page, "Dell U2720Q")).toHaveValue("extend");
  await useAs(page, "Dell U2720Q").selectOption("mirror");
  await expect
    .poll(() => calls(page, "displays_set_use"))
    .toEqual([{ call: "displays_set_use", args: { head: "HDMI-A-1", choice: "mirror" } }]);
  await useAs(page, "Built-in display").selectOption("only_monitor");
  await expect
    .poll(async () => (await calls(page, "displays_set_use")).at(-1))
    .toEqual({ call: "displays_set_use", args: { head: "eDP-1", choice: "only_monitor" } });
});

test("the main display can't mirror itself", async ({ page }) => {
  await mountApp(page, "settings", { page: "displays", replies: { ...BASE, displays_list: TWO } });
  const mirror = useAs(page, "Built-in display").locator('option[value="mirror"]');
  await expect(mirror).toBeDisabled();
  await expect(mirror).toHaveText("Mirror (choose this on the other screen)");
  await expect(useAs(page, "Dell U2720Q").locator('option[value="mirror"]')).toBeEnabled();
});

test("a mirroring screen says so and shows Mirror as its use", async ({ page }) => {
  const mirrored: DisplaysReply = {
    ...TWO,
    heads: [TWO.heads[0]!, head("HDMI-A-1", { mirroring: true })],
  };
  await mountApp(page, "settings", { page: "displays", replies: { ...BASE, displays_list: mirrored } });
  const ext = page.getByRole("region", { name: "Dell U2720Q" });
  await expect(ext.getByText("This screen shows a copy of the main display.")).toBeVisible();
  await expect(useAs(page, "Dell U2720Q")).toHaveValue("mirror");
});

test("one screen alone has no Use as choice", async ({ page }) => {
  await mountApp(page, "settings", {
    page: "displays",
    replies: { ...BASE, displays_list: { heads: [head("eDP-1", { main: true })], main: "eDP-1", arrangeable: false } },
  });
  await expect(page.getByRole("region", { name: "Built-in display" })).toBeVisible();
  await expect(page.getByLabel("Use as")).toHaveCount(0);
});

// ---------------------------------------------------------------- the frame:
// a grouped sidebar, one page at a time (src/apps/settings/index.tsx).

const GROUPS: [string, string[]][] = [
  ["Assistant", ["AI & privacy", "Connectors", "Accounts & family"]],
  ["Connections", ["Wi-Fi & network", "Bluetooth", "Printers & scanners"]],
  ["This computer", ["Displays", "Sound", "Power & battery", "Keyboard, mouse & touchpad", "Storage & Bin"]],
  ["You", ["Appearance", "Notifications & Focus", "Accessibility", "Language & region", "Date & time"]],
  ["System", ["Apps", "Updates & recovery", "Security", "For developers", "About"]],
];
const ROWS = GROUPS.flatMap(([, rows]) => rows);

const sidebar = (page: Page) => page.getByRole("listbox", { name: "Settings pages" });
const row = (page: Page, name: string) => sidebar(page).getByRole("option", { name, exact: true });
const search = (page: Page) => page.getByRole("searchbox", { name: "Search settings" });
const title = (page: Page) => page.getByRole("heading", { level: 1 });
const hash = (page: Page) => page.evaluate(() => location.hash);
const BARE = { ...BASE, net_wifi_list: WIFI };

test("the sidebar has five named groups with their rows, in order", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  const groups = sidebar(page).getByRole("group");
  await expect(groups).toHaveCount(5);
  for (const [i, [name, rows]] of GROUPS.entries()) {
    const g = groups.nth(i);
    await expect(g).toHaveAccessibleName(name);
    await expect(g.getByRole("option")).toHaveText(rows);
  }
  expect(ROWS).toHaveLength(21);
  // The sidebar is about 260 px wide.
  const box = (await page.getByRole("navigation", { name: "Settings" }).boundingBox())!;
  expect(box.width).toBeGreaterThan(250);
  expect(box.width).toBeLessThan(270);
});

test("the first page shows by default, one at a time, with its heading inside the content", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await expect(title(page)).toHaveText("AI & privacy");
  await expect(row(page, "AI & privacy")).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("main")).toHaveCount(1);
  await expect(page.getByRole("list", { name: "Wi-Fi networks" })).toHaveCount(0);
  // Not flush against the edge: the heading is indented from the sidebar and
  // the content column stops at about 720 px.
  const h = (await title(page).boundingBox())!;
  const side = (await page.getByRole("navigation", { name: "Settings" }).boundingBox())!;
  expect(h.x - (side.x + side.width)).toBeGreaterThanOrEqual(24);
  const col = (await page.locator(".settings-column").boundingBox())!;
  expect(col.width).toBeLessThanOrEqual(721);
});

test("clicking a row opens its page, highlights it and makes a history entry", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await row(page, "Wi-Fi & network").click();
  await expect(title(page)).toHaveText("Wi-Fi & network");
  await expect(row(page, "Wi-Fi & network")).toHaveAttribute("aria-selected", "true");
  await expect(row(page, "AI & privacy")).toHaveAttribute("aria-selected", "false");
  await expect(page.getByRole("list", { name: "Wi-Fi networks" })).toBeVisible();
  expect(await hash(page)).toBe("#wifi");
  await row(page, "About").click();
  await expect(title(page)).toHaveText("About");
  // Back and Forward walk the pages.
  await page.goBack();
  await expect(title(page)).toHaveText("Wi-Fi & network");
  await page.goBack();
  await expect(title(page)).toHaveText("AI & privacy");
  await page.goForward();
  await expect(title(page)).toHaveText("Wi-Fi & network");
  await expect(row(page, "Wi-Fi & network")).toHaveAttribute("aria-selected", "true");
});

test("every row opens a page of its own", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  for (const name of ROWS) {
    await row(page, name).click();
    await expect(title(page)).toHaveText(name);
    await expect(page.getByRole("main")).toHaveCount(1);
  }
});

test("Up and Down move through the rows across groups, and the page follows", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await row(page, "AI & privacy").focus();
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "Connectors")).toBeFocused();
  await expect(title(page)).toHaveText("Connectors");
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "Accounts & family")).toBeFocused();
  await expect(title(page)).toHaveText("Accounts & family");
  await page.keyboard.press("ArrowDown");
  // Across the group boundary, to the first row of Connections.
  await expect(row(page, "Wi-Fi & network")).toBeFocused();
  await expect(title(page)).toHaveText("Wi-Fi & network");
  await page.keyboard.press("ArrowUp");
  await expect(row(page, "Accounts & family")).toBeFocused();
  await page.keyboard.press("End");
  await expect(row(page, "About")).toBeFocused();
  await expect(title(page)).toHaveText("About");
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "About")).toBeFocused();
  await page.keyboard.press("Home");
  await expect(title(page)).toHaveText("AI & privacy");
  // Only the row in use is a tab stop.
  await expect(sidebar(page).locator('[role="option"][tabindex="0"]')).toHaveCount(1);
  // Arrow keys replace the history entry rather than fill it: one Back leaves Settings' pages.
  expect(await page.evaluate(() => history.length)).toBeLessThanOrEqual(3);
});

test("Enter on a row opens it; Down from the search field reaches the rows", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await search(page).focus();
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "AI & privacy")).toBeFocused();
  await row(page, "Sound").focus();
  await page.keyboard.press("Enter");
  await expect(title(page)).toHaveText("Sound");
  expect(await hash(page)).toBe("#sound");
});

test("Ctrl+F focuses the search field", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await row(page, "Sound").click();
  await page.keyboard.press("Control+f");
  await expect(search(page)).toBeFocused();
});

test("the page the host launches Settings on opens straight away", async ({ page }) => {
  await mountApp(page, "settings", { page: "bluetooth", replies: { ...BARE, bt_list: { adapter: false, powered: false, devices: [] } } });
  await expect(title(page)).toHaveText("Bluetooth");
  await expect(row(page, "Bluetooth")).toHaveAttribute("aria-selected", "true");
  await expect.poll(() => hash(page)).toBe("#bluetooth");
});

test("a page in the address opens, and an unknown one falls back to the first", async ({ page }) => {
  await mountApp(page, "settings", { hash: "sound", replies: BARE });
  await expect(title(page)).toHaveText("Sound");
  await page.evaluate(() => (location.hash = "nonsense"));
  await expect(title(page)).toHaveText("AI & privacy");
});

test("the host can ask for another page while Settings is open", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await emitApp(page, { event: "open_page", data: { page: "storage" } });
  await expect(title(page)).toHaveText("Storage & Bin");
  await emitApp(page, { event: "open_page", data: { page: "not-a-page" } });
  await expect(title(page)).toHaveText("Storage & Bin");
});

test("search filters rows by label and by keyword, and drops empty groups", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await search(page).fill("internet");
  await expect(sidebar(page).getByRole("option")).toHaveText(["Wi-Fi & network"]);
  await expect(sidebar(page).getByRole("group")).toHaveCount(1);
  await expect(sidebar(page).getByRole("group")).toHaveAccessibleName("Connections");
  await search(page).fill("hotspot");
  await expect(sidebar(page).getByRole("option")).toHaveText(["Wi-Fi & network"]);
  await search(page).fill("BLUE");
  await expect(sidebar(page).getByRole("option")).toHaveText(["Bluetooth"]);
  await search(page).fill("sound");
  await expect(sidebar(page).getByRole("option")).toHaveText(["Sound"]);
  // Every word must match.
  await search(page).fill("dark mode wallpaper");
  await expect(sidebar(page).getByRole("option")).toHaveText(["Appearance"]);
  await search(page).fill("");
  await expect(sidebar(page).getByRole("option")).toHaveCount(21);
  // Enter opens the first match; Esc clears.
  await search(page).fill("battery");
  await page.keyboard.press("Enter");
  await expect(title(page)).toHaveText("Power & battery");
  await search(page).focus();
  await page.keyboard.press("Escape");
  await expect(search(page)).toHaveValue("");
});

test("a search with no match says so plainly", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await search(page).fill("zzzz");
  await expect(page.getByRole("status").filter({ hasText: "No settings match “zzzz”." })).toBeVisible();
  await expect(sidebar(page)).toHaveCount(0);
  // The page being read stays where it was.
  await expect(title(page)).toHaveText("AI & privacy");
});

const NARROW = { width: 600, height: 800 };

test("a narrow window shows the list first, then the page with a way back", async ({ page }) => {
  await mountApp(page, "settings", { size: NARROW, replies: BARE });
  await expect(sidebar(page)).toBeVisible();
  await expect(title(page)).toHaveCount(0);
  const side = (await page.getByRole("navigation", { name: "Settings" }).boundingBox())!;
  expect(side.width).toBeGreaterThan(560);
  await row(page, "Bluetooth").click();
  await expect(title(page)).toHaveText("Bluetooth");
  await expect(sidebar(page)).toBeHidden();
  await expect(title(page)).toBeFocused();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(sidebar(page)).toBeVisible();
  await expect(title(page)).toHaveCount(0);
  await expect(row(page, "Bluetooth")).toBeFocused();
  // The browser's Back does the same as the arrow.
  await row(page, "Sound").click();
  await expect(title(page)).toHaveText("Sound");
  await page.goBack();
  await expect(sidebar(page)).toBeVisible();
});

test("in a narrow window the arrows only move focus, and Enter opens", async ({ page }) => {
  await mountApp(page, "settings", { size: NARROW, replies: BARE });
  await row(page, "AI & privacy").focus();
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "Connectors")).toBeFocused();
  await expect(sidebar(page)).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(title(page)).toHaveText("Connectors");
});

test("a narrow window launched on a page opens it, and Ctrl+F brings the list back", async ({ page }) => {
  await mountApp(page, "settings", { size: NARROW, page: "sound", replies: BARE });
  await expect(title(page)).toHaveText("Sound");
  await page.keyboard.press("Control+f");
  await expect(search(page)).toBeFocused();
  await expect(sidebar(page)).toBeVisible();
});

test("the window growing wide again shows both", async ({ page }) => {
  await mountApp(page, "settings", { size: NARROW, page: "sound", replies: BARE });
  await expect(sidebar(page)).toBeHidden();
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(sidebar(page)).toBeVisible();
  await expect(title(page)).toHaveText("Sound");
});

test("right-to-left: the sidebar sits at the right and the page reads from it", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await page.evaluate(() => (document.documentElement.dir = "rtl"));
  const side = (await page.getByRole("navigation", { name: "Settings" }).boundingBox())!;
  const main = (await page.locator(".settings-content").boundingBox())!;
  expect(side.x).toBeGreaterThan(main.x);
  expect(side.x + side.width).toBeCloseTo(900, 0);
  // The heading starts at the content's right edge, with room to spare.
  const h = (await title(page).boundingBox())!;
  expect(main.x + main.width - (h.x + h.width)).toBeGreaterThanOrEqual(24);
  // The border is on the sidebar's inner edge.
  const edge = await page.getByRole("navigation", { name: "Settings" }).evaluate((el) => {
    const cs = getComputedStyle(el);
    return [cs.borderLeftWidth, cs.borderRightWidth];
  });
  expect(edge).toEqual(["1px", "0px"]);
  // Narrow: the back arrow mirrors.
  await page.setViewportSize({ width: 600, height: 800 });
  await row(page, "Sound").click();
  const flip = await page.locator(".settings-back svg").evaluate((el) => getComputedStyle(el).transform);
  expect(flip).toBe("matrix(-1, 0, 0, 1, 0, 0)");
});

test("high contrast: the chosen row keeps an edge", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  await page.evaluate(() => document.documentElement.setAttribute("data-hc", ""));
  const on = await row(page, "AI & privacy").evaluate((el) => getComputedStyle(el).outlineStyle);
  expect(on).toBe("solid");
});

test("the sidebar is words alone, with no pictures", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  const list = page.getByRole("listbox", { name: "Settings pages" });
  await expect(list.getByRole("option", { name: "AI & privacy", exact: true })).toBeVisible();
  await expect(list.locator("svg, img")).toHaveCount(0);
});

test("text scale: the sidebar and column grow with the text", async ({ page }) => {
  await mountApp(page, "settings", { replies: BARE });
  const w = async () => (await page.getByRole("navigation", { name: "Settings" }).boundingBox())!.width;
  const before = await w();
  await page.evaluate(() => document.documentElement.style.setProperty("--text-scale", "1.25"));
  expect(await w()).toBeCloseTo(before * 1.25, 0);
});

test("golden settings-sidebar", async ({ page }) => {
  await mountApp(page, "settings", { page: "wifi", replies: BARE });
  await expect(page.getByRole("list", { name: "Wi-Fi networks" })).toBeVisible();
  await expect(page).toHaveScreenshot("settings-sidebar.png");
});

test("golden settings-search-none", async ({ page }) => {
  await mountApp(page, "settings", { page: "wifi", replies: BARE });
  await search(page).fill("zzzz");
  await expect(page.getByRole("status").filter({ hasText: "No settings match" })).toBeVisible();
  await expect(page).toHaveScreenshot("settings-search-none.png");
});

test("golden settings-narrow-list", async ({ page }) => {
  await mountApp(page, "settings", { size: NARROW, replies: BARE });
  await expect(sidebar(page)).toBeVisible();
  await expect(page).toHaveScreenshot("settings-narrow-list.png");
});

test("golden settings-narrow-page", async ({ page }) => {
  await mountApp(page, "settings", { size: NARROW, page: "wifi", replies: BARE });
  await expect(page.getByRole("list", { name: "Wi-Fi networks" })).toBeVisible();
  await expect(page).toHaveScreenshot("settings-narrow-page.png");
});

test("golden settings-rtl", async ({ page }) => {
  await mountApp(page, "settings", { page: "wifi", replies: BARE });
  await page.evaluate(() => (document.documentElement.dir = "rtl"));
  await expect(page.getByRole("list", { name: "Wi-Fi networks" })).toBeVisible();
  await expect(page).toHaveScreenshot("settings-rtl.png");
});

test("Appearance has the switch for the dock hiding itself, and writes only that setting", async ({ page }) => {
  // The mock answers every prefs_get alike: the dock hides itself (the default).
  await mountApp(page, "settings", { page: "appearance", replies: { ...BASE, prefs_get: { bool: true }, prefs_set: null } });
  const sw = page.getByRole("switch", { name: "Automatically hide and show the dock" });
  await expect(sw).toBeChecked();
  // Appearance can sit below the test viewport.
  await sw.dispatchEvent("click");
  await expect(sw).not.toBeChecked();
  await expect.poll(() => calls(page, "prefs_set")).toContainEqual({
    call: "prefs_set",
    args: { pref: "dock_autohide", value: { bool: false } },
  });
  const sets = await calls(page, "prefs_set");
  expect(sets.filter((c) => c.call === "prefs_set" && c.args.pref === "dock_autohide")).toHaveLength(1);
});

// ---------------------------------------------------------------- Updates &
// recovery: the channel (Stable or Test builds) and "Update now". The host
// (pikko-settings' update_channel module) runs `pikko updates ...` through
// polkit; the page only shows what it answers.

const NO_UPDATER: UpdatesReply = {
  available: false,
  words: "Plutos's updater arrives with Plutos OS 1.0. Until then Ubuntu updates this computer.",
  mode: "manual",
  window_from_hour: 1,
  window_to_hour: 5,
  safety_kind: "",
  safety_words: "",
  pending: [],
  history: [],
  safe_steps: [],
  major: null,
};

const STABLE: UpdateChannelReply = { available: true, channel: "stable", version: "0.4.0", words: "" };
const TESTING: UpdateChannelReply = {
  available: true,
  channel: "testing",
  version: "0.4.0~test202612131200",
  words: "This computer now gets test builds. Choose Update now to get the first one.",
};
const channelBox = (page: Page) => page.getByRole("region", { name: "Which updates this computer gets" });

async function openUpdates(page: Page, over: Record<string, unknown> = {}) {
  await mountApp(page, "settings", {
    page: "updates",
    replies: { ...BASE, updates_info: NO_UPDATER, updates_channel_info: STABLE, ...over },
  });
}

test("Updates shows the channel this computer is on and the version", async ({ page }) => {
  await openUpdates(page);
  await expect(channelBox(page).getByRole("radio", { name: /Stable/ })).toBeChecked();
  await expect(channelBox(page).getByRole("radio", { name: /Test builds/ })).not.toBeChecked();
  await expect(channelBox(page)).toContainText("Plutos version 0.4.0");
  // The sentence about the updater is still there beside it.
  await expect(page.getByText("Ubuntu updates this computer.")).toBeVisible();
});

test("a computer on test builds shows Test builds chosen", async ({ page }) => {
  await openUpdates(page, { updates_channel_info: { ...TESTING, words: "" } });
  await expect(channelBox(page).getByRole("radio", { name: /Test builds/ })).toBeChecked();
  await expect(channelBox(page)).toContainText("0.4.0~test202612131200");
});

test("choosing Test builds is one call, and the page says what it did", async ({ page }) => {
  await openUpdates(page, { updates_set_channel: TESTING });
  await channelBox(page).getByRole("radio", { name: /Test builds/ }).check();
  await expect(channelBox(page).getByRole("status")).toHaveText(TESTING.words);
  await expect(channelBox(page).getByRole("radio", { name: /Test builds/ })).toBeChecked();
  expect(await calls(page, "updates_set_channel")).toEqual([
    { call: "updates_set_channel", args: { channel: "testing" } },
  ]);
});

test("a dismissed password prompt leaves the channel as it was", async ({ page }) => {
  await openUpdates(page, { updates_set_channel: { err: "That was cancelled, so nothing was changed." } });
  await channelBox(page).getByRole("radio", { name: /Test builds/ }).click({ force: true });
  await expect(page.getByRole("alert")).toHaveText("That was cancelled, so nothing was changed.");
  await expect(channelBox(page).getByRole("radio", { name: /Stable/ })).toBeChecked();
});

test("Update now is one call and shows the result", async ({ page }) => {
  await openUpdates(page, {
    updates_now: { ...STABLE, words: "Plutos updated from 0.3.0 to 0.4.0." , version: "0.4.0" },
  });
  await channelBox(page).getByRole("button", { name: "Update now" }).click();
  await expect(channelBox(page).getByRole("status")).toHaveText("Plutos updated from 0.3.0 to 0.4.0.");
  expect(await calls(page, "updates_now")).toEqual([{ call: "updates_now" }]);
  await expect(channelBox(page).getByRole("button", { name: "Update now" })).toBeEnabled();
});

test("a failed update is shown in the host's words", async ({ page }) => {
  await openUpdates(page, {
    updates_now: { err: "The update didn't finish. Nothing was lost. Try again in a little while." },
  });
  await channelBox(page).getByRole("button", { name: "Update now" }).click();
  await expect(page.getByRole("alert")).toHaveText(
    "The update didn't finish. Nothing was lost. Try again in a little while.",
  );
  await expect(channelBox(page).getByRole("status")).toHaveText("");
});

test("no channel choice on a computer that doesn't get Plutos updates", async ({ page }) => {
  await openUpdates(page, { updates_channel_info: { ...STABLE, available: false, version: "" } });
  await expect(page.getByText("Ubuntu updates this computer.")).toBeVisible();
  await expect(page.getByRole("region", { name: "Which updates this computer gets" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Update now" })).toHaveCount(0);
});

test("golden settings-updates-channel", async ({ page }) => {
  await openUpdates(page, { updates_channel_info: { ...TESTING, words: "" } });
  await expect(channelBox(page)).toContainText("0.4.0~test202612131200");
  await expect(page).toHaveScreenshot("settings-updates-channel.png");
});

// ------------------------------------------------------------ connectors

const CONNECTORS: AiConnectorsReply = {
  connectors: [
    {
      id: "local",
      name: "Practice calendar",
      address: "http://127.0.0.1:9/mcp",
      has_token: false,
      changes_allowed: false,
      changed: false,
      tools: [
        { name: "list_events", title: "List events", kind: "read", usable: true, note: null },
        { name: "add_event", title: null, kind: "change", usable: false, note: "Allow changes to use it." },
      ],
    },
  ],
  device_only: false,
  message: null,
};

test("Connectors lists each service with what it may do and its tools", async ({ page }) => {
  await mountApp(page, "settings", { page: "connectors", replies: { ...BASE, ai_connector_list: CONNECTORS } });
  await expect(page.getByRole("heading", { name: "Practice calendar" })).toBeVisible();
  const tools = page.getByRole("list", { name: "Tools of Practice calendar" });
  await expect(tools.getByRole("listitem")).toHaveText([/List events\s*Reads/, /add_event\s*Changes things · Allow changes to use it\./]);
  await expect(page.getByRole("switch", { name: /Let it change things/ })).not.toBeChecked();
});

test("allowing changes is one call with the connector's id", async ({ page }) => {
  const after = { ...CONNECTORS, connectors: [{ ...CONNECTORS.connectors[0], changes_allowed: true }], message: "Practice calendar may now change things. Each change asks you first." };
  await mountApp(page, "settings", {
    page: "connectors",
    replies: { ...BASE, ai_connector_list: CONNECTORS, ai_connector_allow_changes: after },
  });
  await page.getByRole("switch", { name: /Let it change things/ }).check();
  await expect(page.getByRole("status")).toHaveText(after.message);
  expect(await calls(page, "ai_connector_allow_changes")).toEqual([
    { call: "ai_connector_allow_changes", args: { id: "local", on: true } },
  ]);
});

test("Remove asks first, and Cancel sends nothing", async ({ page }) => {
  const none = { connectors: [], device_only: false, message: "Removed Practice calendar." };
  await mountApp(page, "settings", {
    page: "connectors",
    replies: { ...BASE, ai_connector_list: CONNECTORS, ai_connector_remove: none },
  });
  await page.getByRole("button", { name: "Remove" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  expect(await calls(page, "ai_connector_remove")).toEqual([]);
  await page.getByRole("button", { name: "Remove" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  await expect(page.getByText("No connectors yet.", { exact: false })).toBeVisible();
  expect(await calls(page, "ai_connector_remove")).toEqual([{ call: "ai_connector_remove", args: { id: "local" } }]);
});

test("a changed connector is held until the person accepts it", async ({ page }) => {
  const changed = { ...CONNECTORS, connectors: [{ ...CONNECTORS.connectors[0], changed: true }] };
  await mountApp(page, "settings", {
    page: "connectors",
    replies: { ...BASE, ai_connector_list: changed, ai_connector_refresh: CONNECTORS },
  });
  await page.getByRole("button", { name: "Accept the change" }).click();
  await expect(page.getByRole("button", { name: "Accept the change" })).toHaveCount(0);
  expect(await calls(page, "ai_connector_refresh")).toEqual([{ call: "ai_connector_refresh", args: { id: "local" } }]);
});

test("For developers adds a server through the host's own window: the call carries nothing", async ({ page }) => {
  const added = { ...CONNECTORS, message: "Added Practice calendar with 2 tools. It may only read, and each use asks you first." };
  await mountApp(page, "settings", {
    page: "developers",
    replies: { ...BASE, dev_info: { show_me_how: false, ssh: null }, ai_connector_add: added },
  });
  await page.getByRole("button", { name: "Add a server by address" }).click();
  await expect(page.getByRole("status")).toContainText(added.message);
  expect(await calls(page, "ai_connector_add")).toEqual([{ call: "ai_connector_add" }]);
  await page.getByRole("link", { name: "See it in Connectors" }).click();
  await expect(title(page)).toHaveText("Connectors");
});

test("a cancelled add window says nothing", async ({ page }) => {
  await mountApp(page, "settings", {
    page: "developers",
    replies: { ...BASE, dev_info: { show_me_how: false, ssh: null }, ai_connector_add: null },
  });
  await page.getByRole("button", { name: "Add a server by address" }).click();
  await expect.poll(async () => (await calls(page, "ai_connector_add")).length).toBe(1);
  await expect(page.getByRole("status")).toHaveCount(0);
});
