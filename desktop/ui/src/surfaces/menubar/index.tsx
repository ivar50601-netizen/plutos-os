// The menu bar, one per screen: the Pikko menu, the app in front and its
// menus; at the right (a Mac's order) the AI indicator, keyboard layout,
// network, battery, Ask (a magnifier), the control centre and the clock. The host sends its state (`menu_bar`, `indicator`, `a11y`,
// `present` events) once this page says it is ready; names of apps,
// windows and networks are outside text and go into the page as text nodes
// only. While two screens extend the desktop the Pikko menu has "Present"
// (this screen, or the other one from the main display's bar), which turns
// into "Stop presenting". With more than one keyboard layout set, a short
// name (EN, TA, AR) shows the one typing now and opens a list to pick from
// (`keyboard_layout` events; Alt+Shift switches in the compositor).
//
// The Pikko menu is a Mac's apple menu: About this computer; Settings… (Ctrl ,)
// and App store (apps the host starts); Force quit an app… (Ctrl Alt Esc: a
// dialog of the running apps, one confirmation, then the host stops that
// app's units); Sleep, Restart…, Shut down…; Lock screen (Super L) and Log
// out {name}… (an ellipsis: a question follows). The keys shown are the ones
// labwc's rc.xml binds; Ctrl Alt Esc has the host give the bar the keyboard
// and send `force_quit_open`.
//
// The surface is 32 px tall. While the menu or the About card is open it
// asks the host for room below the bar and takes clicks only on the bar and
// the popup; when they close it gives the room and the clicks back.
//
// Super+M has the host give the bar the keyboard outright (`keyboard_focus`):
// it goes on the Pikko menu. Until it is given back (`surface_release_keyboard`:
// Esc, a click anywhere outside the bar, or choosing something that opens
// elsewhere; or the host takes it back itself: `keyboard_released`), the
// surface covers the screen with a clear layer that takes that click, as the
// dock does: windows can't take the keyboard while the bar holds it.
import { render } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import "./menubar.css";
import { call, on, startShellProvider } from "../../lib/bridge";
import type { Event } from "../../gen/Event";
import type { IndicatorView } from "../../gen/IndicatorView";
import type { KeyboardLayoutView } from "../../gen/KeyboardLayoutView";
import type { PapReadingView } from "../../gen/PapReadingView";
import type { Rect } from "../../gen/Rect";
import type { ShellTarget } from "../../gen/ShellTarget";
import { INDICATOR_OFF, Indicator } from "@plutos/app/components/Indicator";
import { BatteryIcon, Icon, WifiIcon } from "@plutos/app/components/Icon";
import { Logo } from "@plutos/app/components/Logo";
import { Menu } from "@plutos/app/components/Menu";
import { MenuButton } from "@plutos/app/components/MenuButton";
import type { MenuGroup } from "../../gen/MenuGroup";
import type { MenuItem } from "../../gen/MenuItem";
import { AppMenuList } from "./AppMenuList";
import { ForceQuit, type QuitApp } from "./ForceQuit";
import { BackgroundItems } from "./BackgroundItems";
import { usePresence } from "../../lib/presence";

type BarState = Extract<Event, { event: "menu_bar" }>["data"];
type Popup =
  | { kind: "menu"; start: "first" | "last" }
  /** One of the front app's menus (`index` into its groups), dropped from
   * its name in the bar, at `left` px. */
  | { kind: "appmenu"; index: number; start: "first" | "last"; left: number }
  | { kind: "about"; name: string; version: string }
  /** Force quit an app…: the apps open now. */
  | { kind: "forcequit"; apps: QuitApp[]; pick: string | null; opened: number }
  /** The keyboard layout picker. */
  | { kind: "layouts" }
  /** Which apps are using the camera or the microphone. */
  | { kind: "privacy"; which: Capture }
  /** The looking dot's card: the apps Plutos reads, each with "Stop reading". */
  | { kind: "reading" }
  /** Agent mode: the jobs item's menu ("Stop all jobs"). */
  | { kind: "jobs" }
  /** The host's refusal, in its own plain words. */
  | { kind: "notice"; text: string };

/** What a privacy dot is about. */
type Capture = "camera" | "microphone";
const CAPTURES: readonly Capture[] = ["camera", "microphone"];
const CAPTURE_NAME: Record<Capture, string> = { camera: "Camera", microphone: "Microphone" };
const NO_PRIVACY: Record<Capture, string[]> = { camera: [], microphone: [] };

/** `apps` as the assistant may hear them: an app on the never-show list
 * (`hidden`) is "an app" (once), never its name. */
function unnamed(apps: string[], hidden: string[]): string[] {
  const out: string[] = [];
  for (const a of apps) {
    const n = hidden.includes(a) ? "an app" : a;
    if (n !== "an app" || !out.includes(n)) out.push(n);
  }
  return out;
}

const BAR_HEIGHT = 32;
/** Tapping Super (labwc's rc.xml) gives the keyboard to the ask bar. */
const ASK_LABEL = "Ask Plutos (Super)";
/** The most room asked for while holding the keyboard (the host limits it
 * to the screen). */
const ALL_THE_ROOM = 4096;
/** How long a refusal stays on screen. */
const NOTICE_MS = 5000;
const MENU_ID = "pikko-menu";
/** The Pikko menu's bound shortcuts (labwc's rc.xml): Super+L locks, Ctrl+,
 * opens Settings and Ctrl+Alt+Esc opens Force quit. */
const LOCK_KEYS = { hint: "Super L", keys: "Meta+L" };
const SETTINGS_KEYS = { hint: "Ctrl ,", keys: "Control+Comma" };
const FORCE_QUIT_KEYS = { hint: "Ctrl Alt Esc", keys: "Control+Alt+Escape" };
const LAYOUT_MENU_ID = "pikko-layout-menu";
const JOBS_MENU_ID = "pikko-jobs-menu";

/** No layouts known (or only one): the bar shows no indicator. */
const NO_LAYOUTS: KeyboardLayoutView = { names: [], labels: [], current: 0 };

/** The front app's published menus (none: the bar shows its name only). */
interface AppMenus {
  appId: string;
  groups: MenuGroup[];
}
const NO_MENUS: AppMenus = { appId: "", groups: [] };

const EMPTY: BarState = {
  front_app: null,
  front_detail: null,
  clock: "",
  wifi: null,
  network: "offline",
  battery: null,
  looking: false,
};

/** The glass behind the bar: this screen's blurred wallpaper slice, at the
 * host's latest `glass` version (a new version is a new picture). */
function glassUrl(version: number): string | null {
  const output = new URLSearchParams(location.search).get("output");
  if (!output || !/^[A-Za-z0-9_-]{1,64}$/.test(output)) return null;
  const url = `../glass/${output}/menubar.png`;
  return version > 0 ? `${url}?v=${version}` : url;
}

/** What a call came back with: its value, or the host's refusal in words. */
type Outcome = { ok: unknown } | { err: string };

function settle(p: Promise<unknown>): Promise<Outcome> {
  return p.then(
    (ok) => ({ ok }),
    (e: unknown) => ({ err: e instanceof Error ? e.message : String(e) }),
  );
}

function MenuBar() {
  const [bar, setBar] = useState<BarState>(EMPTY);
  const [indicator, setIndicator] = useState<IndicatorView>(INDICATOR_OFF);
  /** Standing jobs: how many run, how many wait for the person. */
  const [jobs, setJobs] = useState<{ running: number; waiting: number; stoppable?: boolean }>({ running: 0, waiting: 0 });
  /** The home's questions waiting while windows cover it (0: no mark). */
  const [questions, setQuestions] = useState(0);
  const [popup, setPopup] = useState<Popup | null>(null);
  // The Pikko menu, the app menus, the keyboard layout picker and the About
  // card leave with an exit: they stay drawn (as `leaving`) for its length
  // after `popup` goes null.
  const exits =
    popup?.kind === "menu" || popup?.kind === "appmenu" || popup?.kind === "layouts" || popup?.kind === "about" || popup?.kind === "jobs";
  const presence = usePresence(exits);
  const kept = useRef<Popup | null>(null);
  if (exits) kept.current = popup;
  const leavingPopup = popup === null && presence.leaving ? kept.current : null;
  const shown = popup ?? leavingPopup;
  const [appMenus, setAppMenus] = useState<AppMenus>(NO_MENUS);
  const groupRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const [glassVersion, setGlassVersion] = useState(0);
  const [present, setPresent] = useState({ available: false, on: false });
  /** The apps using the camera and the microphone now (the host reads PipeWire). */
  const [privacy, setPrivacy] = useState(NO_PRIVACY);
  /** The capture apps on the never-show list. */
  const [privacyHidden, setPrivacyHidden] = useState<string[]>([]);
  /** The phones connected through the phone link now (names; none, no dot). */
  const [phones, setPhones] = useState<string[]>([]);
  /** The apps being read now (the looking dot's card): those the compositor
   * says are read, and what else Plutos's screen session reads; whether
   * there are more than it names, and whether a job reads them. */
  const [reading, setReading] = useState<PapReadingView[]>([]);
  const [readingMore, setReadingMore] = useState(false);
  const [readingJob, setReadingJob] = useState(false);
  const [layouts, setLayouts] = useState<KeyboardLayoutView>(NO_LAYOUTS);
  /** The host's Switch user item (null: hidden, fewer than two people). */
  const [switchLabel, setSwitchLabel] = useState<string | null>(null);
  /** The person's name for "Log out {name}…" (null: not known). */
  const [userName, setUserName] = useState<string | null>(null);
  const markRef = useRef<HTMLButtonElement>(null);
  const layoutRef = useRef<HTMLButtonElement>(null);
  const jobsRef = useRef<HTMLButtonElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const grown = useRef(false);
  /** The host gave the bar the keyboard; it must be given back. */
  const [engaged, setEngaged] = useState(false);
  const engagedRef = useRef(false);
  engagedRef.current = engaged;
  const [viewHeight, setViewHeight] = useState(window.innerHeight);

  useEffect(() => {
    const offs = [
      on("menu_bar", setBar),
      on("indicator", (d) => setIndicator(d.state)),
      on("jobs_running", (d) => setJobs(d)),
      on("home_questions", (d) => setQuestions(d.waiting)),
      on("app_menu", (d) => setAppMenus({ appId: d.app_id, groups: d.groups })),
      on("glass", (d) => setGlassVersion(d.version)),
      on("present", setPresent),
      on("keyboard_layout", setLayouts),
      on("phone", (d) => setPhones(d.names)),
      on("pap_reading", (d) => {
        setReading(d.apps);
        setReadingMore(d.more === true);
        setReadingJob(d.job === true);
      }),
      on("privacy", (d) => {
        setPrivacy({ camera: d.camera, microphone: d.microphone });
        setPrivacyHidden(d.never_show ?? []);
      }),
      on("keyboard_focus", () => {
        engagedRef.current = true;
        setEngaged(true);
        markRef.current?.focus();
      }),
      // Ctrl+Alt+Esc: the host has given the bar the keyboard (above), and the
      // Force quit dialog opens, as if chosen from the menu.
      on("force_quit_open", (d) => void forceQuitRef.current(d.id)),
      // The host took the keyboard back (Esc, seen there first; Super+M
      // again): an open menu goes too, so the Esc that follows finds
      // nothing to close and focus stays off the bar.
      on("keyboard_released", () => {
        if (engagedRef.current) setPopup(null);
        letGo();
      }),
    ];
    call({ call: "surface_ready" }).catch(() => undefined);
    return () => offs.forEach((off) => off());
  }, []);

  // A menu that is open when the app in front changes, or when its menus
  // change under it, closes (the page never keeps an item the app has taken
  // back).
  useLayoutEffect(() => {
    setPopup((p) => (p?.kind === "appmenu" ? null : p));
    if (engagedRef.current && appMenus.groups.length === 0) markRef.current?.focus();
  }, [appMenus]);

  // Any change away from the menu ends what the menu started (About).
  const menuToken = useRef(0);
  useLayoutEffect(() => {
    if (popup?.kind !== "menu") menuToken.current++;
  }, [popup]);

  // The window grows while the bar holds the keyboard: every click, all
  // the way down.
  useEffect(() => {
    const resized = () => setViewHeight(window.innerHeight);
    window.addEventListener("resize", resized);
    return () => window.removeEventListener("resize", resized);
  }, []);

  // Room and clicks for the popup while it is open; the bar alone after.
  // While the bar holds the keyboard: the whole screen.
  useLayoutEffect(() => {
    const barRect: Rect = { x: 0, y: 0, width: window.innerWidth, height: BAR_HEIGHT };
    const el = popupRef.current;
    if (engaged) {
      grown.current = true;
      void call({ call: "surface_request_height", args: { px: ALL_THE_ROOM } }).catch(() => undefined);
      void call({
        call: "surface_set_input_rects",
        args: { rects: [{ x: 0, y: 0, width: window.innerWidth, height: viewHeight }] },
      }).catch(() => undefined);
    } else if (popup && el) {
      const r = el.getBoundingClientRect();
      const popupRect: Rect = {
        x: Math.floor(r.left),
        y: Math.floor(r.top),
        width: Math.ceil(r.width),
        height: Math.ceil(r.height),
      };
      grown.current = true;
      void call({ call: "surface_request_height", args: { px: Math.ceil(r.bottom) + 16 } }).catch(() => undefined);
      void call({ call: "surface_set_input_rects", args: { rects: [barRect, popupRect] } }).catch(() => undefined);
    } else if (leavingPopup && el) {
      // Leaving: the clicks go back to the bar now, the room stays until the
      // exit has played.
      void call({ call: "surface_set_input_rects", args: { rects: [barRect] } }).catch(() => undefined);
    } else if (grown.current) {
      grown.current = false;
      void call({ call: "surface_set_input_rects", args: { rects: [barRect] } }).catch(() => undefined);
      void call({ call: "surface_request_height", args: { px: BAR_HEIGHT } }).catch(() => undefined);
    }
  }, [popup, engaged, viewHeight, leavingPopup !== null]);

  // The jobs menu goes with the jobs.
  useEffect(() => {
    if (popup?.kind === "jobs" && (jobs.stoppable !== true || jobs.running + jobs.waiting === 0)) {
      setPopup(null);
      if (engagedRef.current) release();
    }
  }, [jobs, popup]);

  // A privacy card goes with its dot when that use stops.
  useEffect(() => {
    if (popup?.kind === "privacy" && privacy[popup.which].length === 0) {
      setPopup(null);
      if (engagedRef.current) release();
    }
  }, [privacy, popup]);

  // The looking dot's card goes when nothing is read any more.
  useEffect(() => {
    if (popup?.kind === "reading" && reading.length === 0) {
      setPopup(null);
      if (engagedRef.current) release();
    }
  }, [reading, popup]);

  // A click anywhere else on the bar, Escape, or the surface losing focus
  // closes it. Set up as soon as it is drawn, so no key slips past.
  useLayoutEffect(() => {
    if (!popup) return;
    const outside = (e: PointerEvent) => {
      const t = e.target as Node;
      // The app's menu names toggle their own menu (a click on the open one
      // closes it).
      const onName = t instanceof Element && t.closest(".appmenus") !== null;
      // A privacy dot (and the looking dot) toggles its own card, as the
      // app menus' names do.
      const onDot = t instanceof Element && t.closest(".privacy, .looking-button") !== null;
      if (!popupRef.current?.contains(t) && !markRef.current?.contains(t) && !layoutRef.current?.contains(t) && !jobsRef.current?.contains(t) && !onName && !onDot) {
        setPopup(null);
      }
    };
    const blur = () => setPopup(null);
    // Escape closes it wherever focus is (a click on a button may leave
    // focus on the page itself).
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setPopup(null);
        // Held by the host: Esc gives the keyboard back too. Else a notice
        // never took focus; the menu and the card give it back.
        if (engagedRef.current) release();
        else if (popup.kind !== "notice") markRef.current?.focus();
      }
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    window.addEventListener("blur", blur);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape);
      window.removeEventListener("blur", blur);
    };
  }, [popup]);

  // Esc gives back the keyboard the host gave, with or without a popup.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && engagedRef.current) {
        e.preventDefault();
        release();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  /** The page stops holding the keyboard (the host has it back). */
  function letGo() {
    if (!engagedRef.current) return;
    engagedRef.current = false;
    setEngaged(false);
    const a = document.activeElement;
    if (a instanceof HTMLElement) a.blur();
  }

  /** Gives the keyboard the host gave back. */
  function release() {
    if (!engagedRef.current) return;
    letGo();
    void call({ call: "surface_release_keyboard" }).catch(() => undefined);
  }

  const close = () => {
    setPopup(null);
    markRef.current?.focus();
  };

  // The menu closes itself on Esc (and Tab), which never reaches the
  // listeners above: while the bar holds the keyboard, Esc gives it back.
  const closeMenu = (key?: "Escape" | "Tab") => {
    if (engagedRef.current && key === "Escape") {
      setPopup(null);
      release();
    } else {
      close();
    }
  };

  // A refusal is shown, never swallowed; it goes by itself after a while.
  const noticeTimer = useRef<number | undefined>(undefined);
  const notice = (text: string) => {
    window.clearTimeout(noticeTimer.current);
    setPopup({ kind: "notice", text });
    noticeTimer.current = window.setTimeout(
      () => setPopup((p) => (p?.kind === "notice" ? null : p)),
      NOTICE_MS,
    );
  };

  const open = async (target: ShellTarget) => {
    // What opens takes the keyboard (About stays in the bar).
    if (target !== "about") release();
    const r = await settle(call({ call: "shell_open", args: { target } }));
    if ("err" in r) notice(r.err);
    return r;
  };

  // The menu stays until the reply is here, then turns into the card: the
  // surface never shrinks and grows again in between. A reply that comes
  // after the menu was dismissed (or replaced) is dropped.
  const about = async () => {
    const token = ++menuToken.current;
    const r = await open("about");
    if (token !== menuToken.current) return;
    const info = "ok" in r ? (r.ok as { name?: unknown; version?: unknown } | null) : null;
    if (typeof info?.name === "string" && typeof info.version === "string") {
      setPopup({ kind: "about", name: info.name, version: info.version });
    } else if ("ok" in r) {
      close();
    }
  };

  // Settings… and App store start those apps (the host starts them as the
  // dock does).
  const openApp = async (target: "settings" | "app_store") => {
    setPopup(null);
    await open(target);
  };

  // Force quit an app…: like About, the menu stays until the host's list is
  // here, then turns into the dialog (the surface never shrinks and grows
  // again in between).
  const forceQuit = async (pick: string | null = null) => {
    const token = ++menuToken.current;
    const r = await settle(call({ call: "power_force_quit_list" }));
    if (token !== menuToken.current) return;
    if ("err" in r) {
      setPopup(null);
      release();
      notice(r.err);
      return;
    }
    setPopup({ kind: "forcequit", apps: quitApps(r.ok), pick, opened: token });
  };

  const forceQuitRef = useRef(forceQuit);
  forceQuitRef.current = forceQuit;

  /** The host's force quit on app `id`; the dialog closes either way, a
   * refusal in words. */
  const forceQuitApp = async (id: string) => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "power_force_quit", args: { id } }));
    if ("err" in r) notice(r.err);
  };

  const lock = async () => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "power_request", args: { action: "lock" } }));
    if ("err" in r) notice(r.err);
  };

  const presentSet = async (on: boolean) => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "present_set", args: { on } }));
    if ("err" in r) notice(r.err);
  };

  // Log out, Restart and Shut down: the host asks apps to close first and
  // lists the ones still open; the page only names the action.
  const power = async (action: "log_out" | "restart" | "shut_down" | "switch_user" | "sleep") => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "power_request", args: { action } }));
    if ("err" in r) notice(r.err);
  };

  // The picker closes first; the host switches and tells every bar which
  // layout types now (`keyboard_layout`), so nothing is guessed here.
  const pickLayout = async (index: number) => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "keyboard_layout_set", args: { index } }));
    if ("err" in r) notice(r.err);
  };

  /** The looking dot's "Stop reading <App>": the host takes the app's
   * sight away for this job; the card follows the list it sends back. */
  const stopReading = async (app: PapReadingView) => {
    const r = await settle(call({ call: "shell_stop_reading", args: { app_id: app.app_id } }));
    if ("err" in r) notice(r.err);
  };

  // "Stop all jobs": the menu closes first; the host asks agentd, which
  // pauses every job, stops every run and undoes nothing. What it did is said
  // in words, and a refusal is shown, never swallowed.
  const stopJobs = async () => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "shell_stop_jobs" }));
    if ("err" in r) {
      notice(r.err);
      return;
    }
    const n = (r.ok as { jobs?: number } | null)?.jobs ?? 0;
    notice(`Stopped all ${n} ${n === 1 ? "job" : "jobs"}. Nothing was undone.`);
  };

  const onMarkKey = (e: KeyboardEvent) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      setPopup({ kind: "menu", start: e.key === "ArrowDown" ? "first" : "last" });
    } else if (e.key === "ArrowRight" && appMenus.groups.length > 0) {
      e.preventDefault();
      groupRefs.current[0]?.focus();
    }
  };

  /** Drops group `index` of the front app's menu from its name. */
  const openGroup = (index: number, start: "first" | "last") => {
    const el = groupRefs.current[index];
    if (!el) return;
    setPopup({ kind: "appmenu", index, start, left: Math.max(6, Math.floor(el.getBoundingClientRect().left)) });
  };

  /** Focus on a group's name in the bar, `by` places along (wrapping off
   * the ends onto the Pikko menu's mark at the left end). */
  const onGroupKey = (e: KeyboardEvent, index: number) => {
    const n = appMenus.groups.length;
    if (e.key === "ArrowRight") {
      e.preventDefault();
      groupRefs.current[(index + 1) % n]?.focus();
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      if (index === 0) markRef.current?.focus();
      else groupRefs.current[index - 1]?.focus();
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      openGroup(index, e.key === "ArrowDown" ? "first" : "last");
    }
  };

  /** An item of the app's menu was chosen: only its id goes to the host,
   * which hands it to the app that published the menu. The keyboard goes
   * back to the app's window either way. */
  const chooseItem = async (item: MenuItem) => {
    setPopup(null);
    release();
    const r = await settle(call({ call: "shell_app_menu_activate", args: { item: item.id } }));
    if ("err" in r) notice(r.err);
  };

  /** The open app menu closes; Esc while the host holds the keyboard gives
   * it back (focus returns to the app's window), else focus returns to the
   * name it dropped from. */
  const closeAppMenu = (key: "Escape" | "Tab") => {
    const index = popup?.kind === "appmenu" ? popup.index : 0;
    setPopup(null);
    if (engagedRef.current && key === "Escape") release();
    else groupRefs.current[index]?.focus();
  };

  /** Left or Right inside an open menu: the next one along, opened. */
  const sideGroup = (from: number, by: -1 | 1) => {
    const n = appMenus.groups.length;
    if (n === 0) return;
    const to = (((from + by) % n) + n) % n;
    openGroup(to, "first");
    groupRefs.current[to]?.focus();
  };

  const menuOpen = popup?.kind === "menu";

  // Asked each time the menu opens; the host decides whether the item shows
  // and what it says (Switch user, or Log out to switch).
  useEffect(() => {
    if (!menuOpen) return;
    let live = true;
    setSwitchLabel(null);
    void settle(call({ call: "power_switch_item" })).then((r) => {
      if (!live) return;
      const item = "ok" in r ? (r.ok as { label?: unknown } | null) : null;
      setSwitchLabel(typeof item?.label === "string" ? item.label : null);
    });
    return () => {
      live = false;
    };
  }, [menuOpen]);
  // The person's name for Log out, asked each time the menu opens too.
  useEffect(() => {
    if (!menuOpen) return;
    let live = true;
    setUserName(null);
    void settle(call({ call: "power_user_name" })).then((r) => {
      if (!live) return;
      const who = "ok" in r ? (r.ok as { name?: unknown } | null) : null;
      setUserName(typeof who?.name === "string" && who.name !== "" ? who.name : null);
    });
    return () => {
      live = false;
    };
  }, [menuOpen]);
  const layoutsOpen = popup?.kind === "layouts";
  const layoutNow = layouts.names[layouts.current] ?? "";
  const glass = glassUrl(glassVersion);
  const front = bar.front_app ?? "Desktop";
  const network = (() => {
    const panel = () => void open("control_centre");
    switch (bar.network) {
      case "cable":
        return (
          <MenuButton class="wired" aria-label="Connected by cable" onClick={panel}>
            <Icon name="cable" />
          </MenuButton>
        );
      case "wifi":
        // Wi-Fi with its access point named; else just connected.
        return bar.wifi ? (
          <MenuButton class="wifi" aria-label={`Wi-Fi: ${bar.wifi.ssid || "hidden network"}`} title={bar.wifi.ssid || undefined} onClick={panel}>
            <WifiIcon signal={bar.wifi.strength} />
          </MenuButton>
        ) : (
          <MenuButton class="wifi" aria-label="Connected" onClick={panel}>
            <WifiIcon signal="unknown" />
          </MenuButton>
        );
      case "portal":
        return (
          <MenuButton class="wifi" aria-label="Sign in to this network" title="Sign in to this network" onClick={panel}>
            <WifiIcon signal={bar.wifi?.strength ?? "unknown"} />
          </MenuButton>
        );
      case "limited":
        return (
          <MenuButton class="wifi" aria-label="Connected, no internet" title="Connected, no internet" onClick={panel}>
            <WifiIcon signal={bar.wifi?.strength ?? "unknown"} />
          </MenuButton>
        );
      case "other":
        return (
          <MenuButton class="linked" aria-label="Connected" onClick={panel}>
            <Icon name="link" />
          </MenuButton>
        );
      case "connecting": {
        const label = bar.wifi?.ssid ? `Connecting to ${bar.wifi.ssid}…` : "Connecting…";
        return (
          <MenuButton class="wifi connecting" aria-label={label} title={label} onClick={panel}>
            <WifiIcon signal={bar.wifi?.strength ?? "unknown"} />
          </MenuButton>
        );
      }
      case "offline":
        return (
          <MenuButton class="wifi off" aria-label="Wi-Fi: not connected" onClick={panel}>
            <WifiIcon signal="off" />
          </MenuButton>
        );
    }
  })();

  return (
    <>
      {engaged && (
        <div
          class="catcher"
          data-part="catcher"
          aria-hidden="true"
          onPointerDown={(e) => {
            e.preventDefault();
            setPopup(null);
            release();
          }}
        />
      )}
      {/* Hover text (window titles) never reaches the assistant (PAP). */}
      <header class="bar" data-pap-no-title="">
        <div class="glass" aria-hidden="true" style={glass ? { backgroundImage: `url(${glass})` } : undefined} />
        <div class="side left">
          <MenuButton
            class="mark"
            btnRef={markRef}
            aria-label="Plutos menu"
            aria-haspopup="menu"
            aria-expanded={menuOpen ? "true" : "false"}
            aria-controls={menuOpen ? MENU_ID : undefined}
            onClick={() => setPopup(menuOpen ? null : { kind: "menu", start: "first" })}
            onKeyDown={onMarkKey}
          >
            <Logo size={22} />
          </MenuButton>
          <h1
            class="front"
            data-part="front-app"
            dir="auto"
            title={bar.front_detail ?? undefined}
            // A never-show app in front is not named to the assistant.
            data-pap-omit={bar.front_never_show ? "" : undefined}
          >
            {front}
          </h1>
          {appMenus.groups.length > 0 && (
            <nav
              class="appmenus"
              data-part="app-menus"
              aria-label={`${front} menus`}
              // A never-show app in front is not named to the assistant.
              data-pap-omit={bar.front_never_show ? "" : undefined}
            >
              {appMenus.groups.map((g, i) => {
                const isOpen = popup?.kind === "appmenu" && popup.index === i;
                return (
                  <MenuButton
                    key={g.label}
                    btnRef={(el) => {
                      groupRefs.current[i] = el;
                    }}
                    aria-haspopup="menu"
                    aria-expanded={isOpen ? "true" : "false"}
                    aria-controls={isOpen ? `app-menu-${i}` : undefined}
                    onClick={() => (isOpen ? closeAppMenu("Escape") : openGroup(i, "first"))}
                    onKeyDown={(e: KeyboardEvent) => onGroupKey(e, i)}
                  >
                    <span dir="auto">{g.label}</span>
                  </MenuButton>
                );
              })}
            </nav>
          )}
        </div>
        <div class="side right">
          <BackgroundItems />
          {reading.length > 0 ? (
            // Plutos reads apps' windows: the dot opens the list of them.
            <MenuButton
              class="looking-button"
              data-part="looking"
              aria-label={`Plutos is reading ${reading.map(readingName).join(", ")}${readingMore ? " and other apps" : ""}`}
              title="Plutos is reading your apps"
              aria-haspopup="dialog"
              aria-expanded={popup?.kind === "reading" ? "true" : "false"}
              onClick={() => setPopup(popup?.kind === "reading" ? null : { kind: "reading" })}
            >
              <span class="looking" aria-hidden="true" />
            </MenuButton>
          ) : (
            bar.looking && (
              <span class="looking" data-part="looking" role="img" aria-label="Plutos is looking at your screen" title="Plutos is looking at your screen" />
            )
          )}
          {phones.length > 0 && (
            <span
              class="phone-dot"
              data-part="phone"
              role="img"
              aria-label={`Connected from your phone: ${phones.join(", ")}`}
              title={`Connected from your phone: ${phones.join(", ")}`}
            />
          )}
          {CAPTURES.map((which) =>
            privacy[which].length > 0 ? (
              <MenuButton
                key={which}
                class="privacy"
                data-part={`privacy-${which}`}
                data-capture={which}
                // A never-show app is "an app" here (this name is what the
                // assistant's tree reads); the dot still shows.
                aria-label={`${CAPTURE_NAME[which]} is in use by ${unnamed(privacy[which], privacyHidden).join(", ")}`}
                title={`${CAPTURE_NAME[which]} is in use`}
                aria-haspopup="dialog"
                aria-expanded={popup?.kind === "privacy" && popup.which === which ? "true" : "false"}
                onClick={() => setPopup(popup?.kind === "privacy" && popup.which === which ? null : { kind: "privacy", which })}
              >
                <span class="privacy-dot" aria-hidden="true" />
              </MenuButton>
            ) : null,
          )}
          {questions > 0 && (
            <MenuButton
              class="question"
              data-part="question"
              // The name starts with the words shown (Label in Name).
              aria-label={questions === 1 ? "Needs your OK: show the question" : `${questions} need your OK: show the questions`}
              // As anything the bar opens: the keyboard goes back first.
              onClick={() => void open("question")}
            >
              <span class="question-dot" aria-hidden="true" />
              {questions === 1 ? "Needs your OK" : `${questions} need your OK`}
            </MenuButton>
          )}
          {jobs.running + jobs.waiting > 0 &&
            (jobs.stoppable === true ? (
              <MenuButton
                class="jobs"
                btnRef={jobsRef}
                data-part="jobs"
                aria-haspopup="menu"
                aria-expanded={popup?.kind === "jobs" ? "true" : "false"}
                aria-controls={popup?.kind === "jobs" ? JOBS_MENU_ID : undefined}
                onClick={() => setPopup(popup?.kind === "jobs" ? null : { kind: "jobs" })}
              >
                {jobsText(jobs)}
              </MenuButton>
            ) : (
              <span class="jobs" data-part="jobs" role="status">
                {jobsText(jobs)}
              </span>
            ))}
          <Indicator state={indicator} />
          {layouts.names.length > 1 && (
            <MenuButton
              class="layout"
              btnRef={layoutRef}
              data-part="layout"
              aria-label={`Keyboard layout: ${layouts.labels[layouts.current] ?? layoutNow}`}
              title="Keyboard layout (Alt+Shift switches)"
              aria-haspopup="menu"
              aria-expanded={layoutsOpen ? "true" : "false"}
              aria-controls={layoutsOpen ? LAYOUT_MENU_ID : undefined}
              onClick={() => setPopup(layoutsOpen ? null : { kind: "layouts" })}
            >
              {layoutNow}
            </MenuButton>
          )}
          {network}
          {bar.battery && (
            <span
              class="battery"
              data-part="battery"
              role="img"
              aria-label={`Battery ${bar.battery.percent}%${bar.battery.charging ? ", charging" : ""}`}
            >
              {bar.battery.charging && <Icon name="bolt" size={12} />}
              {`${bar.battery.percent}%`}
              <BatteryIcon percent={bar.battery.percent} />
            </span>
          )}
          <MenuButton class="ask" data-part="ask" aria-label={ASK_LABEL} title={ASK_LABEL} onClick={() => void open("ask_bar")}>
            <Icon name="search" />
          </MenuButton>
          <MenuButton aria-label="Control centre" onClick={() => void open("control_centre")}>
            <Icon name="control" />
          </MenuButton>
          <MenuButton class="clock" aria-label={`${bar.clock}, notifications`} onClick={() => void open("notifications")}>
            {bar.clock}
          </MenuButton>
        </div>
      </header>
      {shown && (
        <div
          key={presence.opens}
          class={shown.kind === "notice" || shown.kind === "layouts" || shown.kind === "privacy" || shown.kind === "reading" || shown.kind === "jobs" ? "popup end" : "popup"}
          ref={popupRef}
          style={shown.kind === "appmenu" ? { left: `${shown.left}px` } : undefined}
        >
          {shown.kind === "notice" ? (
            <p class="notice" role="alert">
              {shown.text}
            </p>
          ) : shown.kind === "privacy" ? (
            <PrivacyCard which={shown.which} apps={privacy[shown.which]} hidden={privacyHidden} onClose={close} />
          ) : shown.kind === "reading" ? (
            <ReadingCard apps={reading} more={readingMore} job={readingJob} onStop={(a) => void stopReading(a)} onClose={close} />
          ) : shown.kind === "jobs" ? (
            <Menu
              id={JOBS_MENU_ID}
              label="Jobs"
              start="first"
              leaving={leavingPopup !== null}
              onClose={(key) => {
                setPopup(null);
                if (engagedRef.current && key === "Escape") release();
                else jobsRef.current?.focus();
              }}
              items={[{ label: "Stop all jobs", onSelect: () => void stopJobs() }]}
            />
          ) : shown.kind === "layouts" ? (
            <Menu
              id={LAYOUT_MENU_ID}
              label="Keyboard layout"
              start="first"
              leaving={leavingPopup !== null}
              onClose={(key) => {
                setPopup(null);
                if (engagedRef.current && key === "Escape") release();
                else layoutRef.current?.focus();
              }}
              items={layouts.labels.map((label, i) => ({
                // A radio item: the one in use is said as chosen, and its
                // tick is drawn by menubar.css, not read out.
                label,
                checked: i === layouts.current,
                onSelect: () => void pickLayout(i),
              }))}
            />
          ) : shown.kind === "appmenu" ? (
            appMenus.groups[shown.index] ? (
              <AppMenuList
                key={shown.index}
                id={`app-menu-${shown.index}`}
                group={appMenus.groups[shown.index] as MenuGroup}
                start={shown.start}
                leaving={leavingPopup !== null}
                onChoose={(item) => void chooseItem(item)}
                onSide={(by) => sideGroup(shown.index, by)}
                onClose={closeAppMenu}
              />
            ) : null
          ) : shown.kind === "menu" ? (
            <Menu
              id={MENU_ID}
              label="Plutos menu"
              start={shown.start}
              leaving={leavingPopup !== null}
              onClose={closeMenu}
              items={[
                { label: "About this computer", onSelect: () => void about() },
                { label: "Settings\u2026", separatorBefore: true, ...SETTINGS_KEYS, onSelect: () => void openApp("settings") },
                { label: "App store", onSelect: () => void openApp("app_store") },
                { label: "Force quit an app\u2026", separatorBefore: true, ...FORCE_QUIT_KEYS, onSelect: () => void forceQuit() },
                ...(present.available
                  ? [
                      present.on
                        ? { label: "Stop presenting", onSelect: () => void presentSet(false) }
                        : { label: "Present", onSelect: () => void presentSet(true) },
                    ]
                  : []),
                { label: "Sleep", separatorBefore: true, onSelect: () => void power("sleep") },
                { label: "Restart\u2026", onSelect: () => void power("restart") },
                { label: "Shut down\u2026", onSelect: () => void power("shut_down") },
                { label: "Lock screen", separatorBefore: true, ...LOCK_KEYS, onSelect: () => void lock() },
                ...(switchLabel
                  ? [{ label: switchLabel, onSelect: () => void power("switch_user") }]
                  : []),
                {
                  label: userName ? `Log out ${userName}\u2026` : "Log out\u2026",
                  onSelect: () => void power("log_out"),
                },
              ]}
            />
          ) : shown.kind === "forcequit" ? (
            <ForceQuit
              key={shown.opened}
              apps={shown.apps}
              pick={shown.pick}
              onQuit={(id) => void forceQuitApp(id)}
              onClose={close}
            />
          ) : (
            <AboutCard name={shown.name} version={shown.version} leaving={leavingPopup !== null} onClose={close} />
          )}
        </div>
      )}
    </>
  );
}

/** The host's list of running apps, whatever it sent: rows with an id and a
 * name only (outside text; the dialog shows names as text nodes). */
function quitApps(v: unknown): QuitApp[] {
  const list = (v as { apps?: unknown } | null)?.apps;
  if (!Array.isArray(list)) return [];
  return list.flatMap((a: unknown) => {
    const { id, name } = (a ?? {}) as { id?: unknown; name?: unknown };
    return typeof id === "string" && typeof name === "string" ? [{ id, name }] : [];
  });
}

function AboutCard({ name, version, leaving, onClose }: { name: string; version: string; leaving: boolean; onClose(): void }) {
  const done = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => done.current?.focus(), []);
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  };
  return (
    <div class={leaving ? "about leaving" : "about"} inert={leaving} role="dialog" aria-label="About Plutos OS" onKeyDown={onKeyDown}>
      <Logo size={40} wordmark play />
      <p class="about-name">{name}</p>
      <p class="about-version">{`Version ${version}`}</p>
      <button type="button" class="about-done" ref={done} onClick={onClose}>
        Done
      </button>
    </div>
  );
}

/** What the jobs item says: how many run, or how many wait for the person. */
function jobsText(jobs: { running: number; waiting: number }): string {
  return jobs.running > 0
    ? `${jobs.running} ${jobs.running === 1 ? "job" : "jobs"} running`
    : `${jobs.waiting} ${jobs.waiting === 1 ? "job needs" : "jobs need"} you`;
}

/** Which apps are using the camera or the microphone: app names as text
 * nodes. It goes by itself when the use stops (the dot goes, and the card
 * with it). */
function PrivacyCard({ which, apps, hidden, onClose }: { which: Capture; apps: string[]; hidden: string[]; onClose(): void }) {
  const done = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => done.current?.focus(), []);
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  };
  const label = CAPTURE_NAME[which];
  return (
    <div class="privacy-card" data-capture={which} role="dialog" aria-label={`${label} is in use`} onKeyDown={onKeyDown}>
      <p class="privacy-title">
        <span class="privacy-dot" aria-hidden="true" />
        {`${label} is on`}
      </p>
      <p class="privacy-by">{apps.length === 1 ? "Being used by" : "Being used by these apps"}</p>
      <ul class="privacy-apps" aria-label="Apps">
        {apps.map((a) => (
          // A never-show app is shown here, and left out of the assistant's tree.
          <li dir="auto" data-pap-omit={hidden.includes(a) ? "" : undefined}>
            {a}
          </li>
        ))}
      </ul>
      <button type="button" class="about-done" ref={done} onClick={onClose}>
        Done
      </button>
    </div>
  );
}

/** What the looking dot calls an app it reads: its name, and for a browser
 * the site of the page, as the browser gave it ("Firefox, mail.example.com"). */
function readingName(a: PapReadingView): string {
  return a.site ? `${a.name}, ${a.site}` : a.name;
}

/** The looking dot's card: the apps being read now (by a job, or by
 * something else such as a local dump), as text nodes, each with "Stop
 * reading <App>" (for the rest of this job; nothing is saved), the site a
 * browser shows (Task 44a), and "And other apps" when more are read than
 * it names. It goes by itself when nothing is read any more. */
function ReadingCard({
  apps,
  more,
  job,
  onStop,
  onClose,
}: {
  apps: PapReadingView[];
  more: boolean;
  job: boolean;
  onStop(app: PapReadingView): void;
  onClose(): void;
}) {
  const done = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => done.current?.focus(), []);
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  };
  return (
    <div class="privacy-card reading-card" role="dialog" aria-label="Plutos is reading" onKeyDown={onKeyDown}>
      <p class="privacy-title">
        <span class="looking" aria-hidden="true" />
        Plutos is reading
      </p>
      <p class="privacy-by">
        {apps.length === 1 && !more ? "This app" : "These apps"}
        {job ? ", for this job" : ", right now"}
      </p>
      <ul class="privacy-apps reading-apps" aria-label="Apps">
        {apps.map((a) => (
          <li key={a.app_id}>
            {a.site ? (
              <p class="reading-site" dir="ltr">
                {`${a.name} shows ${a.site}`}
              </p>
            ) : null}
            <button type="button" class="reading-stop" dir="auto" onClick={() => onStop(a)}>
              {`Stop reading ${a.name}`}
            </button>
          </li>
        ))}
      </ul>
      {more ? <p class="privacy-by reading-more">And other apps</p> : null}
      <button type="button" class="about-done" ref={done} onClick={onClose}>
        Done
      </button>
    </div>
  );
}

const root = document.getElementById("root");
if (root) {
  render(<MenuBar />, root);
}
// What the menu bar shows, for the assistant to read (see-only).
startShellProvider("menubar");
