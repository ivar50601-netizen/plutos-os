// Plutos Browser's chrome: the browser's own buttons, a Plutos web app. The
// page itself is never here: it is a native WebKit view the browser places
// over the page area this page reports. The page's title and address arrive
// in `browser_state` and are shown as text only. The page keeps nothing: it
// shows what the host says (browser_state, browser_first_run,
// browser_update, browser_resend, browser_save_offer, browser_key) and sends
// what the person does.
import { useEffect, useState } from "preact/hooks";
import type { BrowserFirstRun } from "../../gen/apps/BrowserFirstRun";
import type { BrowserResendAsk } from "../../gen/apps/BrowserResendAsk";
import type { BrowserState } from "../../gen/apps/BrowserState";
import type { BrowserTools } from "../../gen/apps/BrowserTools";
import type { BrowserUpdate } from "../../gen/apps/BrowserUpdate";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import { startPap } from "@plutos/app/frame/pap";
import { Chrome } from "./Chrome";
import { tabLabel } from "./Tabs";
import { registerBrowserVerbs } from "./verbs";
import "./browser.css";

const NO_TOOLS: BrowserTools = {
  zoom: 1,
  find: null,
  ask: null,
  popover: null,
  downloads: [],
  bookmarks: [],
  bookmarked: false,
  reader: false,
};

const EMPTY: BrowserState = { window: 0, private: false, tabs: [], front: 0, refused: false, tools: NO_TOOLS };

/** What the host sends, read defensively: anything else is ignored, and a
 * part the host left out reads as empty. */
function asState(v: unknown): BrowserState | null {
  const s = v as Partial<BrowserState> | null;
  if (!s || !Array.isArray(s.tabs) || typeof s.front !== "number" || typeof s.refused !== "boolean") return null;
  return {
    ...EMPTY,
    ...s,
    tabs: s.tabs,
    tools: { ...NO_TOOLS, ...(s.tools ?? {}) },
  } as BrowserState;
}

function Browser({ app }: { app: AppApi }) {
  const [state, setState] = useState<BrowserState | null>(null);
  const [focusAsk, setFocusAsk] = useState(0);
  const [firstRun, setFirstRun] = useState<BrowserFirstRun | null>(null);
  const [restart, setRestart] = useState(false);
  const [restartNote, setRestartNote] = useState<string | undefined>(undefined);
  const [resend, setResend] = useState<BrowserResendAsk | null>(null);
  const [saveOffer, setSaveOffer] = useState<string | null>(null);
  const [keyOffered, setKeyOffered] = useState(false);
  const [listNotice, setListNotice] = useState<string | null>(null);

  useEffect(() => {
    const stop = onHostEvent((e) => {
      const ev = e as { event?: string; data?: unknown };
      if (ev.event === "browser_state") {
        const s = asState(ev.data);
        if (s) setState(s);
      } else if (ev.event === "browser_focus_address") {
        setFocusAsk((n) => n + 1);
      } else if (ev.event === "browser_first_run" && ev.data) {
        setFirstRun(ev.data as BrowserFirstRun);
      } else if (ev.event === "browser_update" && ev.data) {
        const u = ev.data as BrowserUpdate;
        setRestart(u.restart);
        setRestartNote(u.note);
      } else if (ev.event === "browser_resend" && ev.data) {
        setResend(ev.data as BrowserResendAsk);
      } else if (ev.event === "browser_save_offer") {
        const d = ev.data as { site?: unknown } | null;
        setSaveOffer(d && typeof d.site === "string" ? d.site : null);
      } else if (ev.event === "browser_filters") {
        const d = ev.data as { notice?: unknown } | null;
        setListNotice(d && typeof d.notice === "string" ? d.notice : null);
      } else if (ev.event === "browser_key") {
        const d = ev.data as { offered?: unknown } | null;
        setKeyOffered(d?.offered === true);
      }
    });
    appCall({ call: "browser_ready" }).then(
      (r) => setState((now) => now ?? asState(r) ?? EMPTY),
      () => setState((now) => now ?? { ...EMPTY, refused: true }),
    );
    return stop;
  }, []);

  // The chrome's own tree (Task 45g): only an ordinary window has one. A
  // private window and a web app's never publish theirs.
  const papOn = state !== null && !state.private && !state.web_app;
  useEffect(() => {
    if (papOn) startPap();
  }, [papOn]);
  // The assistant's verbs (Task 45m), with the tree only.
  useEffect(() => (papOn ? registerBrowserVerbs() : undefined), [papOn]);

  // The window title follows the front tab (the host names the window by
  // its site; this is the chrome's own name for it).
  const front = state?.tabs.find((t) => t.id === state.front);
  const title = state?.web_app?.name ?? (front ? tabLabel(front) : "Plutos Browser");
  useEffect(() => app.setTitle(title), [app, title]);

  if (!state) return null;
  return (
    <Chrome
      state={state}
      focusAsk={focusAsk}
      asks={{
        firstRun,
        onFirstRunDone: () => setFirstRun(null),
        restart,
        restartNote,
        resend,
        onResendDone: () => setResend(null),
        saveOffer,
        keyOffered,
        listNotice,
      }}
    />
  );
}

// A private window is dark from its first frame; every other one is white.
const privateWindow = new URLSearchParams(location.search).get("private") === "1";
startApp((app) => <Browser app={app} />, { look: privateWindow ? "dark" : "light" });
