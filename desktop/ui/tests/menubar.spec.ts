import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import type { IndicatorKind } from "../src/gen/IndicatorKind";
import { calls, clearCalls, emit, mount, tokenRgb } from "./harness";

const LABELS: Record<IndicatorKind, string> = {
  device: "AI on device",
  device_and_cloud: "AI: device + cloud",
  working_device: "Working on this device",
  using_cloud: "Using the cloud",
  thinking: "Thinking…",
  off: "Assistant off",
};

function indicator(kind: IndicatorKind): Event {
  return { event: "indicator", data: { state: { kind, label: LABELS[kind] } } };
}

const BAR: Event = {
  event: "menu_bar",
  data: {
    front_app: "Firefox",
    front_detail: "firefox_firefox · Plutos OS",
    clock: "Fri 27 Nov  10:42",
    wifi: { ssid: "Home", strength: 74 },
    network: "wifi",
    battery: { percent: 82, charging: false },
    looking: false,
  },
};

const ABOUT = { name: "Plutos OS preview on Ubuntu 26.04 LTS", version: "0.1.0" };

async function open(page: Page, ...events: Event[]) {
  await mount(page, "menubar", [BAR, indicator("device"), ...events], {
    replies: { shell_open: { ok: ABOUT } },
  });
}

/** The kinds where the bar spells the label out; the rest are a dot alone. */
const SPELLED: IndicatorKind[] = ["working_device", "using_cloud", "thinking"];

/** The Pikko menu, top to bottom (no Present or Switch user: they come and go). */
const MENU = [
  "About this computer",
  "Settings\u2026Ctrl ,",
  "App store",
  "Force quit an app\u2026Ctrl Alt Esc",
  "Sleep",
  "Restart\u2026",
  "Shut down\u2026",
  // The hint is drawn in the item and left out of its name.
  "Lock screenSuper L",
  "Log out\u2026",
];

/** The menu with one more item right under Force quit. */
const withAfterForceQuit = (label: string) => MENU.flatMap((m) => (m.startsWith("Force quit") ? [m, label] : [m]));

const mark = (page: Page) => page.getByRole("button", { name: "Plutos menu" });
const ind = (page: Page) => page.locator('[data-part="indicator"]');
const dot = (page: Page) => page.locator('[data-part="indicator-dot"]');

test("indicator labels follow events", async ({ page }) => {
  await open(page);
  for (const kind of Object.keys(LABELS) as IndicatorKind[]) {
    await emit(page, indicator(kind));
    await expect(ind(page)).toHaveAttribute("aria-label", LABELS[kind]);
    await expect(ind(page)).toHaveText(SPELLED.includes(kind) ? LABELS[kind] : "");
    await expect(ind(page)).toHaveAttribute("title", LABELS[kind]);
    await expect(ind(page)).toHaveAttribute("role", "status");
    await expect(dot(page)).toBeVisible();
    await expect(ind(page)).toHaveAttribute("data-kind", kind);
  }
});

test("thinking is grey, the cloud is red, this device is green", async ({ page }) => {
  await open(page);
  const bg = () => dot(page).evaluate((el) => getComputedStyle(el).backgroundColor);
  await emit(page, indicator("thinking"));
  expect(await bg()).toBe(tokenRgb("quiet-on-glass"));
  await emit(page, indicator("using_cloud"));
  expect(await bg()).toBe(tokenRgb("needs-you-on-dark"));
  await emit(page, indicator("working_device"));
  expect(await bg()).toBe(tokenRgb("working-on-dark"));
  // Off is hollow: no fill at all.
  await emit(page, indicator("off"));
  expect(await bg()).toBe("rgba(0, 0, 0, 0)");
});

test("pikko menu is keyboard reachable", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Tab");
  await expect(mark(page)).toBeFocused();
  await expect(mark(page)).toHaveAttribute("aria-expanded", "false");

  await page.keyboard.press("Enter");
  const menu = page.getByRole("menu", { name: "Plutos menu" });
  await expect(menu).toBeVisible();
  await expect(mark(page)).toHaveAttribute("aria-expanded", "true");
  const items = menu.getByRole("menuitem");
  const about = menu.getByRole("menuitem", { name: "About this computer" });
  const logOut = menu.getByRole("menuitem", { name: "Log out" });
  const shutDown = menu.getByRole("menuitem", { name: "Shut down" });
  await expect(about).toBeFocused();
  // Down walks every item in order (separators are skipped) and wraps.
  for (let i = 1; i < MENU.length; i++) {
    await page.keyboard.press("ArrowDown");
    await expect(items.nth(i)).toBeFocused();
  }
  await expect(logOut).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(about).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(logOut).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(page.getByRole("menuitem", { name: "Lock screen" })).toBeFocused();
  await page.keyboard.press("Home");
  await expect(about).toBeFocused();
  await page.keyboard.press("End");
  await expect(logOut).toBeFocused();
  await expect(shutDown).toBeVisible();

  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await expect(mark(page)).toBeFocused();
  await expect(mark(page)).toHaveAttribute("aria-expanded", "false");
  await page.keyboard.press("ArrowDown");
  await expect(items).toHaveText(MENU);
});

test("the menu grows the surface while open and gives clicks back after", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await mark(page).click();
  await expect(page.getByRole("menu")).toBeVisible();
  let made = await calls(page);
  const grow = made.find((c) => c.call === "surface_request_height");
  expect(grow && grow.call === "surface_request_height" && grow.args.px > 32).toBe(true);
  const rects = made.filter((c) => c.call === "surface_set_input_rects").at(-1);
  expect(rects?.call === "surface_set_input_rects" && rects.args.rects.length).toBe(2);

  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toBeHidden();
  made = await calls(page);
  expect(made).toContainEqual({ call: "surface_request_height", args: { px: 32 } });
  expect(made).toContainEqual({
    call: "surface_set_input_rects",
    args: { rects: [{ x: 0, y: 0, width: 1440, height: 32 }] },
  });
});

test("about shows the preview card with the version", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await mark(page).click();
  await page.getByRole("menuitem", { name: "About this computer" }).click();
  const card = page.getByRole("dialog", { name: "About Plutos OS" });
  await expect(card).toBeVisible();
  await expect(card).toContainText("Plutos OS preview on Ubuntu 26.04 LTS");
  await expect(card).toContainText("Version 0.1.0");
  expect(await calls(page)).toContainEqual({ call: "shell_open", args: { target: "about" } });
  await page.keyboard.press("Escape");
  await expect(card).toBeHidden();
  await expect(mark(page)).toBeFocused();
});

test("log out, restart, shut down and sleep each ask the host once", async ({ page }) => {
  await open(page);
  for (const [name, action] of [
    ["Log out", "log_out"],
    ["Restart", "restart"],
    ["Shut down", "shut_down"],
    ["Sleep", "sleep"],
  ] as const) {
    await clearCalls(page);
    await mark(page).click();
    await page.getByRole("menuitem", { name }).click();
    await expect(page.getByRole("menu")).toBeHidden();
    const made = await calls(page);
    // Opening the menu also asks for the Switch user item (power_switch_item).
    expect(made.filter((c) => c.call === "power_request")).toEqual([
      { call: "power_request", args: { action } },
    ]);
  }
});

test("lock asks the host to lock", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await mark(page).click();
  await page.getByRole("menuitem", { name: "Lock screen" }).click();
  await expect(page.getByRole("menu")).toBeHidden();
  const made = await calls(page);
  expect(made.filter((c) => c.call === "power_request")).toEqual([
    { call: "power_request", args: { action: "lock" } },
  ]);
});

test("a lock the host refuses is said in words", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_request: { err: "Plutos couldn't lock the screen. Try again." } },
  });
  await mark(page).click();
  await page.getByRole("menuitem", { name: "Lock screen" }).click();
  await expect(page.getByRole("alert")).toHaveText("Plutos couldn't lock the screen. Try again.");
});

test("Super+M puts the keyboard on the Plutos menu, and Esc gives it back", async ({ page }) => {
  await open(page);
  await expect(mark(page)).not.toBeFocused();
  await clearCalls(page);
  await emit(page, { event: "keyboard_focus" });
  await expect(mark(page)).toBeFocused();
  // While it holds the keyboard the bar takes every click, so a click on a
  // window can give the keyboard back (the host can't see those clicks).
  await expect(page.locator('[data-part="catcher"]')).toHaveCount(1);
  let rects = (await calls(page)).filter((c) => c.call === "surface_set_input_rects").at(-1);
  expect(rects).toEqual({
    call: "surface_set_input_rects",
    args: { rects: [{ x: 0, y: 0, width: 1440, height: 900 }] },
  });
  // The arrows open the menu as usual; Esc closes it and gives the
  // keyboard back at once.
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menuitem", { name: "About this computer" })).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toBeHidden();
  let made = await calls(page);
  expect(made.filter((c) => c.call === "surface_release_keyboard")).toHaveLength(1);
  await expect(page.locator('[data-part="catcher"]')).toHaveCount(0);
  await expect(mark(page)).not.toBeFocused();
  rects = made.filter((c) => c.call === "surface_set_input_rects").at(-1);
  expect(rects).toEqual({
    call: "surface_set_input_rects",
    args: { rects: [{ x: 0, y: 0, width: 1440, height: 32 }] },
  });

  // A click outside the bar gives it back too, pressing nothing.
  await emit(page, { event: "keyboard_focus" });
  await expect(mark(page)).toBeFocused();
  await clearCalls(page);
  await page.mouse.click(700, 500);
  made = await calls(page);
  expect(made.filter((c) => !c.call.startsWith("surface_"))).toEqual([]);
  expect(made.filter((c) => c.call === "surface_release_keyboard")).toHaveLength(1);

  // Choosing something gives it back as well (the thing opened takes it).
  await emit(page, { event: "keyboard_focus" });
  await clearCalls(page);
  await page.keyboard.press("ArrowDown");
  await page.getByRole("menuitem", { name: "Lock screen" }).press("Enter");
  made = await calls(page);
  expect(made.map((c) => c.call).filter((c) => c === "surface_release_keyboard" || c === "power_request")).toEqual([
    "surface_release_keyboard",
    "power_request",
  ]);

  // The host took it back (Esc it saw first, Super+M again): the page lets
  // go without asking, and an open menu goes with it, so the Esc that
  // follows doesn't put focus back on the bar.
  await emit(page, { event: "keyboard_focus" });
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menu")).toBeVisible();
  await clearCalls(page);
  await emit(page, { event: "keyboard_released" });
  await expect(page.getByRole("menu")).toBeHidden();
  await page.keyboard.press("Escape");
  await expect(mark(page)).not.toBeFocused();
  expect((await calls(page)).filter((c) => c.call === "surface_release_keyboard")).toHaveLength(0);
  await emit(page, { event: "keyboard_focus" });
  await expect(mark(page)).toBeFocused();
  await clearCalls(page);
  await emit(page, { event: "keyboard_released" });
  await expect(mark(page)).not.toBeFocused();
  await expect(page.locator('[data-part="catcher"]')).toHaveCount(0);
  expect((await calls(page)).filter((c) => c.call === "surface_release_keyboard")).toHaveLength(0);
});

test("ask to change does not call agent", async ({ page }) => {
  await open(page);
  await expect(page.locator('[data-part="front-app"]')).toHaveText("Firefox");
  const before = await calls(page);
  await clearCalls(page);
  await page.getByRole("button", { name: /^Ask Plutos/ }).click();
  // Only shell_open: the app's name stays in the shell (the dock's
  // placeholder) and is never sent anywhere from here.
  expect(await calls(page)).toEqual([{ call: "shell_open", args: { target: "ask_bar" } }]);
  const all = JSON.stringify([...before, ...(await calls(page))]);
  expect(all).not.toContain("agent_");
  expect(all).not.toContain("Firefox");
});

test("status items open their panels", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await page.getByRole("button", { name: "Control centre" }).click();
  await page.getByRole("button", { name: /^Wi-Fi: Home/ }).click();
  await page.getByRole("button", { name: /10:42/ }).click();
  expect(await calls(page)).toEqual([
    { call: "shell_open", args: { target: "control_centre" } },
    { call: "shell_open", args: { target: "control_centre" } },
    { call: "shell_open", args: { target: "notifications" } },
  ]);
  await expect(page.locator('[data-part="battery"]')).toHaveText("82%");
  await expect(page.locator('[data-part="battery"]')).toHaveAttribute("aria-label", "Battery 82%");
});

test("Ask is an icon button on the right that opens the ask bar", async ({ page }) => {
  await open(page);
  const ask = page.locator('[data-part="ask"]');
  await expect(page.getByRole("button", { name: "Ask to change" })).toHaveCount(0);
  await expect(ask).toHaveAttribute("aria-label", "Ask Plutos (Super)");
  await expect(ask).toHaveAttribute("title", "Ask Plutos (Super)");
  await expect(ask.locator("svg")).toHaveCount(1);
  await expect(ask).toHaveText("");
  // On the right side, not the left.
  expect(await ask.evaluate((el) => el.closest(".side")?.classList.contains("right"))).toBe(true);
  await clearCalls(page);
  await ask.click();
  expect(await calls(page)).toEqual([{ call: "shell_open", args: { target: "ask_bar" } }]);
});

test("the right side runs in a Mac's order, the clock last", async ({ page }) => {
  await open(page, {
    event: "keyboard_layout",
    data: { names: ["us", "in"], labels: ["English", "Tamil"], current: 0 },
  }, { event: "menu_bar", data: { ...(BAR as Extract<Event, { event: "menu_bar" }>).data, looking: true } });
  const order = await page.locator(".side.right").evaluate((side) =>
    [...side.children].map((el) => el.getAttribute("data-part") ?? (el.classList.contains("clock") ? "clock" : (el.getAttribute("aria-label") ?? ""))),
  );
  expect(order).toEqual([
    "looking",
    "indicator",
    "layout",
    "Wi-Fi: Home",
    "battery",
    "ask",
    "Control centre",
    "clock",
  ]);
  // Left edge to right edge, in that order.
  const lefts = await page.locator(".side.right > *").evaluateAll((els) => els.map((e) => e.getBoundingClientRect().left));
  expect([...lefts].sort((a, b) => a - b)).toEqual(lefts);
});

test("battery: percent, a glyph filled to the level, and a bolt while charging", async ({ page }) => {
  const bat = page.locator('[data-part="battery"]');
  const fill = bat.locator(".battery-fill");
  const send = (percent: number, charging: boolean) =>
    emit(page, { event: "menu_bar", data: { ...(BAR as Extract<Event, { event: "menu_bar" }>).data, battery: { percent, charging } } });
  await open(page);
  await expect(bat).toHaveText("82%");
  await expect(bat).toHaveAttribute("aria-label", "Battery 82%");
  await expect(bat.locator(".icon-bolt")).toHaveCount(0);
  const w82 = Number(await fill.getAttribute("width"));
  expect(w82).toBeCloseTo(13 * 0.82, 2);
  await send(30, true);
  await expect(bat).toHaveText("30%");
  await expect(bat).toHaveAttribute("aria-label", "Battery 30%, charging");
  await expect(bat.locator(".icon-bolt")).toHaveCount(1);
  expect(Number(await fill.getAttribute("width"))).toBeCloseTo(13 * 0.3, 2);
  await send(0, false);
  await expect(bat.locator(".battery-fill")).toHaveCount(0);
  await send(100, false);
  expect(Number(await fill.getAttribute("width"))).toBeCloseTo(13, 2);
});

test("the clock and battery use the UI font with tabular figures", async ({ page }) => {
  await open(page);
  for (const sel of ['[data-part="battery"]', ".clock"]) {
    const css = await page.locator(sel).evaluate((el) => {
      const cs = getComputedStyle(el);
      return { family: cs.fontFamily, nums: cs.fontVariantNumeric };
    });
    expect(css.family, sel).not.toMatch(/mono/i);
    expect(css.nums, sel).toContain("tabular-nums");
  }
});

test("the button whose menu is open keeps its highlight", async ({ page }) => {
  await open(page);
  const bg = () => mark(page).evaluate((el) => getComputedStyle(el).backgroundColor);
  const before = await bg();
  await mark(page).click();
  await page.mouse.move(700, 200);
  await expect(mark(page)).toHaveAttribute("aria-expanded", "true");
  expect(await bg()).not.toBe(before);
  expect(await mark(page).evaluate((el) => getComputedStyle(el).borderRadius)).toBe("6px");
});

test("outside text stays text", async ({ page }) => {
  const hostile = '<img src="http://10.0.2.2/x.png" onerror="window.pwned=1"><b>Tax</b>';
  await open(page, {
    event: "menu_bar",
    data: {
      front_app: hostile,
      front_detail: `org.evil · ${hostile}`,
      clock: "Fri 27 Nov  10:42",
      wifi: { ssid: "<b>Home</b>", strength: 10 },
      network: "wifi",
      battery: null,
    },
  });
  const front = page.locator('[data-part="front-app"]');
  await expect(front).toHaveText(hostile);
  await expect(front).toHaveAttribute("title", `org.evil · ${hostile}`);
  await expect(page.getByRole("button", { name: /^Wi-Fi: <b>Home<\/b>/ })).toBeVisible();
  expect(await page.locator("img:not([aria-hidden]), b").count()).toBe(0);
  expect(await page.evaluate(() => (window as { pwned?: number }).pwned)).toBeUndefined();
  // No battery: nothing is shown for it.
  await expect(page.locator('[data-part="battery"]')).toHaveCount(0);
});

test("nothing in front shows Desktop and a quiet Wi-Fi", async ({ page }) => {
  await open(page, {
    event: "menu_bar",
    data: { front_app: null, front_detail: null, clock: "Fri 27 Nov  10:42", wifi: null, network: "offline", battery: null, looking: false },
  });
  await expect(page.locator('[data-part="front-app"]')).toHaveText("Desktop");
  await expect(page.getByRole("button", { name: "Wi-Fi: not connected" })).toBeVisible();
});

test("a cable reads as connected, not as no Wi-Fi", async ({ page }) => {
  await open(page, {
    event: "menu_bar",
    data: { front_app: null, front_detail: null, clock: "Fri 27 Nov  10:42", wifi: null, network: "cable", battery: null, looking: false },
  });
  await expect(page.getByRole("button", { name: "Connected by cable" })).toBeVisible();
  await expect(page.getByRole("button", { name: /Wi-Fi/ })).toHaveCount(0);
  await clearCalls(page);
  await page.getByRole("button", { name: "Connected by cable" }).click();
  expect(await calls(page)).toEqual([{ call: "shell_open", args: { target: "control_centre" } }]);
});

test("the glass reloads when the wallpaper changes", async ({ page }) => {
  await mount(page, "menubar", [BAR], { query: "?output=HEADLESS-1" });
  const glass = page.locator(".bar .glass");
  const url = () => glass.evaluate((el) => (el as HTMLElement).style.backgroundImage);
  expect(await url()).toContain("../glass/HEADLESS-1/menubar.png");
  const first = await url();
  await emit(page, { event: "glass", data: { version: 7 } });
  await expect.poll(url).toContain("menubar.png?v=7");
  expect(await url()).not.toBe(first);
});

test("golden menubar", async ({ page }) => {
  await open(page);
  await expect(page).toHaveScreenshot("menubar.png");
});

test("axe: no serious or critical violations", async ({ page }) => {
  await open(page);
  const serious = async () => {
    const r = await new AxeBuilder({ page }).analyze();
    return r.violations
      .filter((v) => v.impact === "serious" || v.impact === "critical")
      .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
  };
  expect(await serious()).toEqual([]);
  await mark(page).click();
  await expect(page.getByRole("menu")).toBeVisible();
  expect(await serious()).toEqual([]);
});

test("any other connection reads Connected", async ({ page }) => {
  const bar = (data: Partial<Extract<Event, { event: "menu_bar" }>["data"]>): Event => ({
    event: "menu_bar",
    data: { front_app: null, front_detail: null, clock: "Fri 27 Nov  10:42", wifi: null, network: "offline", battery: null, looking: false, ...data },
  });
  await open(page, bar({ network: "other" }));
  await expect(page.getByRole("button", { name: "Connected", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: /not connected/ })).toHaveCount(0);
  // Wi-Fi whose access point isn't known: connected, not "not connected".
  await emit(page, bar({ network: "wifi", wifi: null }));
  await expect(page.getByRole("button", { name: "Connected", exact: true })).toBeVisible();
  await emit(page, bar({ network: "offline" }));
  await expect(page.getByRole("button", { name: "Wi-Fi: not connected" })).toBeVisible();
});

test("joining a network reads Connecting until it is in use", async ({ page }) => {
  const bar = (data: Partial<Extract<Event, { event: "menu_bar" }>["data"]>): Event => ({
    event: "menu_bar",
    data: { front_app: null, front_detail: null, clock: "Fri 27 Nov  10:42", wifi: null, network: "offline", battery: null, looking: false, ...data },
  });
  await open(page, bar({ network: "connecting", wifi: { ssid: "Office", strength: 70 } }));
  const joining = page.getByRole("button", { name: "Connecting to Office…" });
  await expect(joining).toBeVisible();
  await expect(joining).toHaveClass(/connecting/);
  // Before the access point is known, no name.
  await emit(page, bar({ network: "connecting", wifi: null }));
  await expect(page.getByRole("button", { name: "Connecting…", exact: true })).toBeVisible();
  await emit(page, bar({ network: "wifi", wifi: { ssid: "Office", strength: 70 } }));
  await expect(page.getByRole("button", { name: "Wi-Fi: Office" })).toBeVisible();
  await expect(page.locator(".wifi.connecting")).toHaveCount(0);
});

test("the focus ring stays inside the 32 px bar", async ({ page }) => {
  await open(page);
  const names: string[] = [];
  for (let i = 0; i < 8; i++) {
    await page.keyboard.press("Tab");
    const ring = await page.evaluate(() => {
      const el = document.activeElement as HTMLElement | null;
      if (!el || el === document.body) return null;
      const cs = getComputedStyle(el);
      const r = el.getBoundingClientRect();
      const out = Number.parseFloat(cs.outlineOffset) + Number.parseFloat(cs.outlineWidth);
      return {
        name: el.getAttribute("aria-label") ?? el.textContent ?? "",
        style: cs.outlineStyle,
        top: r.top - out,
        bottom: r.bottom + out,
      };
    });
    if (!ring) break;
    names.push(ring.name);
    expect(ring.style, ring.name).not.toBe("none");
    expect(ring.top, ring.name).toBeGreaterThanOrEqual(0);
    expect(ring.bottom, ring.name).toBeLessThanOrEqual(32);
  }
  // Every control in the bar: the mark, Wi-Fi, Ask, control centre, clock.
  expect(names.length).toBe(5);
});

test("the clock is named with what it opens", async ({ page }) => {
  await open(page);
  await expect(page.locator(".clock")).toHaveAttribute("aria-label", "Fri 27 Nov  10:42, notifications");
});

test("a refusal from the host is shown in plain words", async ({ page }) => {
  const words = "That isn't in this preview of Plutos yet.";
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { shell_open: { err: words }, power_request: { err: "Plutos couldn't log you out. Try again." } },
  });
  await page.getByRole("button", { name: "Control centre" }).click();
  const notice = page.getByRole("alert");
  await expect(notice).toHaveText(words);
  // It has room below the bar and takes clicks there while it shows.
  const made = await calls(page);
  expect(made.some((c) => c.call === "surface_request_height" && c.args.px > 32)).toBe(true);
  await page.keyboard.press("Escape");
  await expect(notice).toBeHidden();
  await mark(page).click();
  await page.getByRole("menuitem", { name: "Log out" }).click();
  await expect(page.getByRole("alert")).toHaveText("Plutos couldn't log you out. Try again.");
});

test("about keeps the menu open until the reply comes", async ({ page }) => {
  await open(page);
  await mark(page).click();
  await expect(page.getByRole("menu")).toBeVisible();
  await clearCalls(page);
  await page.getByRole("menuitem", { name: "About this computer" }).click();
  await expect(page.getByRole("dialog", { name: "About Plutos OS" })).toBeVisible();
  // Straight from the menu to the card: never shrunk back to the bar.
  const made = await calls(page);
  expect(made).not.toContainEqual({ call: "surface_request_height", args: { px: 32 } });
  expect(made).not.toContainEqual({
    call: "surface_set_input_rects",
    args: { rects: [{ x: 0, y: 0, width: 1440, height: 32 }] },
  });
});

test("an about reply after the menu was dismissed is ignored", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { shell_open: { ok: ABOUT, delayMs: 400 } },
  });
  await mark(page).click();
  await page.getByRole("menuitem", { name: "About this computer" }).click();
  // Still waiting for the host: the menu stays meanwhile.
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toBeHidden();
  await page.waitForTimeout(800);
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("wi-fi with an unknown signal shows a neutral icon", async ({ page }) => {
  await open(page, {
    event: "menu_bar",
    data: { front_app: null, front_detail: null, clock: "Fri 27 Nov  10:42", wifi: null, network: "wifi", battery: null, looking: false },
  });
  const icon = page.getByRole("button", { name: "Connected", exact: true }).locator(".icon-wifi");
  await expect(icon).toHaveAttribute("data-signal", "unknown");
  // Neither full bars nor crossed out.
  await expect(icon.locator(".arc:not(.dim):not(.neutral)")).toHaveCount(0);
  await emit(page, BAR);
  await expect(page.getByRole("button", { name: "Wi-Fi: Home" }).locator(".icon-wifi")).toHaveAttribute("data-signal", "74");
});

test("menubar_shows_the_looking_dot_only_when_looking", async ({ page }) => {
  await open(page);
  await expect(page.locator('[data-part="looking"]')).toHaveCount(0);
  const bar = (looking: boolean): Event => ({
    event: "menu_bar",
    data: { ...(BAR as Extract<Event, { event: "menu_bar" }>).data, looking },
  });
  await emit(page, bar(true));
  const dot = page.getByRole("img", { name: "Plutos is looking at your screen" });
  await expect(dot).toBeVisible();
  await expect(dot).toHaveAttribute("title", "Plutos is looking at your screen");
  await emit(page, bar(false));
  await expect(page.locator('[data-part="looking"]')).toHaveCount(0);
});

// The looking dot while Plutos reads apps (PAP Task 25): it opens the list
// of them, each with "Stop reading <App>".
const reading = (...apps: [string, string][]): Event => ({
  event: "pap_reading",
  data: { apps: apps.map(([app_id, name]) => ({ app_id, name })) },
});

test("looking_dot_lists_the_apps_read_and_stops_one", async ({ page }) => {
  await open(page);
  await expect(page.locator('[data-part="looking"]')).toHaveCount(0);
  await emit(page, reading(["org.example.Mail", "Mail"], ["org.pikkoos.Notes", "Notes <b>2</b>"]));
  const dot = page.getByRole("button", { name: "Plutos is reading Mail, Notes <b>2</b>" });
  await expect(dot).toBeVisible();
  await expect(dot).toHaveAttribute("data-part", "looking");
  await dot.click();
  const card = page.getByRole("dialog", { name: "Plutos is reading" });
  await expect(card).toBeVisible();
  // Names are text, never markup.
  await expect(card.getByRole("button", { name: /^Stop reading/ })).toHaveText(["Stop reading Mail", "Stop reading Notes <b>2</b>"]);
  expect(await card.locator("b").count()).toBe(0);
  await clearCalls(page);
  await card.getByRole("button", { name: "Stop reading Mail" }).click();
  expect(await calls(page)).toEqual([{ call: "shell_stop_reading", args: { app_id: "org.example.Mail" } }]);
  // The host sends the list back without it; the card follows.
  await emit(page, reading(["org.pikkoos.Notes", "Notes"]));
  await expect(card.getByRole("button", { name: /^Stop reading/ })).toHaveText(["Stop reading Notes"]);
  // Nothing read any more: the dot and its card go.
  await emit(page, reading());
  await expect(card).toHaveCount(0);
  await expect(page.locator('[data-part="looking"]')).toHaveCount(0);
});

test("looking_dot_names_the_site_a_browser_shows", async ({ page }) => {
  // Task 44a: a browser's entry says the page's site, as the browser gave it.
  const withSite: Event = {
    event: "pap_reading",
    data: { apps: [{ app_id: "firefox", name: "Firefox", site: "mail.example.com" }, { app_id: "org.pikkoos.Notes", name: "Notes" }] },
  };
  await open(page);
  await emit(page, withSite);
  const dot = page.getByRole("button", { name: "Plutos is reading Firefox, mail.example.com, Notes" });
  await expect(dot).toBeVisible();
  await dot.click();
  const card = page.getByRole("dialog", { name: "Plutos is reading" });
  await expect(card.getByText("Firefox shows mail.example.com")).toBeVisible();
  await expect(card.getByRole("button", { name: /^Stop reading/ })).toHaveText(["Stop reading Firefox", "Stop reading Notes"]);
  await clearCalls(page);
  await card.getByRole("button", { name: "Stop reading Firefox" }).click();
  expect(await calls(page)).toEqual([{ call: "shell_stop_reading", args: { app_id: "firefox" } }]);
});

test("looking_dot_says_who_reads_and_that_more_apps_are_read", async ({ page }) => {
  // The compositor says which apps are read, a local dump's too: outside a
  // job the card says "right now", and "And other apps" when it names fewer
  // than are read.
  const dump: Event = {
    event: "pap_reading",
    data: { apps: [{ app_id: "org.example.Notes", name: "Field Notes" }], more: true },
  };
  await open(page);
  await emit(page, dump);
  const dot = page.getByRole("button", { name: "Plutos is reading Field Notes and other apps" });
  await expect(dot).toBeVisible();
  await dot.click();
  const card = page.getByRole("dialog", { name: "Plutos is reading" });
  await expect(card.locator(".privacy-by").first()).toHaveText("These apps, right now");
  await expect(card.getByText("And other apps")).toBeVisible();
  await expect(card.getByRole("button", { name: /^Stop reading/ })).toHaveText(["Stop reading Field Notes"]);
  // A job reads the same app, and nothing more.
  await emit(page, { event: "pap_reading", data: { apps: [{ app_id: "org.example.Notes", name: "Field Notes" }], job: true } });
  await expect(card.locator(".privacy-by").first()).toHaveText("This app, for this job");
  await expect(card.getByText("And other apps")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Plutos is reading Field Notes" })).toBeVisible();
  // The read ends: the card and the dot go.
  await emit(page, reading());
  await expect(card).toHaveCount(0);
  await expect(page.locator('[data-part="looking"]')).toHaveCount(0);
});

test("looking_dot_says_the_hosts_refusal", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device"), reading(["org.example.Mail", "Mail"])], {
    replies: { shell_stop_reading: { err: "Plutos isn't reading that app now." } },
  });
  await page.locator('[data-part="looking"]').click();
  await page.getByRole("button", { name: "Stop reading Mail" }).click();
  await expect(page.getByRole("alert")).toHaveText("Plutos isn't reading that app now.");
});

// Present (Task 26): offered while two screens extend the desktop; the
// same item turns it off.
const present = (available: boolean, on: boolean): Event => ({ event: "present", data: { available, on } });

test("Present shows only while two screens extend the desktop, and turns into Stop presenting", async ({ page }) => {
  await open(page, present(false, false));
  await mark(page).click();
  await expect(page.getByRole("menu").getByRole("menuitem")).toHaveText(MENU);
  await page.keyboard.press("Escape");

  await emit(page, present(true, false));
  await mark(page).click();
  const menu = page.getByRole("menu", { name: "Plutos menu" });
  await expect(menu.getByRole("menuitem")).toHaveText(withAfterForceQuit("Present"));
  await clearCalls(page);
  await menu.getByRole("menuitem", { name: "Present" }).click();
  await expect(page.getByRole("menu")).toBeHidden();
  expect((await calls(page)).filter((c) => c.call === "present_set")).toEqual([
    { call: "present_set", args: { on: true } },
  ]);

  await emit(page, present(true, true));
  await mark(page).click();
  await expect(menu.getByRole("menuitem")).toHaveText(withAfterForceQuit("Stop presenting"));
  await clearCalls(page);
  await menu.getByRole("menuitem", { name: "Stop presenting" }).click();
  expect((await calls(page)).filter((c) => c.call === "present_set")).toEqual([
    { call: "present_set", args: { on: false } },
  ]);
});

test("a Present the host refuses is said in words", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device"), present(true, false)], {
    replies: { present_set: { err: "Plug in another screen to present on it." } },
  });
  await mark(page).click();
  await page.getByRole("menuitem", { name: "Present" }).click();
  await expect(page.getByRole("alert")).toHaveText("Plug in another screen to present on it.");
});

// ---------------------------------------------------------- the system menu

const menuOf = (page: Page) => page.getByRole("menu", { name: "Plutos menu" });

test("the menu has its sections in order, separators between them", async ({ page }) => {
  await open(page);
  await mark(page).click();
  const menu = menuOf(page);
  await expect(menu.getByRole("menuitem")).toHaveText(MENU);
  // Four lines: after About, after App store, after Force quit, after Shut down.
  await expect(menu.getByRole("separator")).toHaveCount(4);
  const order = await menu.evaluate((el) =>
    Array.from(el.children).map((c) => (c.getAttribute("role") === "separator" ? "-" : (c.textContent ?? ""))),
  );
  expect(order).toEqual([
    "About this computer",
    "-",
    "Settings…Ctrl ,",
    "App store",
    "-",
    "Force quit an app…Ctrl Alt Esc",
    "-",
    "Sleep",
    "Restart…",
    "Shut down…",
    "-",
    "Lock screenSuper L",
    "Log out…",
  ]);
});

test("the menu shows the shortcuts labwc binds, and only those", async ({ page }) => {
  await open(page);
  await mark(page).click();
  const menu = menuOf(page);
  // rc.xml binds Super+L (lock), Ctrl+, (Settings) and Ctrl+Alt+Esc (Force quit).
  await expect(menu.locator(".menu-key")).toHaveText(["Ctrl ,", "Ctrl Alt Esc", "Super L"]);
  await expect(menu.getByRole("menuitem", { name: "Lock screen" })).toHaveAttribute("aria-keyshortcuts", "Meta+L");
  await expect(menu.getByRole("menuitem", { name: "Settings" })).toHaveAttribute("aria-keyshortcuts", "Control+Comma");
  await expect(menu.getByRole("menuitem", { name: "Force quit" })).toHaveAttribute("aria-keyshortcuts", "Control+Alt+Escape");
  // The rest have no key.
  await expect(menu.getByRole("menuitem", { name: "App store" })).not.toHaveAttribute("aria-keyshortcuts", /.+/);
  await expect(menu.getByRole("menuitem", { name: "Sleep" })).not.toHaveAttribute("aria-keyshortcuts", /.+/);
});

test("Ctrl+Alt+Esc (force_quit_open from the host) opens the Force quit dialog with no menu click", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_force_quit_list: { ok: APPS } },
  });
  await emit(page, { event: "keyboard_focus" });
  await emit(page, { event: "force_quit_open", data: { id: null } });
  const dialog = page.getByRole("dialog", { name: "Force quit an app" });
  await expect(dialog.getByRole("list", { name: "Open apps" }).getByRole("button")).toHaveCount(2);
  // The list came from the host's own call, and nothing is ended yet.
  expect((await calls(page)).filter((c) => c.call === "power_force_quit_list")).toHaveLength(1);
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([]);
});

test("Force quit opens with the system monitor's app picked, and picks nothing when it is gone", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_force_quit_list: { ok: APPS } },
  });
  await emit(page, { event: "keyboard_focus" });
  await emit(page, { event: "force_quit_open", data: { id: "firefox.desktop" } });
  const dialog = page.getByRole("dialog", { name: "Force quit an app" });
  const firefox = dialog.locator('[data-app="firefox.desktop"]');
  await expect(firefox).toHaveAttribute("aria-pressed", "true");
  await expect(firefox).toBeFocused();
  // Asked for again while it is up: the new app is the one picked.
  await emit(page, { event: "force_quit_open", data: { id: "org.pikkoos.Notes.desktop" } });
  await expect(dialog.locator('[data-app="org.pikkoos.Notes.desktop"]')).toHaveAttribute("aria-pressed", "true");
  await expect(firefox).toHaveAttribute("aria-pressed", "false");
  // One that isn't open any more: nothing is picked, and nothing was ended.
  await emit(page, { event: "force_quit_open", data: { id: "gone.desktop" } });
  await expect(dialog.locator('[aria-pressed="true"]')).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Force quit", exact: true })).toBeDisabled();
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([]);
});

test("Settings and App store open those apps through shell_open", async ({ page }) => {
  await open(page);
  for (const [name, target] of [
    ["Settings", "settings"],
    ["App store", "app_store"],
  ] as const) {
    await clearCalls(page);
    await mark(page).click();
    await page.getByRole("menuitem", { name }).click();
    await expect(page.getByRole("menu")).toBeHidden();
    expect((await calls(page)).filter((c) => c.call === "shell_open")).toEqual([
      { call: "shell_open", args: { target } },
    ]);
  }
});

test("an app the host can't open is said in words", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { shell_open: { err: "That app isn't installed." } },
  });
  await mark(page).click();
  await page.getByRole("menuitem", { name: "App store" }).click();
  await expect(page.getByRole("alert")).toHaveText("That app isn't installed.");
});

test("Log out names the person when the host knows the name", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_user_name: { ok: { name: "Asha <b>K</b>" } } },
  });
  await mark(page).click();
  const logOut = menuOf(page).getByRole("menuitem", { name: "Log out" });
  await expect(logOut).toHaveText("Log out Asha <b>K</b>…");
  await expect(logOut.locator("b")).toHaveCount(0);
  await clearCalls(page);
  await logOut.click();
  expect((await calls(page)).filter((c) => c.call === "power_request")).toEqual([
    { call: "power_request", args: { action: "log_out" } },
  ]);
});

test("Log out has no name when the host has none", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_user_name: { ok: { name: null } } },
  });
  await mark(page).click();
  await expect(menuOf(page).getByRole("menuitem", { name: "Log out" })).toHaveText("Log out…");
});

test("Switch user sits above Log out, and Sleep refused by the host is said in words", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: {
      power_switch_item: { ok: { label: "Switch user", closes_apps: false } },
      power_request: { err: "Plutos couldn't go to sleep. Try again." },
    },
  });
  await mark(page).click();
  const menu = menuOf(page);
  await expect(menu.getByRole("menuitem").nth(-2)).toHaveText("Switch user");
  await expect(menu.getByRole("menuitem").last()).toHaveText("Log out…");
  await menu.getByRole("menuitem", { name: "Sleep" }).click();
  await expect(page.getByRole("alert")).toHaveText("Plutos couldn't go to sleep. Try again.");
});

// Force quit an app…

const APPS = {
  apps: [
    { id: "org.pikkoos.Notes.desktop", name: "Notes" },
    { id: "firefox.desktop", name: "Firefox <i>fast</i>" },
  ],
};

async function openForceQuit(page: Page, list: unknown = APPS) {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_force_quit_list: { ok: list } },
  });
  await mark(page).click();
  await menuOf(page).getByRole("menuitem", { name: "Force quit" }).click();
  return page.getByRole("dialog", { name: "Force quit an app" });
}

test("Force quit an app lists the open apps, one row each, and sends nothing yet", async ({ page }) => {
  const dialog = await openForceQuit(page);
  await expect(dialog).toBeVisible();
  const rows = dialog.getByRole("list", { name: "Open apps" }).getByRole("button");
  await expect(rows).toHaveText(["Notes", "FFirefox <i>fast</i>"]);
  // Names are text, never markup.
  await expect(dialog.locator("i")).toHaveCount(0);
  // Pikko's own apps have their drawn icon (as in the dock); any other app
  // has its first letter.
  await expect(dialog.locator(".fq-icon.art > svg")).toHaveCount(1);
  await expect(rows.first().locator(".fq-icon")).toHaveClass(/art/);
  await expect(rows.nth(1).locator(".fq-icon")).toHaveText("F");
  // Nothing is picked: Force quit waits.
  await expect(dialog.getByRole("button", { name: "Force quit", exact: true })).toBeDisabled();
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([]);
  // It took over the menu without the surface shrinking in between.
  await expect(page.getByRole("menu")).toBeHidden();
  await expect(rows.first()).toBeFocused();
});

test("Force quit asks once, then sends the one app's id", async ({ page }) => {
  const dialog = await openForceQuit(page);
  await dialog.getByRole("button", { name: "Notes" }).click();
  await expect(dialog.getByRole("button", { name: "Notes" })).toHaveAttribute("aria-pressed", "true");
  await clearCalls(page);
  await dialog.getByRole("button", { name: "Force quit", exact: true }).click();
  // The question, in place; still nothing sent.
  const ask = page.getByRole("alertdialog", { name: "Force quit" });
  await expect(ask).toContainText("Force quit Notes?");
  await expect(ask.getByRole("button", { name: "Cancel" })).toBeFocused();
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([]);
  await ask.getByRole("button", { name: "Force quit" }).click();
  await expect(ask).toBeHidden();
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([
    { call: "power_force_quit", args: { id: "org.pikkoos.Notes.desktop" } },
  ]);
});

test("Cancel on the question goes back to the list and sends nothing", async ({ page }) => {
  const dialog = await openForceQuit(page);
  await dialog.getByRole("button", { name: "Firefox" }).click();
  await dialog.getByRole("button", { name: "Force quit", exact: true }).click();
  await clearCalls(page);
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("dialog", { name: "Force quit an app" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Firefox" })).toHaveAttribute("aria-pressed", "true");
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([]);
});

test("the arrow keys move between the rows, and Esc closes the dialog", async ({ page }) => {
  const dialog = await openForceQuit(page);
  const rows = dialog.getByRole("list", { name: "Open apps" }).getByRole("button");
  await expect(rows.first()).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(rows.nth(1)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(rows.first()).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(rows.nth(1)).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(mark(page)).toBeFocused();
  expect((await calls(page)).filter((c) => c.call === "power_force_quit")).toEqual([]);
});

test("with no app open the dialog says so", async ({ page }) => {
  const dialog = await openForceQuit(page, { apps: [] });
  await expect(dialog).toContainText("No apps are open.");
  await expect(dialog.getByRole("button", { name: "Force quit", exact: true })).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Done" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
});

test("a list or a force quit the host refuses is said in words", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: { power_force_quit_list: { err: "Plutos couldn't force quit that app. Try again." } },
  });
  await mark(page).click();
  await menuOf(page).getByRole("menuitem", { name: "Force quit" }).click();
  await expect(page.getByRole("alert")).toHaveText("Plutos couldn't force quit that app. Try again.");

  await mount(page, "menubar", [BAR, indicator("device")], {
    replies: {
      power_force_quit_list: { ok: APPS },
      power_force_quit: { err: "That app isn't running any more." },
    },
  });
  await mark(page).click();
  await menuOf(page).getByRole("menuitem", { name: "Force quit" }).click();
  const dialog = page.getByRole("dialog", { name: "Force quit an app" });
  await dialog.getByRole("button", { name: "Notes" }).click();
  await dialog.getByRole("button", { name: "Force quit", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Force quit" }).click();
  await expect(page.getByRole("alert")).toHaveText("That app isn't running any more.");
});

test("the Force quit dialog has room below the bar and takes clicks only on itself", async ({ page }) => {
  const dialog = await openForceQuit(page);
  await expect(dialog).toBeVisible();
  const made = await calls(page);
  const grow = made.filter((c) => c.call === "surface_request_height").at(-1);
  expect(grow && grow.call === "surface_request_height" && grow.args.px > 100).toBe(true);
  const rects = made.filter((c) => c.call === "surface_set_input_rects").at(-1);
  expect(rects?.call === "surface_set_input_rects" && rects.args.rects.length).toBe(2);
});

test("the system menu and the Force quit dialog pass the axe checks", async ({ page }) => {
  const dialog = await openForceQuit(page);
  await dialog.getByRole("button", { name: "Notes" }).click();
  const found = await new AxeBuilder({ page }).analyze();
  expect(found.violations.filter((v) => v.impact === "serious" || v.impact === "critical")).toEqual([]);
});

// ---------------------------------------------------------------- privacy dots

const privacy = (camera: string[], microphone: string[]): Event => ({ event: "privacy", data: { camera, microphone } });
const pdot = (page: Page, which: "camera" | "microphone") => page.locator(`[data-part="privacy-${which}"]`);

/** WCAG contrast ratio of two "rgb(r, g, b)" colours. */
function contrast(a: string, b: string): number {
  const lum = (c: string) => {
    const [r, g, bl] = c.match(/\d+/g)!.map(Number) as [number, number, number];
    const f = (v: number) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(bl);
  };
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p) as [number, number];
  return (x + 0.05) / (y + 0.05);
}

test("no dot while nothing uses the camera or the microphone", async ({ page }) => {
  await open(page, privacy([], []));
  await expect(page.locator(".privacy")).toHaveCount(0);
  // The controls in the bar are the same as before.
  await expect(page.locator("header button")).toHaveCount(5);
});

test("a dot for the camera (green) and another for the microphone (light red), each named for its apps", async ({ page }) => {
  await open(page, privacy(["Camera"], ["Meet", "Firefox"]));
  await expect(pdot(page, "camera")).toHaveAccessibleName("Camera is in use by Camera");
  await expect(pdot(page, "microphone")).toHaveAccessibleName("Microphone is in use by Meet, Firefox");
  const colour = (which: "camera" | "microphone") =>
    pdot(page, which).locator(".privacy-dot").evaluate((e) => getComputedStyle(e).backgroundColor);
  expect(await colour("camera")).toBe(tokenRgb("working-on-dark"));
  expect(await colour("microphone")).toBe(tokenRgb("needs-you-on-dark"));
  // Not colour alone: a circle and a rounded square.
  const radius = (which: "camera" | "microphone") =>
    pdot(page, which).locator(".privacy-dot").evaluate((e) => getComputedStyle(e).borderRadius);
  expect(await radius("camera")).toBe("50%");
  expect(await radius("microphone")).not.toBe("50%");
  // Both read well on the bar (AA is 3:1 for a graphic, 4.5:1 for text).
  const ground = tokenRgb("ground");
  expect(contrast(tokenRgb("working-on-dark"), ground)).toBeGreaterThan(4.5);
  expect(contrast(tokenRgb("needs-you-on-dark"), ground)).toBeGreaterThan(4.5);
  const axe = await new AxeBuilder({ page }).analyze();
  expect(axe.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id)).toEqual([]);
});

test("a dot goes when the use stops, and comes back with its apps", async ({ page }) => {
  await open(page, privacy([], ["Meet"]));
  await expect(pdot(page, "microphone")).toBeVisible();
  await emit(page, privacy([], []));
  await expect(page.locator(".privacy")).toHaveCount(0);
  await emit(page, privacy(["Camera"], []));
  await expect(pdot(page, "camera")).toBeVisible();
  await expect(pdot(page, "microphone")).toHaveCount(0);
});

test("clicking a dot says which app is using it; Esc, Done or a second click close it", async ({ page }) => {
  await open(page, privacy(["Camera"], ["Meet", "Firefox <i>fast</i>"]));
  await pdot(page, "microphone").click();
  const card = page.getByRole("dialog", { name: "Microphone is in use" });
  await expect(card).toBeVisible();
  await expect(card.getByText("Microphone is on")).toBeVisible();
  // App names are text, never markup.
  await expect(card.getByRole("list", { name: "Apps" }).getByRole("listitem")).toHaveText(["Meet", "Firefox <i>fast</i>"]);
  expect(await card.locator("i").count()).toBe(0);
  await expect(pdot(page, "microphone")).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  // The camera's, with one app.
  await pdot(page, "camera").click();
  const cam = page.getByRole("dialog", { name: "Camera is in use" });
  await expect(cam.getByRole("listitem")).toHaveText(["Camera"]);
  await expect(cam.getByText("Being used by", { exact: true })).toBeVisible();
  // A second click on the same dot closes it.
  await pdot(page, "camera").click();
  await expect(cam).toHaveCount(0);
  // Done closes too.
  await pdot(page, "camera").click();
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("dialog", { name: "Camera is in use" })).toHaveCount(0);
  // The card makes no host call of its own.
  expect((await calls(page)).filter((c) => /^(power|shell)_/.test(c.call))).toEqual([]);
});

test("an open card goes with its dot when the use stops", async ({ page }) => {
  await open(page, privacy(["Camera"], []));
  await pdot(page, "camera").click();
  await expect(page.getByRole("dialog", { name: "Camera is in use" })).toBeVisible();
  await emit(page, privacy([], []));
  await expect(page.locator(".privacy")).toHaveCount(0);
  await expect(page.getByRole("dialog", { name: "Camera is in use" })).toHaveCount(0);
});

test("golden menubar-privacy", async ({ page }) => {
  await open(page, privacy(["Camera"], ["Meet"]));
  await pdot(page, "microphone").click();
  await expect(page.getByRole("dialog", { name: "Microphone is in use" })).toBeVisible();
  await page.mouse.move(0, 400);
  await expect(page).toHaveScreenshot("menubar-privacy.png");
});

// ---- agent mode: the jobs item and "Stop all jobs"

function jobsRunning(running: number, waiting: number, stoppable?: boolean): Event {
  return { event: "jobs_running", data: stoppable === undefined ? { running, waiting } : { running, waiting, stoppable } };
}

test("with agent mode off the jobs item is plain text with no menu, as it always was", async ({ page }) => {
  await open(page, jobsRunning(2, 0));
  const item = page.locator('[data-part="jobs"]');
  await expect(item).toHaveText("2 jobs running");
  expect(await item.evaluate((el) => el.tagName)).toBe("SPAN");
  await expect(page.getByRole("button", { name: /jobs running/ })).toHaveCount(0);
  // Said false, it is the same.
  await emit(page, jobsRunning(2, 0, false));
  expect(await item.evaluate((el) => el.tagName)).toBe("SPAN");
  await expect(page.getByText("Stop all jobs")).toHaveCount(0);
});

test("with agent mode on the jobs item opens a menu with Stop all jobs", async ({ page }) => {
  await open(page, jobsRunning(3, 0, true));
  const item = page.getByRole("button", { name: "3 jobs running" });
  await expect(item).toHaveAttribute("aria-haspopup", "menu");
  await item.click();
  const stop = page.getByRole("menuitem", { name: "Stop all jobs" });
  await expect(stop).toBeVisible();
  await expect(item).toHaveAttribute("aria-expanded", "true");
  // Nothing is asked of the host until it is chosen.
  expect((await calls(page)).filter((c) => c.call === "shell_stop_jobs")).toEqual([]);
  await page.mouse.move(700, 400);
  await expect(page).toHaveScreenshot("menubar-jobs-menu.png");
  // A second click closes it.
  await item.click();
  await expect(stop).toHaveCount(0);
});

test("Stop all jobs asks the host once, with no arguments, and says what it did", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device"), jobsRunning(3, 0, true)], {
    replies: { shell_open: { ok: ABOUT }, shell_stop_jobs: { ok: { jobs: 3, runs: 2, approvals: 1 } } },
  });
  await page.getByRole("button", { name: "3 jobs running" }).click();
  await clearCalls(page);
  await page.getByRole("menuitem", { name: "Stop all jobs" }).click();
  expect((await calls(page)).filter((c) => c.call === "shell_stop_jobs")).toEqual([{ call: "shell_stop_jobs" }]);
  const note = page.getByRole("alert");
  await expect(note).toHaveText("Stopped all 3 jobs. Nothing was undone.");
  // The host refreshes the jobs after the reply (agentd now lists them paused),
  // so the count is gone: the bar never says "running" under "Stopped".
  await expect(page.locator('[data-part="jobs"]')).toHaveText("3 jobs running");
  await emit(page, jobsRunning(0, 0, true));
  await expect(page.locator('[data-part="jobs"]')).toHaveCount(0);
  await expect(page.getByText("jobs running")).toHaveCount(0);
  await expect(note).toBeVisible();
  await page.mouse.move(700, 400);
  await expect(page).toHaveScreenshot("menubar-jobs-stopped.png");
});

test("a refusal from the host is shown, not swallowed", async ({ page }) => {
  await mount(page, "menubar", [BAR, indicator("device"), jobsRunning(1, 0, true)], {
    replies: { shell_stop_jobs: { err: "I couldn't reach the assistant." } },
  });
  await page.getByRole("button", { name: "1 job running" }).click();
  await page.getByRole("menuitem", { name: "Stop all jobs" }).click();
  await expect(page.getByRole("alert")).toHaveText("I couldn't reach the assistant.");
});

test("the jobs menu works from the keyboard and Escape closes it", async ({ page }) => {
  await open(page, jobsRunning(0, 2, true));
  const item = page.getByRole("button", { name: "2 jobs need you" });
  await item.focus();
  await page.keyboard.press("Enter");
  const stop = page.getByRole("menuitem", { name: "Stop all jobs" });
  await expect(stop).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(stop).toHaveCount(0);
  await item.focus();
  await page.keyboard.press("Enter");
  await expect(stop).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect((await calls(page)).filter((c) => c.call === "shell_stop_jobs").length).toBe(1);
});

test("the jobs item and its menu pass axe", async ({ page }) => {
  await open(page, jobsRunning(2, 0, true));
  await page.getByRole("button", { name: "2 jobs running" }).click();
  await expect(page.getByRole("menuitem", { name: "Stop all jobs" })).toBeVisible();
  const r = await new AxeBuilder({ page }).analyze();
  expect(r.violations.filter((v) => v.impact === "serious" || v.impact === "critical")).toEqual([]);
});

test("the jobs menu goes when the jobs do", async ({ page }) => {
  await open(page, jobsRunning(2, 0, true));
  await page.getByRole("button", { name: "2 jobs running" }).click();
  await emit(page, jobsRunning(0, 0, true));
  await expect(page.getByRole("menuitem", { name: "Stop all jobs" })).toHaveCount(0);
  await expect(page.locator('[data-part="jobs"]')).toHaveCount(0);
});

// ---------------------------------------------------------------- phone dot

const phone = (names: string[]): Event => ({ event: "phone", data: { names } });

test("no phone dot while no phone is connected", async ({ page }) => {
  await open(page, phone([]));
  await expect(page.locator('[data-part="phone"]')).toHaveCount(0);
});

test("a connected phone shows a dot that names it, and it goes when the phone does", async ({ page }) => {
  await open(page, phone(["Pixel 8"]));
  const dot = page.locator('[data-part="phone"]');
  await expect(dot).toHaveCount(1);
  await expect(dot).toHaveAttribute("aria-label", "Connected from your phone: Pixel 8");
  await expect(dot).toHaveAttribute("title", "Connected from your phone: Pixel 8");
  await emit(page, phone(["Pixel 8", "Aman's phone"]));
  await expect(dot).toHaveAttribute("aria-label", "Connected from your phone: Pixel 8, Aman's phone");
  await emit(page, phone([]));
  await expect(dot).toHaveCount(0);
});

test("a phone's name is only ever text", async ({ page }) => {
  await open(page, phone(["<img src=x onerror=alert(1)>"]));
  await expect(page.locator('[data-part="phone"]')).toHaveAttribute("aria-label", /<img src=x/);
  await expect(page.locator(".side.right img")).toHaveCount(0);
});

test("golden menubar-phone", async ({ page }) => {
  await open(page, phone(["Pixel 8"]));
  await expect(page.locator('[data-part="phone"]')).toBeVisible();
  await expect(page).toHaveScreenshot("menubar-phone.png");
});
