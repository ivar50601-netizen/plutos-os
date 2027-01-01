// The launchpad (boards LaunchAll "Every app, over your wallpaper" and
// LaunchFind "Type to find one"): every app over the wallpaper under a navy
// tint, in sections; typing in the pill finds apps by name, says how many
// and what Return opens, and Return opens the first. What it did before
// stays: the arrow keys, Esc, Open, the pin switch and Remove with its
// question.
import { expect, test, type Page } from "@playwright/test";
import type { AppGridItem } from "../src/gen/AppGridItem";
import type { Event } from "../src/gen/Event";
import { calls, clearCalls, emit, mount, tokenRgb } from "./harness";

// The board's order: Files, Office, Notes, Viewer, Photos, Camera, Music,
// then Calculator, Terminal, App store, Settings (Browser and News are not
// built in here; Clock is).
const BUILTIN = ["Files", "Office", "Notes", "Viewer", "Photos", "Camera", "Music", "Clock", "Calculator", "Terminal", "AppStore", "Settings"];
const item = (desktop_id: string, name: string, kind: AppGridItem["kind"], pinned = false): AppGridItem => ({ desktop_id, name, pinned, kind });

const builtin = BUILTIN.map((n) => item(`org.pikkoos.${n}.desktop`, n === "AppStore" ? "App store" : n, "builtin", n === "Files" || n === "Music"));
const made = [item("made-order-counter", "Order counter", "made"), item("made-bread-timer", "Bread timer", "made")];
const web = [item("web-bakery-mail", "Bakery mail", "web"), item("web-maps", "Maps", "web")];

const grid = (over: Partial<Extract<Event, { event: "apps_grid" }>["data"]> = {}): Event => ({
  event: "apps_grid",
  data: { builtin, made, web, can_make: false, store: true, ...over },
});

/** A dock shows (the host says so): the pin switches are offered (#425). */
const DOCK: Event = { event: "dock_shown", data: { on: true } };

const find = (page: Page) => page.getByRole("searchbox", { name: "Find an app" });
const tiles = (page: Page) => page.locator(".open");
/** A tile's card (the pin switch and Remove). */
const card = (page: Page, name: string) => page.locator(".cell", { has: page.locator(".open", { hasText: name }) }).locator(".cell-actions");
const names = (page: Page) => page.locator(".open .name").allTextContents();

async function lastCall(page: Page, name: string) {
  return (await calls(page)).filter((c) => c.call === name).at(-1);
}

// ------------------------------------------------------------ every app

test("every app over the wallpaper: the tint, the heading, the pill and the sections", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await expect(page.getByRole("heading", { name: "Apps", level: 1 })).toBeVisible();
  await expect(find(page)).toHaveAttribute("placeholder", "Find an app");
  await expect(page.getByRole("button", { name: "Get more apps" })).toBeVisible();
  for (const h of ["Built in", "Made by you", "From the web"]) await expect(page.getByRole("heading", { name: h, level: 2 })).toBeVisible();
  expect(await names(page)).toEqual([...builtin, ...made, ...web].map((a) => a.name));

  // The wallpaper shows through a navy tint; the words on it are white.
  const look = await page.evaluate(() => {
    const cs = (s: string) => getComputedStyle(document.querySelector(s)!);
    return {
      tint: cs(".apps").backgroundColor,
      h1: { color: cs("h1").color, size: cs("h1").fontSize, weight: cs("h1").fontWeight },
      name: { color: cs(".open .name").color, weight: cs(".open").fontWeight },
      pill: { bg: cs(".find").backgroundColor, w: cs(".find").width, h: cs(".find").height, radius: cs(".find").borderTopLeftRadius },
      more: { color: cs(".more").color, weight: cs(".more").fontWeight },
      shadow: cs(".open .icon").filter,
      icon: cs(".open .icon").width,
    };
  });
  expect(look.tint).toBe("rgba(9, 20, 55, 0.6)");
  expect(look.h1).toEqual({ color: "rgb(255, 255, 255)", size: "34px", weight: "600" });
  expect(look.name).toEqual({ color: "rgb(255, 255, 255)", weight: "600" });
  expect(look.pill).toEqual({ bg: "rgb(255, 255, 255)", w: "420px", h: "48px", radius: "24px" });
  expect(look.more).toEqual({ color: "rgb(255, 255, 255)", weight: "600" });
  expect(look.shadow).toContain("drop-shadow");
  expect(look.icon).toBe("78px");

  // Built-in apps seven to a row.
  const tops = await page.locator(".builtin .open").evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top)));
  expect(tops.filter((t) => t === tops[0])).toHaveLength(7);

  // The pin switch and Remove wait out of sight until a tile is pointed at.
  await expect(card(page, "Files")).toHaveCSS("opacity", "0");
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("launchpad-all.png");
});

test("an empty section is not drawn, and Get more apps needs the App Store", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid({ made: [], store: false })]);
  await expect(page.getByRole("heading", { name: "Built in" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Made by you" })).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "From the web" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Get more apps" })).toHaveCount(0);
  await emit(page, grid({ builtin: [], made: [], web: [] }));
  await expect(page.getByText("No apps are installed yet.")).toBeVisible();
});

test("Get more apps opens the App Store", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await page.getByRole("button", { name: "Get more apps" }).click();
  expect(await lastCall(page, "apps_launch")).toEqual({ call: "apps_launch", args: { desktop_id: "org.pikkoos.AppStore.desktop" } });
});

// ------------------------------------------------------- type to find one

test("typing finds apps as you type, and says how many and what Return opens", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  // Camera comes before Calculator in the grid; found, they are in the order
  // of their names, as the board has them.
  // The pill has the focus as the grid opens: typing starts at once.
  await expect(find(page)).toBeFocused();
  await page.keyboard.type("ca");
  expect(await names(page)).toEqual(["Calculator", "Camera"]);
  const line = page.locator(".count");
  await expect(line).toHaveText("2 apps. Press Return to open Calculator.");
  await expect(line).toHaveAttribute("role", "status");
  // The sections, the heading's place and the link give way to what was found.
  await expect(page.getByRole("heading", { name: "Built in" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Get more apps" })).toHaveCount(0);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("launchpad-find.png");

  await page.keyboard.type("l");
  expect(await names(page)).toEqual(["Calculator"]);
  await expect(line).toHaveText("1 app. Press Return to open Calculator.");

  // Any word of a name, any case.
  await find(page).fill("STORE");
  expect(await names(page)).toEqual(["App store"]);
  // Names that start with it first, then names with a word that does.
  await find(page).fill("ma");
  expect(await names(page)).toEqual(["Maps", "Bakery mail"]);
  await expect(line).toHaveText("2 apps. Press Return to open Maps.");
  await find(page).fill("b");
  expect(await names(page)).toEqual(["Bakery mail", "Bread timer"]);
  await expect(line).toHaveText("2 apps. Press Return to open Bakery mail.");

  await find(page).fill("zq");
  await expect(tiles(page)).toHaveCount(0);
  await expect(line).toHaveText("No apps match “zq”.");

  // Emptied, every app is back and the line says nothing.
  await find(page).fill("");
  await expect(tiles(page)).toHaveCount(builtin.length + made.length + web.length);
  await expect(line).toHaveText("");
});

test("Return opens the first app found, and nothing when none is", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await find(page).fill("zq");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await lastCall(page, "apps_launch")).toBeUndefined();
  await find(page).fill("ca");
  await page.keyboard.press("Enter");
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.Calculator.desktop" } }]);
});

test("Down from the pill reaches what was found, Up comes back", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await find(page).fill("ca");
  await page.keyboard.press("ArrowDown");
  await expect(tiles(page).first()).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(tiles(page).nth(1)).toBeFocused();
  await page.keyboard.press("Enter");
  expect(await lastCall(page, "apps_launch")).toEqual({ call: "apps_launch", args: { desktop_id: "org.pikkoos.Camera.desktop" } });
  await page.keyboard.press("ArrowUp");
  await expect(find(page)).toBeFocused();
});

// ----------------------------------------------------- what stays the same

test("the arrow keys move between tiles, across rows and sections", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  const open = (name: string) => page.locator(".open", { hasText: name });
  await page.keyboard.press("ArrowDown");
  await expect(open("Files")).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(open("Office")).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(open("Calculator")).toBeFocused();
  // Down into "Made by you", in the same column.
  await page.keyboard.press("ArrowDown");
  await expect(open("Bread timer")).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(open("Bakery mail")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  await expect(open("Order counter")).toBeFocused();
  // Nothing further left: it stays.
  await page.keyboard.press("ArrowLeft");
  await expect(open("Order counter")).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(open("Clock")).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(open("Files")).toBeFocused();
  // Up from the top row: back to the pill.
  await page.keyboard.press("ArrowUp");
  await expect(find(page)).toBeFocused();
});

test("Open starts the app; Esc and a press on the tint close the grid", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await clearCalls(page);
  await page.locator(".open", { hasText: "Notes" }).click();
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.Notes.desktop" } }]);
  await clearCalls(page);
  await page.keyboard.press("Escape");
  expect(await calls(page)).toEqual([{ call: "surface_close" }]);
  await clearCalls(page);
  // Below every app: only the tint.
  await page.mouse.click(720, 860);
  expect(await calls(page)).toEqual([{ call: "surface_close" }]);
  // A press on an app's name or a heading does not close it.
  await clearCalls(page);
  await page.getByRole("heading", { name: "Built in" }).click();
  expect(await calls(page)).toEqual([]);
});

test("the pin switch shows on a pointed or focused tile, by its name, and writes the dock", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  const files = page.getByRole("switch", { name: "Pin Files to the dock" });
  const notes = page.getByRole("switch", { name: "Pin Notes to the dock" });
  await page.locator(".open", { hasText: "Notes" }).hover();
  await expect(card(page, "Notes")).toHaveCSS("opacity", "1");
  await expect(card(page, "Files")).toHaveCSS("opacity", "0");
  // By keyboard: Tab from Open reaches the tile's own switch.
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(".open", { hasText: "Files" })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(files).toBeFocused();
  await expect(card(page, "Files")).toHaveCSS("opacity", "1");
  await expect(files).toHaveAttribute("aria-checked", "true");
  await clearCalls(page);
  await page.keyboard.press("Space");
  await expect(files).toHaveAttribute("aria-checked", "false");
  expect(await calls(page)).toEqual([{ call: "apps_pin", args: { desktop_id: "org.pikkoos.Files.desktop", on: false } }]);
  // On, it is blue; the card it sits on is white.
  await page.keyboard.press("Space");
  await expect(files).toHaveAttribute("aria-checked", "true");
  expect(await files.locator(".pin-track").evaluate((e) => getComputedStyle(e).backgroundColor)).toBe(tokenRgb("brand"));
  expect(await card(page, "Files").evaluate((e) => getComputedStyle(e).backgroundColor)).toBe(tokenRgb("page"));
});

test("a pin the host refuses is put back, with its words", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], { replies: { apps_pin: { err: "The dock is full." } } });
  await page.locator(".open", { hasText: "Notes" }).hover();
  const notes = page.getByRole("switch", { name: "Pin Notes to the dock" });
  await notes.click();
  await expect(notes).toHaveAttribute("aria-checked", "false");
  await expect(page.locator(".notice")).toHaveText("The dock is full.");
});

test("only made and web apps can be removed, and the grid asks first", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await expect(page.getByRole("button", { name: /^Remove / })).toHaveCount(made.length + web.length);
  await expect(page.locator(".remove")).toHaveCount(made.length + web.length);
  await expect(page.locator(".builtin .remove")).toHaveCount(0);
  // By keyboard: Open, the switch, then Remove.
  await page.locator(".open", { hasText: "Bread timer" }).focus();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  const remove = page.getByRole("button", { name: "Remove Bread timer" });
  await expect(remove).toBeFocused();
  await expect(card(page, "Bread timer")).toHaveCSS("opacity", "1");
  await page.keyboard.press("Enter");
  const ask = page.getByRole("alertdialog");
  await expect(ask).toHaveText(/Remove Bread timer\? Your other apps stay as they are\./);
  await expect(ask.getByRole("button", { name: "Not now" })).toBeFocused();
  // Esc closes the question, not the grid, and the focus goes back.
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(ask).toHaveCount(0);
  await expect(remove).toBeFocused();
  expect(await calls(page)).toEqual([]);
  await page.keyboard.press("Enter");
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  expect(await lastCall(page, "apps_remove")).toEqual({ call: "apps_remove", args: { id: "made-bread-timer" } });
});

test("the question is a white card, its one action blue", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()]);
  await page.locator(".open", { hasText: "Maps" }).hover();
  await page.getByRole("button", { name: "Remove Maps" }).click();
  const card = page.locator(".ask");
  expect(await card.evaluate((e) => [getComputedStyle(e).backgroundColor, getComputedStyle(e).color])).toEqual([tokenRgb("page"), tokenRgb("ink")]);
  const go = card.getByRole("button", { name: "Remove" });
  expect(await go.evaluate((e) => [getComputedStyle(e).backgroundColor, getComputedStyle(e).color])).toEqual([tokenRgb("brand"), tokenRgb("page")]);
});

test("high contrast: a solid surface under the words, not the tint", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid(), { event: "a11y", data: { high_contrast: true, reduce_motion: false, text_scale: 1 } }]);
  await expect(page.locator("html")).toHaveAttribute("data-hc", "");
  expect(await page.locator(".apps").evaluate((e) => getComputedStyle(e).backgroundColor)).toBe(tokenRgb("ground"));
});
