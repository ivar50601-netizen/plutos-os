// The side panel (board LaunchSide "Or slide it in from the side, over your
// work") and its app card (the card under each "with a preview" board): the
// dock's All apps opens the Apps grid's page its other way (`?side=1`). A
// white panel at the left over the windows, with no tint over the rest of
// the screen: "Find an app" (focused, finding the grid's way), the apps in
// the board's groups (only those installed; the rest in "More apps"), a card
// beside the row pointed at or with the keyboard (name, what it does, "In the
// dock", Open), and "All apps" and "Get more" at its foot.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { AppGridItem } from "../src/gen/AppGridItem";
import type { Event } from "../src/gen/Event";
import { calls, clearCalls, emit, mount, tokenRgb } from "./harness";

const SIDE = { query: "?side=1" };
const item = (stem: string, name: string, kind: AppGridItem["kind"] = "builtin", pinned = false): AppGridItem => ({
  desktop_id: kind === "builtin" ? `org.pikkoos.${stem}.desktop` : stem,
  name,
  pinned,
  kind,
});

// As the host sends them: built-in apps by name.
const BOARD: AppGridItem[] = [
  item("AppStore", "App store"),
  item("Browser", "Browser"),
  item("Calculator", "Calculator"),
  item("Camera", "Camera"),
  item("Files", "Files", "builtin", true),
  item("Music", "Music", "builtin", true),
  item("News", "News"),
  item("Notes", "Notes"),
  item("Office", "Office"),
  item("Photos", "Photos"),
  item("Settings", "Settings"),
  item("Terminal", "Terminal"),
  item("Viewer", "Viewer"),
];

const grid = (over: Partial<Extract<Event, { event: "apps_grid" }>["data"]> = {}): Event => ({
  event: "apps_grid",
  data: { builtin: BOARD, made: [], web: [], can_make: false, store: true, ...over },
});

/** A dock shows (the host says so): the pin switches are offered (#425). */
const DOCK: Event = { event: "dock_shown", data: { on: true } };

const a11y = (high_contrast: boolean): Event => ({ event: "a11y", data: { high_contrast, reduce_motion: false, text_scale: 1 } });

const panel = (page: Page) => page.getByRole("dialog", { name: "App list" });
const find = (page: Page) => page.getByRole("searchbox", { name: "Find an app" });
const row = (page: Page, name: string) => page.locator(".side-row", { hasText: name });
const rowNames = (page: Page) => page.locator(".side-row .side-name").allTextContents();
const labels = (page: Page) => page.locator(".side-label").allTextContents();
const card = (page: Page) => page.locator(".side-card");

async function lastCall(page: Page, name: string) {
  return (await calls(page)).filter((c) => c.call === name).at(-1);
}

// ----------------------------------------------------------- how it opens

test("opens at the left over the windows, white, with no tint, and the pill has the focus", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await expect(panel(page)).toBeVisible();
  await expect(find(page)).toBeFocused();
  await expect(find(page)).toHaveAttribute("placeholder", "Find an app");
  // Not the whole grid.
  await expect(page.getByRole("heading", { name: "Apps", level: 1 })).toHaveCount(0);
  await expect(page.locator(".apps")).toHaveCount(0);

  const look = await page.evaluate(() => {
    const cs = (s: string) => getComputedStyle(document.querySelector(s)!);
    const box = document.querySelector(".side")!.getBoundingClientRect();
    return {
      page: cs(".side-page").backgroundColor,
      catcher: cs(".side-catcher").backgroundColor,
      bg: cs(".side").backgroundColor,
      ink: cs(".side").color,
      border: cs(".side").borderTopColor,
      borderWidth: cs(".side").borderTopWidth,
      radius: cs(".side").borderTopLeftRadius,
      shadow: cs(".side").boxShadow,
      padding: cs(".side").padding,
      box: { left: box.left, top: box.top, width: box.width },
      pill: { bg: cs(".side-find").backgroundColor, h: cs(".side-find").height, radius: cs(".side-find").borderTopLeftRadius, color: cs(".side-find").color },
      label: { color: cs(".side-label").color, size: cs(".side-label").fontSize },
      row: { h: cs(".side-row").height, radius: cs(".side-row").borderTopLeftRadius, color: cs(".side-row").color },
      icon: cs(".side-row .side-icon").width,
      all: { color: cs(".side-all").color, weight: cs(".side-all").fontWeight },
      more: { color: cs(".side-more").color, weight: cs(".side-more").fontWeight },
      foot: cs(".side-foot").borderTopColor,
    };
  });
  // Nothing is laid over the rest of the screen.
  expect(look.page).toBe("rgba(0, 0, 0, 0)");
  expect(look.catcher).toBe("rgba(0, 0, 0, 0)");
  expect(look.bg).toBe(tokenRgb("page"));
  expect(look.ink).toBe(tokenRgb("ink"));
  expect(look.border).toBe("rgb(217, 222, 232)");
  expect(look.borderWidth).toBe("1px");
  expect(look.radius).toBe("18px");
  expect(look.shadow).toBe("rgba(9, 20, 55, 0.32) 0px 24px 60px 0px");
  expect(look.padding).toBe("16px 12px");
  // 16 px in from the left, 16 px under the top of the free area (the menu
  // bar's edge), 246 px wide.
  expect(look.box).toEqual({ left: 16, top: 16, width: 246 });
  expect(look.pill).toEqual({ bg: tokenRgb("soft-fill"), h: "40px", radius: "20px", color: tokenRgb("quiet") });
  expect(look.label).toEqual({ color: tokenRgb("quiet"), size: "13px" });
  expect(look.row).toEqual({ h: "42px", radius: "10px", color: tokenRgb("ink") });
  expect(look.icon).toBe("28px");
  expect(look.all).toEqual({ color: tokenRgb("brand"), weight: "600" });
  expect(look.more).toEqual({ color: tokenRgb("quiet"), weight: "600" });
  expect(look.foot).toBe(tokenRgb("hairline"));

  await page.mouse.move(1200, 600);
  await expect(card(page)).toHaveCount(0);
  await expect(page).toHaveScreenshot("launch-side.png");
});

test("the apps in the board's groups, in its order", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await expect(page.locator(".side-row")).toHaveCount(13);
  expect(await labels(page)).toEqual(["Work", "Pictures and music", "Internet", "Tools"]);
  for (const [group, apps] of [
    ["Work", ["Files", "Office", "Notes", "Viewer"]],
    ["Pictures and music", ["Photos", "Camera", "Music"]],
    ["Internet", ["Browser", "News"]],
    ["Tools", ["Calculator", "Terminal", "App store", "Settings"]],
  ] as const) {
    const g = page.getByRole("group", { name: group });
    await expect(g.locator(".side-name")).toHaveText([...apps]);
  }
});

test("only installed apps: no row for one that isn't there, no label for an empty group, the rest in More apps", async ({ page }) => {
  const without = (...gone: string[]) => BOARD.filter((a) => !gone.includes(a.name));
  // No Browser and no News: no Internet.
  await mount(page, "appsgrid", [DOCK, grid({ builtin: without("Browser", "News"), store: true })], SIDE);
  await expect(page.locator(".side-row")).toHaveCount(11);
  expect(await labels(page)).toEqual(["Work", "Pictures and music", "Tools"]);
  // News alone is not there: Internet shows Browser.
  await emit(page, grid({ builtin: without("News") }));
  await expect(page.getByRole("group", { name: "Internet" }).locator(".side-name")).toHaveText(["Browser"]);
  await expect(row(page, "News")).toHaveCount(0);

  // Any other app, built in or not: "More apps", last, in the host's order.
  await emit(
    page,
    grid({
      builtin: [...BOARD, item("Clock", "Clock")],
      made: [item("made-bread-timer", "Bread timer", "made")],
      web: [item("web-maps", "Maps", "web")],
    }),
  );
  expect(await labels(page)).toEqual(["Work", "Pictures and music", "Internet", "Tools", "More apps"]);
  await expect(page.getByRole("group", { name: "More apps" }).locator(".side-name")).toHaveText(["Clock", "Bread timer", "Maps"]);

  // Nothing installed but a made app: only More apps.
  await emit(page, grid({ builtin: [], made: [item("made-bread-timer", "Bread timer", "made")], store: false }));
  expect(await labels(page)).toEqual(["More apps"]);
  // No App store: no "Get more".
  await expect(page.getByRole("button", { name: "Get more" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "All apps" })).toBeVisible();
});

test("the ready-made web apps are in Internet, and the card says whose website it is", async ({ page }) => {
  const web = [
    item("org.pikkoos.WebApp.GitHub.desktop", "GitHub", "web"),
    item("org.pikkoos.WebApp.Gmail.desktop", "Gmail", "web"),
    item("pikko-web-maps.desktop", "Maps", "web"),
  ];
  await mount(page, "appsgrid", [DOCK, grid({ web })], SIDE);
  await expect(page.getByRole("group", { name: "Internet" }).locator(".side-name")).toHaveText(["Browser", "News", "GitHub", "Gmail"]);
  // A website the person added stays in More apps.
  await expect(page.getByRole("group", { name: "More apps" }).locator(".side-name")).toHaveText(["Maps"]);
  await row(page, "Gmail").hover();
  await expect(card(page).locator(".card-line")).toHaveText("Google's website for email, as an app");
  await clearCalls(page);
  await card(page).getByRole("button", { name: "Open Gmail" }).click();
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.WebApp.Gmail.desktop" } }]);
});

// --------------------------------------------------------- type to find

test("typing finds an app the grid's way, says how many, and Return opens the first", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await page.keyboard.type("ca");
  expect(await rowNames(page)).toEqual(["Calculator", "Camera"]);
  expect(await labels(page)).toEqual([]);
  await expect(page.getByRole("list", { name: "Apps found" })).toBeVisible();
  await expect(page.locator(".side-count")).toHaveText("2 apps. Press Return to open Calculator.");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.Calculator.desktop" } }]);

  // A word inside a name finds it too.
  await find(page).fill("st");
  expect(await rowNames(page)).toEqual(["App store"]);
  await expect(page.locator(".side-count")).toHaveText("1 app. Press Return to open App store.");
  // Nothing found: said so, and Return opens nothing.
  await find(page).fill("zz");
  await expect(page.locator(".side-row")).toHaveCount(0);
  await expect(page.locator(".side-count")).toHaveText("No apps match “zz”.");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await calls(page)).toEqual([]);
  // Cleared: the groups again.
  await find(page).fill("");
  expect(await labels(page)).toEqual(["Work", "Pictures and music", "Internet", "Tools"]);
  await expect(page.locator(".side-count")).toHaveText("");
});

// -------------------------------------------------------------- the card

const LINES: [string, string][] = [
  ["Files", "Look at your files and folders"],
  ["Office", "Write documents, work with numbers and make presentations"],
  ["Notes", "Write things down"],
  ["Viewer", "Look at a page of text"],
  ["Photos", "Look after your pictures"],
  ["Camera", "Take a photo or record a video"],
  ["Music", "Play your music"],
  ["Browser", "Look at websites"],
  ["News", "Read stories from the sites you choose"],
  ["Calculator", "Do sums and convert units"],
  ["Terminal", "Type commands to your computer"],
  ["App store", "Find and install apps"],
  ["Settings", "Change how your computer looks and works"],
];

test("pointing at a row shows its card beside the panel: its name and, word for word, what it does", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid({ builtin: [...BOARD, item("Clock", "Clock")] })], SIDE);
  for (const [name, line] of LINES) {
    await row(page, name).hover();
    await expect(card(page).locator(".card-name")).toHaveText(name);
    await expect(card(page).locator(".card-line")).toHaveText(line);
    await expect(row(page, name)).toHaveClass(/chosen/);
  }
  // An app the boards don't describe shows no line.
  await row(page, "Clock").hover();
  await expect(card(page).locator(".card-name")).toHaveText("Clock");
  await expect(card(page).locator(".card-line")).toHaveCount(0);
});

test("the card as drawn: to the right of the panel, white, the switch and a blue Open", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await row(page, "Calculator").hover();
  const c = card(page);
  await expect(c).toBeVisible();
  await expect(c).toHaveAccessibleName("Calculator");
  const look = await page.evaluate(() => {
    const cs = (s: string) => getComputedStyle(document.querySelector(s)!);
    const p = document.querySelector(".side")!.getBoundingClientRect();
    const c = document.querySelector(".side-card")!.getBoundingClientRect();
    const r = document.querySelector(".side-row.chosen")!.getBoundingClientRect();
    return {
      gap: Math.round(c.left - p.right),
      rowInside: r.top + r.height / 2 >= c.top && r.top + r.height / 2 <= c.bottom,
      bg: cs(".side-card").backgroundColor,
      border: cs(".side-card").borderTopColor,
      radius: cs(".side-card").borderTopLeftRadius,
      shadow: cs(".side-card").boxShadow,
      icon: cs(".card-icon").width,
      name: { size: cs(".card-name").fontSize, weight: cs(".card-name").fontWeight, color: cs(".card-name").color },
      line: { color: cs(".card-line").color },
      dock: { color: cs(".card-dock-word").color },
      track: { w: cs(".card-track").width, h: cs(".card-track").height, bg: cs(".card-track").backgroundColor },
      open: { bg: cs(".card-open").backgroundColor, color: cs(".card-open").color, h: cs(".card-open").height, radius: cs(".card-open").borderTopLeftRadius, weight: cs(".card-open").fontWeight },
    };
  });
  expect(look.gap).toBe(12);
  // Beside its row.
  expect(look.rowInside).toBe(true);
  expect(look.bg).toBe(tokenRgb("page"));
  expect(look.border).toBe("rgb(217, 222, 232)");
  expect(look.radius).toBe("18px");
  expect(look.shadow).toBe("rgba(9, 20, 55, 0.32) 0px 24px 60px 0px");
  expect(look.icon).toBe("56px");
  // The board's 22 px is the scale's title step.
  expect(look.name).toEqual({ size: "20px", weight: "600", color: tokenRgb("ink") });
  expect(look.line.color).toBe(tokenRgb("quiet"));
  expect(look.dock.color).toBe(tokenRgb("quiet"));
  // Off: the switch grey Settings draws.
  expect(look.track).toEqual({ w: "40px", h: "24px", bg: "rgb(138, 145, 160)" });
  expect(look.open).toEqual({ bg: tokenRgb("brand"), color: tokenRgb("page"), h: "44px", radius: "9px", weight: "600" });
  await expect(page).toHaveScreenshot("launch-side-card.png");
});

test("In the dock writes the dock's pinned apps, the grid's way", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await row(page, "Files").hover();
  const dock = card(page).getByRole("switch", { name: "In the dock" });
  await expect(dock).toHaveAttribute("aria-checked", "true");
  await expect(card(page).locator(".card-track")).toHaveCSS("background-color", tokenRgb("brand"));

  await row(page, "Calculator").hover();
  await expect(dock).toHaveAttribute("aria-checked", "false");
  await clearCalls(page);
  await dock.click();
  expect(await lastCall(page, "apps_pin")).toEqual({ call: "apps_pin", args: { desktop_id: "org.pikkoos.Calculator.desktop", on: true } });
  await expect(dock).toHaveAttribute("aria-checked", "true");
  await dock.click();
  expect(await lastCall(page, "apps_pin")).toEqual({ call: "apps_pin", args: { desktop_id: "org.pikkoos.Calculator.desktop", on: false } });
  await expect(dock).toHaveAttribute("aria-checked", "false");
});

test("a refused pin is put back and said in words", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], { ...SIDE, replies: { apps_pin: { err: "That isn't in the list any more. Look again." } } });
  await row(page, "Notes").hover();
  const dock = card(page).getByRole("switch", { name: "In the dock" });
  await dock.click();
  await expect(page.locator(".side-notice")).toHaveText("That isn't in the list any more. Look again.");
  await expect(dock).toHaveAttribute("aria-checked", "false");
});

test("Open, and a row itself, open the app", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await row(page, "Music").hover();
  await clearCalls(page);
  await card(page).getByRole("button", { name: "Open Music" }).click();
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.Music.desktop" } }]);
  await clearCalls(page);
  await row(page, "Photos").click();
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.Photos.desktop" } }]);
});

// --------------------------------------------------------------- the foot

test("All apps opens the whole grid, here; Get more opens the App store", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid({ made: [item("made-bread-timer", "Bread timer", "made")] })], SIDE);
  await clearCalls(page);
  await page.getByRole("button", { name: "Get more" }).click();
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.AppStore.desktop" } }]);

  await clearCalls(page);
  await page.getByRole("button", { name: "All apps" }).click();
  // The launchpad as it is when the command bar opens it: the tint, the
  // heading, its pill with the focus, every section.
  await expect(page.getByRole("heading", { name: "Apps", level: 1 })).toBeVisible();
  await expect(panel(page)).toHaveCount(0);
  await expect(page.locator(".apps")).toHaveCSS("background-color", "rgba(9, 20, 55, 0.6)");
  await expect(page.getByRole("searchbox", { name: "Find an app" })).toBeFocused();
  await expect(page.getByRole("heading", { name: "Made by you", level: 2 })).toBeVisible();
  await expect(page.getByRole("button", { name: "Get more apps" })).toBeVisible();
  // Nothing went to the host for it.
  expect(await calls(page)).toEqual([]);
});

// ------------------------------------------------------- ways to close it

test("Esc and a press outside close it; a press on the panel or its card does not", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await row(page, "Files").hover();
  await clearCalls(page);
  await page.locator(".side-label", { hasText: "Work" }).click();
  await card(page).locator(".card-name").click();
  expect(await calls(page)).toEqual([]);
  // Out on the screen, over the windows.
  await page.mouse.click(1100, 700);
  expect(await calls(page)).toEqual([{ call: "surface_close" }]);
  await clearCalls(page);
  await page.keyboard.press("Escape");
  expect(await calls(page)).toEqual([{ call: "surface_close" }]);
});

// --------------------------------------------------------------- keyboard

test("keyboard: Down from the pill into the rows, the card follows, Up back to the pill, Return opens", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await expect(find(page)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "Files")).toBeFocused();
  await expect(card(page).locator(".card-name")).toHaveText("Files");
  // Down across a group's label.
  for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowDown");
  await expect(row(page, "Photos")).toBeFocused();
  await expect(card(page).locator(".card-line")).toHaveText("Look after your pictures");
  await expect(row(page, "Photos")).toHaveAccessibleDescription("Look after your pictures");
  await page.keyboard.press("End");
  await expect(row(page, "Settings")).toBeFocused();
  await page.keyboard.press("Home");
  await expect(row(page, "Files")).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(find(page)).toBeFocused();
  // Only one row is a Tab stop: the one the keyboard was on.
  await expect(page.locator('.side-row[tabindex="0"]')).toHaveCount(1);
  await expect(row(page, "Files")).toHaveAttribute("tabindex", "0");

  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "Office")).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await calls(page)).toEqual([{ call: "apps_launch", args: { desktop_id: "org.pikkoos.Office.desktop" } }]);

  // Found apps too: Down from the pill to the first one found.
  await find(page).focus();
  await page.keyboard.type("mu");
  await page.keyboard.press("ArrowDown");
  await expect(row(page, "Music")).toBeFocused();
  await expect(card(page).locator(".card-name")).toHaveText("Music");
});

// ------------------------------------------- high contrast, axe, motion

test("high contrast: ink edges on the panel, the card, the pill and the row pointed at; an off switch is an ink outline", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], SIDE);
  await emit(page, a11y(true));
  await expect(page.locator("html")).toHaveAttribute("data-hc", "");
  await row(page, "Calculator").hover();
  const ink = tokenRgb("ink");
  const look = await page.evaluate(() => {
    const cs = (s: string) => getComputedStyle(document.querySelector(s)!);
    return {
      panel: cs(".side").borderTopColor,
      card: cs(".side-card").borderTopColor,
      pill: cs(".side-find").boxShadow,
      row: cs(".side-row.chosen").boxShadow,
      foot: cs(".side-foot").borderTopColor,
      track: { bg: cs(".card-track").backgroundColor, edge: cs(".card-track").boxShadow },
      knob: cs(".card-knob").backgroundColor,
      quiet: cs(".card-line").color,
    };
  });
  expect(look.panel).toBe(ink);
  expect(look.card).toBe(ink);
  expect(look.pill).toContain(ink);
  expect(look.row).toContain(ink);
  expect(look.foot).toBe(ink);
  expect(look.track.bg).toBe(tokenRgb("page"));
  expect(look.track.edge).toContain(ink);
  expect(look.knob).toBe(ink);
  // Quiet text deepens.
  expect(look.quiet).toBe(tokenRgb("quiet", "hc.css"));
});

test("axe finds nothing serious, with the card showing and while finding, plain and high contrast", async ({ page }) => {
  const serious = async () =>
    (await new AxeBuilder({ page }).analyze()).violations
      .filter((v) => v.impact === "serious" || v.impact === "critical")
      .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
  await mount(page, "appsgrid", [DOCK, grid({ builtin: [...BOARD, item("Clock", "Clock")], made: [item("made-bread-timer", "Bread timer", "made")] })], SIDE);
  await row(page, "Calculator").hover();
  await expect(card(page)).toBeVisible();
  expect(await serious()).toEqual([]);
  await emit(page, a11y(true));
  expect(await serious()).toEqual([]);
  await find(page).fill("ca");
  expect(await serious()).toEqual([]);
});

test("slides in from its corner on the panel tokens and leaves faster", async ({ page }) => {
  await mount(page, "appsgrid", [DOCK, grid()], { ...SIDE, motion: true });
  await expect(panel(page)).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-motion", "enter");
  const anim = () =>
    page.locator(".side").evaluate((el) => {
      const s = getComputedStyle(el);
      return { name: s.animationName, origin: s.transformOrigin.split(" ").slice(0, 2).join(" ") };
    });
  expect(await anim()).toEqual({ name: "m-panel-in", origin: "0px 0px" });
  await page.evaluate(() => window.__pikkoMotion!("exit"));
  await expect(page.locator("html")).toHaveAttribute("data-motion", "exit");
  expect((await anim()).name).toBe("m-panel-out");
});

test("names stay text, and follow their own direction", async ({ page }) => {
  const hostile = '<img src=x onerror="window.__pwned=1">';
  await mount(page, "appsgrid", [DOCK, grid({ made: [item("made-x", hostile, "made"), item("made-ar", "الملاحظات", "made")] })], SIDE);
  await expect(row(page, hostile)).toBeVisible();
  await row(page, hostile).hover();
  await expect(card(page).locator(".card-name")).toHaveText(hostile);
  expect(await page.evaluate(() => (window as unknown as { __pwned?: number }).__pwned)).toBeUndefined();
  expect(await row(page, "الملاحظات").locator(".side-name").evaluate((el) => getComputedStyle(el).unicodeBidi)).toBe("plaintext");
  await find(page).fill("الم");
  expect(await find(page).evaluate((el) => getComputedStyle(el).unicodeBidi)).toBe("plaintext");
  expect(await rowNames(page)).toEqual(["الملاحظات"]);
});
