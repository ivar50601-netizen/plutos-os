// The accessibility pass (Task 31, design 9.2.16) over every surface the
// shell shows:
// - axe finds nothing serious or critical, with high contrast off and on;
// - the host's `a11y` event sets `data-hc`, `data-reduce-motion` and the
//   root font scale, and takes them away again;
// - high contrast: every piece of text is at least 7:1 against the solid
//   colour behind it;
// - reduced motion: every transition and animation lasts 0s;
// - text scale: every piece of text grows with the scale;
// - each surface's main flow is done with keys only, and focus comes back
//   where it was after Esc.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { AppGroup } from "../src/gen/AppGroup";
import type { Call } from "../src/gen/Call";
import type { Event } from "../src/gen/Event";
import type { HomeChange } from "../src/gen/HomeChange";
import type { HomeReview } from "../src/gen/HomeReview";
import type { NotificationView } from "../src/gen/NotificationView";
import type { PowerView } from "../src/gen/PowerView";
import type { ResultGroup } from "../src/gen/ResultGroup";
import { REPLIES as CALENDAR } from "./calendar-view";
import { clockWith } from "./clock-view";
import { filesView, showDocuments, showZipLines } from "./files-view";
import { openMusic } from "./music-view";
import { openPhotos } from "./photos-view";
import { calls, clearCalls, emit, emitApp, mount, mountApp, type MountOptions, setReply } from "./harness";

// ---------------------------------------------------------------- fixtures

const ID = "6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c4d";
const CHANGE = "0b7a3e21-5c4d-4e6f-9a8b-1c2d3e4f5a6b";

const BAR: Event = {
  event: "menu_bar",
  data: {
    front_app: "Firefox",
    front_detail: "firefox_firefox · Plutos OS",
    clock: "Fri 27 Nov  10:42",
    wifi: { ssid: "Home", strength: 74 },
    network: "wifi",
    battery: { percent: 82, charging: false },
  },
};
const INDICATOR: Event = { event: "indicator", data: { state: { kind: "device", label: "AI on device" } } };

const DOCK: Event = {
  event: "dock",
  data: {
    pinned: [
      { desktop_id: "firefox_firefox.desktop", name: "Firefox", detail: null, windows: [3], active_window: 3 },
      { desktop_id: "org.gnome.Nautilus.desktop", name: "Files", detail: null, windows: [], active_window: null },
    ],
    running: [],
  },
};
const APPROVAL: Event = {
  event: "agent_card",
  data: {
    kind: "needs_approval",
    id: ID,
    summary: "I'll free up 22 GB. This is exactly what goes.",
    details: ["Old installers in Downloads (14 files), 11.8 GB", "Browser cache, 6.1 GB"],
    not_run: ["Move old photos to the external drive"],
    approve_label: "Free up 22 GB",
    place: "device",
  },
};
const DONE: Event = {
  event: "agent_card",
  data: { kind: "done", message: "Done. 22 GB is free.", place: "device", change_id: CHANGE },
};

const CONTROL: Event = {
  event: "control",
  data: {
    opened: true,
    bluetooth: true,
    focus: false,
    night_light: false,
    brightness: 70,
    volume: 40,
    outputs: [
      { node: 57, name: "Speakers", default: true },
      { node: 61, name: "HDMI", default: false },
    ],
    device_only: false,
  },
};
const WIFI = {
  enabled: true,
  available: true,
  switched_off: false,
  networks: [
    { token: "w1-0", ssid: "Home-5G", strength: 74, secure: true, active: true },
    { token: "w1-1", ssid: "Library", strength: 40, secure: false, active: false },
  ],
};
const TIERS = [
  { kind: "just_does_it", label: "Just does it", actions: ["Volume and sound", "Wi-Fi"] },
  { kind: "asks_first", label: "Asks first", actions: ["Deleting files"] },
  { kind: "only_you", label: "Only you", actions: ["Passwords"] },
];

const MAIL: NotificationView = {
  id: 4,
  app: "Mail",
  summary: "New mail from Asha",
  body: "Lunch at 1?\nBring the slides.",
  actions: [
    { action: "archive", label: "Archive" },
    { action: "reply", label: "Reply" },
  ],
  clickable: true,
};
const FILES: NotificationView = {
  id: 5,
  app: "Files",
  summary: "Copied 3 files",
  body: "To Documents",
  actions: [],
  clickable: false,
};
const HISTORY: AppGroup[] = [
  { app: "Mail", notifications: [MAIL] },
  { app: "Files", notifications: [FILES] },
];

const GROUPS: ResultGroup[] = [
  {
    kind: "apps",
    items: [
      { token: "t-app", title: "TestApp", detail: "Application", open_with: [], copyable: false, pinnable: true },
      { token: "t-edit", title: "Text Editor", detail: "Application", open_with: [], copyable: false, pinnable: false },
    ],
  },
  {
    kind: "files",
    items: [
      {
        token: "t-notes",
        title: "test notes.txt",
        detail: "~/Documents",
        open_with: [{ desktop_id: "org.gnome.TextEditor.desktop", name: "Text Editor" }],
        copyable: true,
        pinnable: false,
      },
    ],
  },
];
const results = (groups: ResultGroup[], query_id: number): Event => ({ event: "results", data: { query_id, groups } });

const ASK_SHUT_DOWN: PowerView = { action: "shut_down", ask: true, apps: [], more: 0, busy: [], update: false };
const STILL_OPEN: PowerView = {
  action: "shut_down",
  ask: false,
  apps: ["TestApp", "Text Editor"],
  more: 0,
  busy: ["Firefox is downloading"],
  update: true,
};

const WALLPAPER: Event = {
  event: "wallpaper",
  data: {
    opened: true,
    choices: ["sunrise", "dawn", "night", "monsoon"],
    screens: [
      { output: "HEADLESS-1", label: "laptop screen", current: "dawn" },
      { output: "HEADLESS-2", label: "DELL U2720Q", current: "sunrise" },
    ],
  },
};

const LAUNCHPAD: Event = {
  event: "apps_grid",
  data: {
    builtin: ["Files", "Notes", "Camera", "Calculator", "Settings"].map((n) => ({
      desktop_id: `org.pikkoos.${n}.desktop`,
      name: n,
      pinned: n === "Files",
      kind: "builtin" as const,
    })),
    made: [{ desktop_id: "made-bread-timer", name: "Bread timer", pinned: false, kind: "made" }],
    web: [{ desktop_id: "web-maps", name: "Maps", pinned: true, kind: "web" }],
    can_make: false,
    store: true,
  },
};

const HOME_ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};
const HOME_THREAD = {
  v: 1,
  items: [{ id: `review-${ID}`, at: 2, kind: "review", run: ID, job: CHANGE, name: "Downloads tidy-up", rev: 0 }],
};
/** A line of every kind: each has a badge in its own colours. */
const KINDS: HomeChange[] = ["created", "edited", "moved", "ran", "screen", "drafted", "scheduled", "trashed"];
const HOME_REVIEW: HomeReview = {
  run: ID,
  job: CHANGE,
  label: "Downloads tidy-up",
  state: "open",
  lines: KINDS.map((what, n) => ({
    id: `0000000${n}-0000-4000-8000-000000000000`,
    what,
    label: `file ${n}`,
    app: "Files",
    state: "kept",
    summary_line: "Changed",
    from_dir: "Downloads",
    to_dir: "Documents",
    size_kb: 12,
    preview: null,
  })),
  damaged: false,
  keep_until_unix: null,
  ask: null,
  notice: "",
};

type Fixture = {
  name: string;
  surface: string;
  events: Event[];
  opts?: MountOptions;
  /** Waits until the surface shows everything it will. */
  settle?: (page: Page) => Promise<void>;
};

const armed = (page: Page) => page.waitForTimeout(700);

/** Every surface the shell shows, as the host opens it. */
const FIXTURES: Fixture[] = [
  { name: "menu bar", surface: "menubar", events: [BAR, INDICATOR], opts: { query: "?output=HEADLESS-1" } },
  {
    name: "menu bar, menu open",
    surface: "menubar",
    events: [BAR, INDICATOR],
    settle: async (page) => {
      await emit(page, { event: "keyboard_focus" });
      await page.keyboard.press("ArrowDown");
      await expect(page.getByRole("menu", { name: "Plutos menu" })).toBeVisible();
    },
  },
  { name: "dock", surface: "dock", events: [DOCK, INDICATOR] },
  {
    name: "dock, approval",
    surface: "dock",
    events: [DOCK, INDICATOR, APPROVAL],
    settle: async (page) => {
      await expect(page.locator('[data-part="card"]')).toHaveAttribute("data-armed", "true");
    },
  },
  {
    name: "dock, done",
    surface: "dock",
    events: [DOCK, INDICATOR, DONE],
    settle: async (page) => {
      await expect(page.locator('[data-part="card"]')).toHaveAttribute("data-armed", "true");
    },
  },
  {
    name: "control centre",
    surface: "control",
    events: [CONTROL],
    opts: { replies: { net_wifi_list: { ok: WIFI }, agent_tiers: { ok: TIERS } } },
    settle: async (page) => {
      await expect(page.getByRole("region", { name: "What the AI does without asking" })).toContainText("Only you");
    },
  },
  { name: "banners", surface: "banners", events: [{ event: "banners", data: [MAIL, FILES] }] },
  { name: "notification history", surface: "history", events: [{ event: "history", data: HISTORY }] },
  { name: "osd", surface: "osd", events: [{ event: "osd", data: { kind: "volume", percent: 45 } }] },
  {
    name: "command bar",
    surface: "cmdbar",
    events: [results([], 0)],
    settle: async (page) => {
      await page.getByRole("combobox", { name: "Search" }).fill("te");
      await emit(page, results(GROUPS, 3));
      await expect(page.getByRole("option")).toHaveCount(3);
    },
  },
  {
    name: "power question",
    surface: "dialog",
    events: [{ event: "power", data: ASK_SHUT_DOWN }],
    opts: { query: "?kind=power" },
    settle: armed,
  },
  {
    name: "power, still open",
    surface: "dialog",
    events: [{ event: "power", data: STILL_OPEN }],
    opts: { query: "?kind=power" },
    settle: armed,
  },
  { name: "restart toast", surface: "dialog", events: [], opts: { query: "?kind=restart" } },
  {
    name: "first-plug card",
    surface: "dialog",
    events: [{ event: "first_plug", data: { head: "DP-1", label: "DELL U2720Q", side: "right", main: false } }],
  },
  {
    name: "unplug toast",
    surface: "dialog",
    events: [{ event: "toast", data: { text: "3 windows moved to the laptop screen" } }],
    opts: { query: "?kind=toast" },
  },
  { name: "wallpaper picker", surface: "wallpaper", events: [WALLPAPER] },
  { name: "launchpad", surface: "appsgrid", events: [LAUNCHPAD] },
  {
    name: "launchpad, finding",
    surface: "appsgrid",
    events: [LAUNCHPAD],
    settle: async (page) => {
      await page.getByRole("searchbox", { name: "Find an app" }).fill("ca");
      await expect(page.locator(".count")).toHaveText("2 apps. Press Return to open Calculator.");
    },
  },
  {
    name: "launchpad, the side panel with a card",
    surface: "appsgrid",
    events: [LAUNCHPAD],
    opts: { query: "?side=1" },
    settle: async (page) => {
      await page.locator(".side-row", { hasText: "Calculator" }).hover();
      await expect(page.locator(".side-card .card-line")).toHaveText("Do sums and convert units");
    },
  },
  {
    name: "teaching marks",
    surface: "teach",
    events: [
      {
        event: "teach_marks",
        data: {
          marks: [
            { kind: "arrow", rect: { x: 600, y: 400, w: 80, h: 32 }, text: "", n: 0 },
            { kind: "highlight", rect: { x: 600, y: 400, w: 80, h: 32 }, text: "", n: 0 },
            { kind: "note", rect: { x: 600, y: 400, w: 80, h: 32 }, text: "Press Send when the mail is ready", n: 0 },
            { kind: "steps", rect: { x: 300, y: 300, w: 80, h: 32 }, text: "", n: 1 },
            { kind: "steps", rect: { x: 300, y: 500, w: 80, h: 32 }, text: "", n: 2 },
          ],
          keep_clear: [],
        },
      },
    ],
  },
  {
    name: "home, with changes to check",
    surface: "home",
    events: [HOME_ASSISTANT, { event: "home_jobs", data: { jobs: [] } }],
    opts: {
      replies: {
        home_thread_load: { ok: { json: JSON.stringify(HOME_THREAD), damaged: false } },
        review_open: { ok: HOME_REVIEW },
      },
    },
    settle: (page) => expect(page.getByRole("region", { name: "Changes from Downloads tidy-up" })).toBeVisible(),
  },
  {
    name: "what rings",
    surface: "ringing",
    events: [
      {
        event: "ringing",
        data: {
          rings: [
            { id: 1, kind: "alarm", time: "13:45", label: "Alarm", name: "Call the bank" },
            { id: 2, kind: "timer", time: "13:44", label: "10 minute timer", name: null },
          ],
          missed: [{ id: 3, text: "You missed the 8:30 alarm." }],
        },
      },
    ],
    settle: async (page) => {
      await expect(page.locator(".btn[aria-disabled]")).toHaveCount(0);
    },
  },
];

/** The lock screen: pikko-lock tells it high contrast and less motion as the shell tells its
 * surfaces. Its text scale is WebKit's, not the page's, so only those two are checked here. */
const LOCK_VIEW: Event = {
  event: "lock_view",
  data: {
    time: "10:42",
    date: "Friday 27 November",
    cards: [{ kind: "updates", text: "3 updates installed. Nothing needs a restart." }],
    held: "2 notifications are waiting.",
  },
};
const LOCK_FIXTURES: Fixture[] = [
  { name: "lock screen, with cards", surface: "lock", events: [LOCK_VIEW] },
  {
    name: "lock screen, wrong password",
    surface: "lock",
    events: [LOCK_VIEW, { event: "lock_auth", data: { state: { kind: "wrong", attempts: 1 } } }, { event: "lock_caps", data: { on: true } }],
  },
  {
    name: "lock screen, an alarm rings",
    surface: "lock",
    events: [
      LOCK_VIEW,
      { event: "ringing", data: { rings: [{ id: 3, kind: "alarm", time: "7:00", label: "Alarm", name: null }], missed: [] } },
    ],
    settle: (page) => expect(page.locator('[data-part="ring"] button[aria-disabled]')).toHaveCount(0),
  },
  {
    name: "lock screen, a missed alarm",
    surface: "lock",
    events: [LOCK_VIEW, { event: "ringing", data: { rings: [], missed: [{ id: 9, text: "You missed the 8:30 alarm." }] } }],
    settle: (page) => expect(page.locator('[data-part="missed"] button[aria-disabled]')).toHaveCount(0),
  },
];

async function open(page: Page, f: Fixture) {
  await mount(page, f.surface, f.events, f.opts);
  await f.settle?.(page);
}

const a11y = (high_contrast: boolean, reduce_motion: boolean, text_scale: number): Event => ({
  event: "a11y",
  data: { high_contrast, reduce_motion, text_scale },
});

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

async function made(page: Page, name: Call["call"]) {
  return (await calls(page)).filter((c) => c.call === name);
}

/** Presses Tab (at most `max` times) until `target` has the focus. */
async function tabTo(page: Page, target: Locator, max = 20) {
  for (let i = 0; i < max; i++) {
    if (await target.evaluate((el) => el === document.activeElement)) return;
    await page.keyboard.press("Tab");
  }
  await expect(target).toBeFocused();
}

/**
 * Text on the page that is too faint: every visible element with text of
 * its own (and every field with a value), its colour against the solid
 * colour behind it (translucent backgrounds laid over it), below `min`.
 * Text with no solid colour anywhere behind it fails too. Controls that
 * are unavailable (`disabled`, `aria-disabled`) are left out, as WCAG does.
 */
function faintText(page: Page, min: number) {
  return page.evaluate((min) => {
    type RGBA = [number, number, number, number];
    const parse = (c: string): RGBA | null => {
      const m = /rgba?\(([^)]+)\)/.exec(c);
      if (!m) return null;
      const p = m[1]!.split(/[ ,/]+/).filter(Boolean).map(Number);
      return [p[0]!, p[1]!, p[2]!, p.length > 3 ? p[3]! : 1];
    };
    const over = (top: RGBA, under: RGBA): RGBA => {
      const a = top[3];
      return [
        top[0] * a + under[0] * (1 - a),
        top[1] * a + under[1] * (1 - a),
        top[2] * a + under[2] * (1 - a),
        1,
      ];
    };
    const lum = (c: RGBA) => {
      const ch = (v: number) => {
        const s = v / 255;
        return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2]);
    };
    const ratio = (a: RGBA, b: RGBA) => {
      const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x) as [number, number];
      return (hi + 0.05) / (lo + 0.05);
    };
    /** The colour behind `el`: its own and its ancestors' backgrounds,
     * laid over the nearest solid one. */
    const behind = (el: Element): RGBA | null => {
      const layers: RGBA[] = [];
      for (let e: Element | null = el; e; e = e.parentElement) {
        const c = parse(getComputedStyle(e).backgroundColor);
        if (c && c[3] > 0) {
          layers.push(c);
          if (c[3] >= 1) {
            return layers.reduceRight<RGBA | null>((under, top) => (under ? over(top, under) : top), null);
          }
        }
      }
      return null;
    };
    const visible = (el: Element) => {
      const s = getComputedStyle(el);
      if (s.visibility !== "visible" || Number(s.opacity) === 0) return false;
      // Text for screen readers only (clipped to a pixel) isn't shown.
      const r = el.getBoundingClientRect();
      return r.width > 1 && r.height > 1 && !el.closest("[aria-hidden=true]");
    };
    const out: string[] = [];
    for (const el of Array.from(document.body.querySelectorAll("*"))) {
      const own = Array.from(el.childNodes).some((n) => n.nodeType === Node.TEXT_NODE && n.textContent!.trim() !== "");
      const field = (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) && el.value !== "";
      if (!(own || field) || !visible(el)) continue;
      if (el.closest("[disabled], [aria-disabled=true]")) continue;
      const fg = parse(getComputedStyle(el).color);
      const bg = behind(el);
      const what = `${el.tagName.toLowerCase()}${el.className ? `.${String(el.className).split(" ").join(".")}` : ""} "${(el.textContent ?? (el as HTMLInputElement).value).trim().slice(0, 30)}"`;
      if (!fg || !bg) {
        out.push(`${what}: no solid colour behind it`);
        continue;
      }
      const r = ratio(over(fg, bg), bg);
      if (r < min) out.push(`${what}: ${r.toFixed(2)}:1`);
    }
    return out;
  }, min);
}

/** Every element (and its ::before and ::after) whose transitions or
 * animations take time. */
function moving(page: Page) {
  return page.evaluate(() => {
    const out: string[] = [];
    const long = (v: string) => v.split(",").some((d) => Number.parseFloat(d) > 0);
    for (const el of Array.from(document.querySelectorAll("*"))) {
      for (const pseudo of [null, "::before", "::after"]) {
        const s = getComputedStyle(el, pseudo);
        if (long(s.transitionDuration) || (s.animationName !== "none" && long(s.animationDuration))) {
          out.push(`${el.tagName.toLowerCase()}.${String(el.className)}${pseudo ?? ""}`);
        }
      }
    }
    return out;
  });
}

/** The font size of every visible piece of text, in page order. The logo is a drawing, so its letters keep their size. */
function textSizes(page: Page) {
  return page.evaluate(() =>
    Array.from(document.body.querySelectorAll("*"))
      .filter(
        (el) =>
          Array.from(el.childNodes).some((n) => n.nodeType === Node.TEXT_NODE && n.textContent!.trim() !== "") &&
          el.getBoundingClientRect().width > 0 &&
          !el.closest(".logo-word"),
      )
      .map((el) => ({
        what: `${el.tagName.toLowerCase()} "${el.textContent!.trim().slice(0, 30)}"`,
        px: Number.parseFloat(getComputedStyle(el).fontSize),
      })),
  );
}

// --------------------------------------------------------- every surface

for (const f of FIXTURES) {
  test(`axe, plain and high contrast: ${f.name}`, async ({ page }) => {
    await open(page, f);
    expect(await serious(page)).toEqual([]);
    await emit(page, a11y(true, false, 1));
    expect(await serious(page)).toEqual([]);
  });

  test(`high contrast is at least 7:1: ${f.name}`, async ({ page }) => {
    await open(page, f);
    await emit(page, a11y(true, false, 1));
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await faintText(page, 7)).toEqual([]);
  });

  test(`reduced motion stops every transition: ${f.name}`, async ({ page }) => {
    await open(page, f);
    await emit(page, a11y(false, true, 1));
    await expect(page.locator("html")).toHaveAttribute("data-reduce-motion", "");
    expect(await moving(page)).toEqual([]);
  });

  test(`text scale grows every piece of text: ${f.name}`, async ({ page }) => {
    await open(page, f);
    await emit(page, a11y(false, false, 1));
    const before = await textSizes(page);
    expect(before.length).toBeGreaterThan(0);
    await emit(page, a11y(false, false, 1.5));
    await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe("24px");
    const after = await textSizes(page);
    const wrong = before
      .map((b, i) => ({ ...b, now: after[i]?.px ?? 0 }))
      .filter((b) => Math.abs(b.now - b.px * 1.5) > 0.05)
      .map((b) => `${b.what}: ${b.px}px -> ${b.now}px`);
    expect(wrong).toEqual([]);
  });
}

for (const f of LOCK_FIXTURES) {
  test(`axe, plain and high contrast: ${f.name}`, async ({ page }) => {
    await open(page, f);
    expect(await serious(page)).toEqual([]);
    await emit(page, a11y(true, false, 1));
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
  });

  test(`high contrast is at least 7:1: ${f.name}`, async ({ page }) => {
    await open(page, f);
    await emit(page, a11y(true, false, 1));
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await faintText(page, 7)).toEqual([]);
  });
}

test("the a11y event sets the page's switches, and takes them away again", async ({ page }) => {
  await mount(page, "dock", [DOCK, INDICATOR]);
  const html = page.locator("html");
  await emit(page, a11y(true, true, 2));
  await expect(html).toHaveAttribute("data-hc", "");
  await expect(html).toHaveAttribute("data-reduce-motion", "");
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe("32px");
  await emit(page, a11y(false, false, 1));
  await expect(html).not.toHaveAttribute("data-hc");
  await expect(html).not.toHaveAttribute("data-reduce-motion");
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe("16px");
  // Out of range (the host clamps it too): never below 0.5 or above 3.
  await emit(page, a11y(false, false, 40));
  await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe("48px");
});

// ------------------------------------------------- keyboard-only flows

test("keyboard only: the menu bar's menu, and focus back after Esc", async ({ page }) => {
  await mount(page, "menubar", [BAR, INDICATOR], {
    replies: { shell_open: { ok: { name: "Plutos OS preview on Ubuntu 26.04 LTS", version: "0.1.0" } } },
  });
  const mark = page.getByRole("button", { name: "Plutos menu" });
  await emit(page, { event: "keyboard_focus" });
  await expect(mark).toBeFocused();
  await page.keyboard.press("Enter");
  const menu = page.getByRole("menu", { name: "Plutos menu" });
  await expect(menu.getByRole("menuitem", { name: "About this computer" })).toBeFocused();
  await page.keyboard.press("Enter");
  const card = page.getByRole("dialog", { name: "About Plutos OS" });
  await expect(card).toBeVisible();
  // The bar holds the keyboard the host gave it (Super+M): Esc closes the
  // card and gives the keyboard back to the app it came from.
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(card).toBeHidden();
  expect(await made(page, "surface_release_keyboard")).toHaveLength(1);
  await expect(mark).not.toBeFocused();
  // Not held (Tab from the bar itself): Esc closes the card and the focus
  // is back on the Pikko menu.
  await page.keyboard.press("Tab");
  await expect(mark).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(card).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(card).toBeHidden();
  await expect(mark).toBeFocused();
  // Restart from the keyboard asks the host once.
  await clearCalls(page);
  await page.keyboard.press("ArrowDown");
  await expect(menu.getByRole("menuitem", { name: "About this computer" })).toBeFocused();
  // Settings, App store, Force quit, Sleep, then Restart.
  for (let i = 0; i < 5; i++) await page.keyboard.press("ArrowDown");
  await expect(menu.getByRole("menuitem", { name: "Restart" })).toBeFocused();
  await page.keyboard.press("Enter");
  expect(await made(page, "power_request")).toEqual([{ call: "power_request", args: { action: "restart" } }]);
});

test("keyboard only: the dock's ask, its approval, and focus back after Esc", async ({ page }) => {
  await mount(page, "dock", [DOCK, INDICATOR]);
  const ask = page.getByRole("textbox", { name: "Ask the computer" });
  await emit(page, { event: "ask_bar_focus", data: { placeholder: "Ask your computer anything" } });
  await expect(ask).toBeFocused();
  await page.keyboard.type("free up space");
  await page.keyboard.press("Enter");
  expect(await made(page, "agent_ask")).toEqual([{ call: "agent_ask", args: { text: "free up space" } }]);
  await emit(page, APPROVAL);
  const card = page.locator('[data-part="card"]');
  await expect(card).toHaveAttribute("data-armed", "true");
  const approve = page.getByRole("button", { name: "Free up 22 GB" });
  await tabTo(page, approve);
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect.poll(() => made(page, "agent_approve")).toEqual([{ call: "agent_approve", args: { id: ID } }]);
  await emit(page, DONE);
  await expect(card).toContainText("Done. 22 GB is free.");
  await tabTo(page, card.getByRole("button", { name: "Undo" }));
  // The dock holds the keyboard the host gave it (Super): Esc closes the
  // card and gives the keyboard back to the app it came from.
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  expect(await made(page, "surface_release_keyboard")).toHaveLength(1);
  // Not held (the card reached by Tab): Esc closes it and the focus is
  // back in the ask bar.
  await emit(page, { event: "keyboard_released" });
  await emit(page, DONE);
  await expect(card).toHaveAttribute("data-armed", "true");
  await ask.focus();
  await tabTo(page, card.getByRole("button", { name: "Undo" }));
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  await expect(ask).toBeFocused();
});

test("keyboard only: the control centre's slider, and Esc closes", async ({ page }) => {
  await mount(page, "control", [CONTROL], { replies: { net_wifi_list: { ok: WIFI }, agent_tiers: { ok: TIERS } } });
  const sound = page.getByRole("slider", { name: "Sound" });
  await tabTo(page, sound);
  await clearCalls(page);
  await page.keyboard.press("ArrowRight");
  await expect(sound).toHaveAttribute("aria-valuenow", "45");
  await expect(sound).toHaveAttribute("aria-valuetext", "45%");
  await expect.poll(async () => (await made(page, "sound_set_volume")).at(-1)).toEqual({
    call: "sound_set_volume",
    args: { percent: 45 },
  });
  await page.keyboard.press("Escape");
  expect(await made(page, "surface_close")).toEqual([{ call: "surface_close" }]);
});

test("keyboard only: a banner's action", async ({ page }) => {
  await mount(page, "banners", [{ event: "banners", data: [MAIL, FILES] }]);
  await tabTo(page, page.getByRole("button", { name: "Archive" }));
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => made(page, "notify_action")).toEqual([
    { call: "notify_action", args: { id: 4, action: "archive" } },
  ]);
});

test("keyboard only: the command bar opens a result, and focus back after Esc", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  const field = page.getByRole("combobox", { name: "Search" });
  await expect(field).toBeFocused();
  await page.keyboard.type("te");
  await emit(page, results(GROUPS, 3));
  await expect(page.getByRole("option")).toHaveCount(3);
  await page.keyboard.press("ArrowDown");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => made(page, "search_open")).toEqual([{ call: "search_open", args: { token: "t-edit" } }]);
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("menu", { name: "Actions" }).getByRole("menuitem").first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(field).toBeFocused();
  await clearCalls(page);
  await page.keyboard.press("Escape");
  await expect.poll(() => made(page, "surface_close")).toEqual([{ call: "surface_close" }]);
});

// The still-open list takes the keyboard only when the question was
// answered from the keyboard (the host's rule, Task 29); this is that
// path: the question, then the list, keys only.
test("keyboard only: the power dialog, question then the apps still open", async ({ page }) => {
  await mount(page, "dialog", [{ event: "power", data: ASK_SHUT_DOWN }], { query: "?kind=power" });
  const dialog = page.getByRole("alertdialog");
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(dialog.getByRole("button", { name: "Shut down", exact: true })).toBeFocused();
  await armed(page);
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await made(page, "power_confirm")).toEqual([{ call: "power_confirm" }]);
  // Ten seconds on, the list: Cancel has the focus again.
  await emit(page, { event: "power", data: STILL_OPEN });
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(dialog.getByRole("button", { name: "Shut down anyway" })).toBeFocused();
  await armed(page);
  await clearCalls(page);
  await page.keyboard.press("Enter");
  expect(await made(page, "power_confirm")).toEqual([{ call: "power_confirm" }]);
});

// Fix round 1: what a screen reader is told stays the ARIA pattern's.
test("screen readers hear a combo box, menu buttons and the history's name", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  const field = page.getByRole("combobox", { name: "Search" });
  await expect(field).toBeFocused();
  await expect(field).toHaveAttribute("aria-expanded", "false");
  await page.keyboard.type("te");
  await emit(page, results(GROUPS, 3));
  await expect(field).toHaveAttribute("aria-expanded", "true");
  await expect(field).toHaveAttribute("aria-controls", "results");
  const active = await field.getAttribute("aria-activedescendant");
  expect(active).toBeTruthy();
  await expect(page.locator(`#${active}`)).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("button", { name: /^Actions/ })).toHaveAttribute("aria-haspopup", "menu");

  await mount(page, "menubar", [BAR, INDICATOR]);
  await expect(page.getByRole("button", { name: "Plutos menu" })).toHaveAttribute("aria-haspopup", "menu");

  // The history says what it is as it opens: its heading has the focus.
  await mount(page, "history", [{ event: "history", data: HISTORY }]);
  await expect(page.getByRole("heading", { name: "Notifications" })).toBeFocused();
});

// ---------------------------------------------------------- an app's page

const CLOCK = {
  alarms: {},
  "a new alarm": { item: "file.new_alarm" },
  "a new timer": { item: "file.new_timer" },
  stopwatch: { item: "view.stopwatch" },
  "world clock": { item: "view.world" },
  "no ringer": { view: { ringer: "gone", warn: true, sentence: "Alarms aren't working right now." } },
  // Marked on the chosen fill, where the quiet colour is too faint.
  "a new alarm that is off": { off: true },
} as const;

for (const [name, shown] of Object.entries(CLOCK)) {
  // An app's page is sent no a11y event: it reads the system's settings itself.
  test(`Clock, ${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await mountApp(page, "clock", { clock: clockWith("view" in shown ? shown.view : {}) });
    if ("item" in shown) await emitApp(page, { event: "menu", data: { item: shown.item } });
    if (name === "alarms") {
      // With one that was just added.
      await page.getByPlaceholder("Wake me at 8 tomorrow").fill("Wake me at 8 tomorrow");
      await page.keyboard.press("Enter");
      await expect(page.locator(".added")).toBeVisible();
    }
    if ("off" in shown) {
      await page.getByRole("button", { name: "New alarm", exact: true }).click();
      await page.getByRole("form").getByRole("switch").click();
      await page.getByRole("button", { name: "Save", exact: true }).click();
      await expect(page.locator(".added.off")).toBeVisible();
    }
    if (name === "world clock") {
      await page.getByRole("combobox").fill("L");
      await expect(page.getByRole("option")).toHaveCount(4);
    }
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
    await page.emulateMedia({ contrast: "no-preference" });
    await expect(page.locator("html")).not.toHaveAttribute("data-hc");
  });
}

// Files, a white window (board PvFiles): the drawing's list with a file
// chosen, the More menu, and the lines of zip files.
const FILES_APP = {
  "a folder as a list, a file chosen": showDocuments,
  "the More menu": async (page: Page) => {
    await showDocuments(page);
    await page.getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menu", { name: "More" })).toBeVisible();
  },
  "a zip chosen, a job and a result": showZipLines,
} as const;

for (const [name, show] of Object.entries(FILES_APP)) {
  test(`Files, ${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await mountApp(page, "files", { fs: filesView() });
    await expect(page.getByRole("option", { name: "Goa trip.zip," })).toBeVisible();
    await show(page);
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
    await page.emulateMedia({ contrast: "no-preference" });
    await expect(page.locator("html")).not.toHaveAttribute("data-hc");
  });
}

// Notes and the Viewer, white windows (boards PvNotes and PvViewer): a note
// chosen with its checklist and a summary, a recovery, the delete toast, and
// the Viewer's page of text with find and Show more open.
const A11Y_NOTES = [
  { id: "n-shop", body: "Shopping list\n- [ ] Milk\n- [x] Eggs\n- [ ] Bread", pinned: true, updated: 1_796_380_200 },
  { id: "n-trip", body: "Trip plan\nBook the train", pinned: false, updated: 1_796_376_600 },
];

const NOTES_APP = {
  "a note with its checklist and a summary": async (page: Page) => {
    await page.getByRole("button", { name: /^Shopping list/ }).click();
    await expect(page.getByRole("checkbox", { name: "Milk" })).toBeVisible();
    await page.getByRole("button", { name: "Note actions" }).click();
    await page.getByRole("menuitem", { name: "Summarise" }).click();
    await expect(page.getByRole("region", { name: "Summary" })).toBeVisible();
  },
  "a note's menu": async (page: Page) => {
    await page.getByRole("button", { name: /^Shopping list/ }).click();
    await page.getByRole("button", { name: "Note actions" }).click();
    await expect(page.getByRole("menu", { name: "Note actions" })).toBeVisible();
  },
  "a recovery and the earlier version": async (page: Page) => {
    await expect(page.getByRole("status", { name: "Recovery" })).toBeVisible();
    await page.getByRole("button", { name: "Trip plan (before recovery)" }).click();
    await expect(page.getByRole("textbox", { name: "Earlier version, read only" })).toBeVisible();
  },
  "a deleted note, with Undo": async (page: Page) => {
    await page.getByRole("button", { name: /^Trip plan/ }).first().click();
    await page.getByRole("button", { name: "Note actions" }).click();
    await page.getByRole("menuitem", { name: "Delete note" }).click();
    await expect(page.getByRole("status", { name: "Deleted" })).toBeVisible();
  },
} as const;

for (const [name, show] of Object.entries(NOTES_APP)) {
  test(`Notes, ${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    const recovery = name.startsWith("a recovery");
    await mountApp(page, "notes", {
      notes: recovery ? [{ ...A11Y_NOTES[1]!, backup: "Trip plan\nBook the bus" }, A11Y_NOTES[0]!] : A11Y_NOTES,
      recovered: recovery ? [{ id: "n-trip", earlier_title: "Trip plan", has_backup: true }] : [],
    });
    await show(page);
    await page.mouse.move(0, 0);
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
    await page.emulateMedia({ contrast: "no-preference" });
    await expect(page.locator("html")).not.toHaveAttribute("data-hc");
  });
}

const CALENDAR_APP = {
  "a month and a day's events": () => Promise.resolve(),
  "a week": async (page: Page) => {
    await page.getByRole("radio", { name: "Week" }).click();
    await expect(page.locator(".now")).toBeVisible();
  },
  "an event that repeats, and which to change": async (page: Page) => {
    await page.getByRole("listitem").last().getByRole("button").click();
    await page.getByRole("button", { name: "Change" }).click();
    await expect(page.getByRole("button", { name: "Only this one" })).toBeVisible();
  },
  "the form, choosing a day": async (page: Page) => {
    await page.getByRole("button", { name: "New event" }).click();
    await page.getByRole("textbox", { name: "Ends at" }).fill("teatime");
    await page.getByRole("button", { name: /^Starts on/ }).click();
    await expect(page.getByRole("alert").filter({ hasText: "That isn't a time." })).toBeVisible();
  },
  "a file shown, with Add": async (page: Page) => {
    await page.getByRole("button", { name: "Import…" }).click();
    await expect(page.getByRole("button", { name: "Add", exact: true })).toBeVisible();
  },
  "an import, with Undo": async (page: Page) => {
    await page.getByRole("button", { name: "Import…" }).click();
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await expect(page.getByRole("button", { name: "Undo" })).toBeVisible();
  },
} as const;

for (const [name, show] of Object.entries(CALENDAR_APP)) {
  test(`Calendar, ${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await mountApp(page, "calendar", { replies: CALENDAR });
    await page.setViewportSize({ width: 960, height: 640 });
    await expect(page.getByRole("grid")).toBeVisible();
    await show(page);
    await page.mouse.move(0, 0);
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
    await page.emulateMedia({ contrast: "no-preference" });
    await expect(page.locator("html")).not.toHaveAttribute("data-hc");
  });
}

// Contacts, a white window: nobody yet, a person, the form with its notice, and the duplicates.
const A11Y_PERSON = {
  id: "ana",
  first: "Ana",
  last: "Pires",
  shown: "",
  company: "Rua Bakery",
  title: "Baker",
  phones: [{ at: 0, kind: "mobile", label: "", value: "555 0101" }],
  emails: [{ at: 0, kind: "work", label: "", value: "ana@example.com" }],
  links: [],
  addresses: [{ at: 0, kind: "home", label: "", street: "1 Rua Nova", city: "Porto", region: "", postcode: "4000", country: "" }],
  birthday: { day: 2, month: 4, year: "1990" },
  note: "Likes rye",
};
const A11Y_PEOPLE = [
  { id: "ana", name: "Ana Pires", line: "555 0101" },
  { id: "a2", name: "A. Pires", line: "555 0101" },
];

const CONTACTS_APP = {
  "nobody yet": async (page: Page) => {
    await page.getByRole("button", { name: "Import…" }).click();
    await expect(page.getByRole("alert")).toBeVisible();
  },
  "a person": async (page: Page) => {
    await page.getByRole("button", { name: /^Ana Pires/ }).click();
    await page.getByRole("button", { name: "Export all…" }).click();
    await expect(page.getByRole("button", { name: "Undo" })).toBeVisible();
  },
  "the form": async (page: Page) => {
    await page.getByRole("button", { name: /^Ana Pires/ }).click();
    await page.getByRole("button", { name: "Edit" }).click();
    await page.getByRole("textbox", { name: "Company" }).fill("");
    await page.getByRole("button", { name: /^A. Pires/ }).click();
    await expect(page.getByRole("alert")).toBeVisible();
  },
  "a file's people": async (page: Page) => {
    await page.getByRole("button", { name: "Import…" }).click();
    await expect(page.getByRole("heading", { name: "Add 2 people?" })).toBeVisible();
  },
  "the duplicates": async (page: Page) => {
    await page.getByRole("button", { name: "Find duplicates (1)" }).click();
    await expect(page.getByRole("group", { name: "The same phone number" })).toBeVisible();
  },
} as const;

for (const [name, show] of Object.entries(CONTACTS_APP)) {
  test(`Contacts, ${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    const people = name === "nobody yet" ? [] : A11Y_PEOPLE;
    await mountApp(page, "contacts", {
      replies: {
        contacts_list: { people, total: people.length, same: people.length / 2, draft: null },
        contacts_get: { id: "ana", name: "Ana Pires", person: A11Y_PERSON },
        contacts_import:
          name === "a file's people"
            ? {
                id: "file-1",
                from: "team.vcf",
                message: "1 person is here already.",
                adds: 2,
                people: [
                  { name: "Ana Pires", line: "555 0199", known: true },
                  { name: "Dee", line: "555 0104", known: false },
                ],
                more: 0,
                one: null,
              }
            : { err: "There are no people in that file." },
        contacts_export: { message: "2 people were exported to Contacts.vcf.", undo: true, show: null },
        contacts_duplicates: [{ because: "The same phone number", people }],
      },
    });
    await page.setViewportSize({ width: 960, height: 640 });
    await show(page);
    await page.mouse.move(0, 0);
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
    await page.emulateMedia({ contrast: "no-preference" });
    await expect(page.locator("html")).not.toHaveAttribute("data-hc");
  });
}

// Photos and Music, white windows (boards PvPhotos and PvMusic).
const LOOKED_AT = {
  "Photos, the library": async (page: Page) => {
    await openPhotos(page);
    await expect(page.getByRole("heading", { name: "December 2026" })).toBeVisible();
  },
  "Music, the mixes and the More menu": async (page: Page) => {
    await openMusic(page);
    await page.getByRole("button", { name: "More", exact: true }).click();
    await expect(page.getByRole("menuitem")).toBeVisible();
  },
  "Music, a song playing": async (page: Page) => {
    await openMusic(page);
    await page.getByRole("tab", { name: "Now playing" }).click();
    await expect(page.getByRole("button", { name: "Pause" })).toBeVisible();
  },
} as const;

for (const [name, show] of Object.entries(LOOKED_AT)) {
  test(`${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await show(page);
    await page.mouse.move(0, 0);
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
  });
}

test("Viewer, a page of text with find and Show more: axe, high contrast, no motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const text = "Oven guide\n\nHeat the oven for 40 minutes before the first tray.\n\nLet the oven cool before you clean it.";
  await mountApp(page, "viewer", {
    replies: {
      viewer_info: { name: "Oven guide.txt", encoding: "UTF-8", binary: false, size: text.length },
      viewer_text: { text, next: 2 * 1024 * 1024, lossy: true },
    },
  });
  await expect(page.getByRole("region", { name: "File text" })).toContainText("Let the oven cool");
  await page.keyboard.press("Control+f");
  await page.getByLabel("Find in this page").fill("oven");
  await expect(page.getByRole("status").filter({ hasText: /^1 of 3$/ })).toBeVisible();
  expect(await serious(page)).toEqual([]);
  expect(await faintText(page, 4.5)).toEqual([]);
  expect(await moving(page)).toEqual([]);
  await page.emulateMedia({ contrast: "more" });
  await expect(page.locator("html")).toHaveAttribute("data-hc", "");
  expect(await serious(page)).toEqual([]);
  expect(await faintText(page, 7)).toEqual([]);
  await page.emulateMedia({ contrast: "no-preference" });
  await expect(page.locator("html")).not.toHaveAttribute("data-hc");
});

test("Text editor, a text with find, a notice and a question: axe, high contrast, larger text, no motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const file = { name: "Oven guide.txt", saved: true, encoding: "windows-1252", lines: "windows", mixed: true, lossy: false };
  await mountApp(page, "editor", {
    replies: {
      editor_open: { file, text: "Oven guide\n\nHeat the oven for 40 minutes.", unsaved: true, kept: true, problem: null },
      editor_find: { count: 2, at: [0, 4, 21, 25] },
      editor_save: { kind: "encoding", encoding: "windows-1252" },
    },
  });
  await page.setViewportSize({ width: 960, height: 640 });
  await expect(page.getByRole("textbox", { name: "Text", exact: true })).toBeFocused();
  await page.keyboard.press("Control+h");
  await page.getByRole("textbox", { name: "Find" }).fill("oven");
  await expect(page.getByRole("status").filter({ hasText: /^1 of 2$/ })).toBeVisible();
  const check = async (least: number) => {
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, least)).toEqual([]);
    expect(await moving(page)).toEqual([]);
  };
  const ask = page.getByRole("alertdialog");
  await check(4.5);
  await page.keyboard.press("Control+s");
  await expect(ask).toBeVisible();
  await check(4.5);
  await page.emulateMedia({ contrast: "more" });
  await expect(page.locator("html")).toHaveAttribute("data-hc", "");
  await check(7);
  await page.keyboard.press("Escape");
  await expect(ask).toHaveCount(0);
  await check(7);
  await page.evaluate(() => document.documentElement.style.setProperty("--text-scale", "1.5"));
  await check(7);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeInViewport();
  await expect(page.getByRole("textbox", { name: "Text", exact: true })).toBeInViewport();
});

const FILM = {
  status: "paused",
  name: "Goa trip.mkv",
  at: 750_000,
  length: 3_600_000,
  can_seek: true,
  volume: 60,
  muted: false,
  speed: 100,
  full_screen: false,
  subtitles: ["English", "German"],
  track: 0,
  resumed: 720_000,
  words: { title: "There is no sound", detail: "It is in AAC, and Plutos doesn't come with that." },
};
const NO_FILM = { ...FILM, name: "", at: 0, length: null, can_seek: false, subtitles: [], track: null, resumed: null };

const VIDEO_APP = {
  "a film with everything it can say": FILM,
  "nothing to play": { ...NO_FILM, status: "empty", words: null },
  "a film it can't play": {
    ...NO_FILM,
    status: "failed",
    name: "Goa trip.mp4",
    words: { title: "This video can't play here", detail: "Its picture is in H.264. Plutos doesn't come with it." },
  },
} as const;

for (const [name, view] of Object.entries(VIDEO_APP)) {
  test(`Video player, ${name}: axe, high contrast, no motion`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await mountApp(page, "video", { replies: { video_state: view } });
    await expect(page.getByRole("main")).toBeVisible();
    if (view.status === "paused") {
      await setReply(page, "video_subtitles", { err: "I can't read those subtitles. Choose others, or play without them." });
      await page.getByRole("combobox", { name: "Subtitles" }).selectOption("German");
      await expect(page.getByRole("alert")).toBeVisible();
    }
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 4.5)).toEqual([]);
    expect(await moving(page)).toEqual([]);
    await page.emulateMedia({ contrast: "more" });
    await expect(page.locator("html")).toHaveAttribute("data-hc", "");
    expect(await serious(page)).toEqual([]);
    expect(await faintText(page, 7)).toEqual([]);
    await page.emulateMedia({ contrast: "no-preference" });
    await expect(page.locator("html")).not.toHaveAttribute("data-hc");
  });
}
