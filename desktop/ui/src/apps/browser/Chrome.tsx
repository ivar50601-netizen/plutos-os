// The chrome: the tab strip (Task 45c), the bar (back, forward, reload or
// stop, the address, the star, the downloads and the menu button, Task 45b
// and 45d), the new tab page (NewTab.tsx) while the tab has none, the
// bars that ask or tell (the update, "Send the form again?", find, a site's
// question, saving a sign-in, the known-sites bar, a tab's note) and the
// page area under them. The host keeps the page view over the page area, so
// this page reports where that is, and again whenever it moves or changes
// size. Nothing here is drawn over the page: menus open in the popover.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { BrowserFirstRun } from "../../gen/apps/BrowserFirstRun";
import type { BrowserResendAsk } from "../../gen/apps/BrowserResendAsk";
import type { BrowserState } from "../../gen/apps/BrowserState";
import { appCall } from "@plutos/app/appbridge";
import { AddressBar } from "./AddressBar";
import { bookmark } from "./Bookmarks";
import { CompatBar, signInText } from "./CompatBar";
import { FindBar } from "./FindBar";
import { FirstRun } from "./FirstRun";
import { menu } from "./Menu";
import { NewTab } from "./NewTab";
import { PermissionBar } from "./PermissionBar";
import { Refused } from "./Refused";
import { ResendBar } from "./ResendBar";
import { RestartBar } from "./RestartBar";
import { SaveBar } from "./SaveBar";
import { SitePlate } from "./SitePlate";
import { Tabs } from "./Tabs";

function send(c: AppCall): void {
  appCall(c).catch((e: unknown) => console.log(`browser: ${c.call} failed: ${e instanceof Error ? e.message : String(e)}`));
}

/** Reports the page area's rectangle to the host while `on`, once per change. */
function usePageArea(on: boolean) {
  const area = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!on) return;
    let placed = "";
    const place = () => {
      const el = area.current;
      if (!el) return;
      const r = el.getBoundingClientRect();
      if (r.width < 1 || r.height < 1) return;
      const rect = { x: Math.round(r.x), y: Math.round(r.y), width: Math.round(r.width), height: Math.round(r.height) };
      const key = JSON.stringify(rect);
      if (key === placed) return;
      placed = key;
      appCall({ call: "browser_page_area", args: { rect } }).catch(() => {
        placed = "";
      });
    };
    place();
    window.addEventListener("resize", place);
    const ro = new ResizeObserver(place);
    ro.observe(document.body);
    if (area.current) ro.observe(area.current);
    return () => {
      window.removeEventListener("resize", place);
      ro.disconnect();
    };
  }, [on]);
  return area;
}

const Icon = ({ d, kind = "" }: { d: string; kind?: string }) => (
  <svg class={`br-icon ${kind}`} viewBox="0 0 20 20" aria-hidden="true" focusable="false">
    <path d={d} />
  </svg>
);

const BACK = "M12.5 4.5 7 10l5.5 5.5";
const FORWARD = "M7.5 4.5 13 10l-5.5 5.5";
const RELOAD = "M15.5 10a5.5 5.5 0 1 1-1.6-3.9M15.5 4v3h-3";
const STOP = "M5.5 5.5l9 9M14.5 5.5l-9 9";
const STAR = "m10 3.3 2 4.2 4.7.6-3.4 3.2.9 4.6-4.2-2.3-4.2 2.3.9-4.6-3.4-3.2 4.7-.6z";
const DOWN = "M10 4v8.5M6.7 9.2 10 12.5l3.3-3.3M4.2 16.5h11.6";
const MORE = "M5 10h.01M10 10h.01M15 10h.01";

export interface Asks {
  firstRun: BrowserFirstRun | null;
  onFirstRunDone: () => void;
  restart: boolean;
  restartNote: string | undefined;
  resend: BrowserResendAsk | null;
  onResendDone: () => void;
  saveOffer: string | null;
  keyOffered: boolean;
  /** The tracker list couldn't be put on: the browser's one line about it. */
  listNotice: string | null;
}

export function Chrome({ state, focusAsk, asks }: { state: BrowserState; focusAsk: number; asks: Asks }) {
  const refused = state.refused;
  const tab = state.tabs.find((t) => t.id === state.front) ?? null;
  const tools = state.tools;
  const area = usePageArea(!refused);
  const empty = !tab || tab.url === "";
  // A ready-made web app's window: the app's name and the real site stand
  // where the address bar is, and there is nothing to bookmark or type.
  const webApp = state.web_app ?? null;
  const [keyAsk, setKeyAsk] = useState(0);
  const priv = state.private || new URLSearchParams(location.search).get("private") === "1";

  // The keys, while the chrome has the keyboard (the window catches them
  // first when the page has it).
  useLayoutEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const ctrl = e.ctrlKey && !e.altKey && !e.metaKey;
      const alt = e.altKey && !e.ctrlKey && !e.metaKey;
      const plain = !e.ctrlKey && !e.altKey && !e.metaKey;
      if (!webApp && ((ctrl && e.key.toLowerCase() === "l") || (alt && e.key.toLowerCase() === "d") || (plain && e.key === "F6"))) {
        e.preventDefault();
        setKeyAsk((n) => n + 1);
        return;
      }
      if (refused || !tab) return;
      let c: AppCall | null = null;
      if (alt && e.key === "ArrowLeft" && tab.can_back) c = { call: "browser_back" };
      else if (alt && e.key === "ArrowRight" && tab.can_forward) c = { call: "browser_forward" };
      else if ((ctrl && e.key.toLowerCase() === "r") || (plain && e.key === "F5")) c = { call: "browser_reload" };
      if (!c) return;
      e.preventDefault();
      send(c);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [refused, tab, webApp]);

  return (
    <div class={priv ? "browser browser-private" : "browser"}>
      {asks.listNotice ? (
        <div class="browser-notice" role="status">
          <p class="browser-notice-text">{asks.listNotice}</p>
        </div>
      ) : null}
      {asks.restart && !refused ? <RestartBar note={asks.restartNote} /> : null}
      <div class="br-top">
        {priv ? <span class="br-private-label">Private</span> : null}
        {refused ? null : <Tabs tabs={state.tabs} front={state.front} webApp={webApp !== null} />}
      </div>
      <div class="br-bar" role="toolbar" aria-label={webApp ? webApp.name : "Browser"}>
        <button
          type="button"
          class="br-key"
          aria-label="Back"
          data-pap-key="browser.back"
          title="Back"
          disabled={refused || !tab?.can_back}
          onClick={() => send({ call: "browser_back" })}
        >
          <Icon d={BACK} />
        </button>
        <button
          type="button"
          class="br-key"
          aria-label="Forward"
          data-pap-key="browser.forward"
          title="Forward"
          disabled={refused || !tab?.can_forward}
          onClick={() => send({ call: "browser_forward" })}
        >
          <Icon d={FORWARD} />
        </button>
        {tab?.loading ? (
          <button type="button" class="br-key" aria-label="Stop" data-pap-key="browser.stop" title="Stop" onClick={() => send({ call: "browser_stop" })}>
            <Icon d={STOP} />
          </button>
        ) : (
          <button
            type="button"
            class="br-key"
            aria-label="Reload"
            data-pap-key="browser.reload"
            title="Reload"
            disabled={refused || empty}
            onClick={() => send({ call: "browser_reload" })}
          >
            <Icon d={RELOAD} />
          </button>
        )}
        {webApp ? (
          <SitePlate app={webApp} tab={tab} keyOffered={asks.keyOffered && !refused} />
        ) : (
          <AddressBar tab={tab} disabled={refused} focusAsk={focusAsk + keyAsk} keyOffered={asks.keyOffered} />
        )}
        {refused ? null : (
          <>
            {webApp ? null : (
              <button
                type="button"
                class="br-key"
                aria-pressed={tools.bookmarked}
                aria-label={tools.bookmarked ? "Remove bookmark" : "Bookmark this page"}
                title={tools.bookmarked ? "Remove bookmark" : "Bookmark this page"}
                disabled={empty || priv}
                onClick={() => bookmark({ kind: "toggle" })}
              >
                <Icon d={STAR} kind={tools.bookmarked ? "br-star-on" : ""} />
              </button>
            )}
            <button
              type="button"
              class="br-key"
              aria-label="Downloads"
              title="Downloads"
              aria-expanded={tools.popover === "downloads"}
              onClick={() => menu(tools.popover === "downloads" ? "close" : "downloads")}
            >
              <Icon d={DOWN} />
            </button>
            <button
              type="button"
              class="br-key"
              aria-label="Menu"
              title="Menu"
              aria-haspopup="menu"
              aria-expanded={tools.popover === "menu"}
              onClick={() => menu(tools.popover ? "close" : "show")}
            >
              <Icon d={MORE} kind="br-more" />
            </button>
          </>
        )}
      </div>
      {asks.firstRun && !refused ? <FirstRun engines={asks.firstRun.engines} onDone={asks.onFirstRunDone} /> : null}
      {asks.resend && !refused ? <ResendBar ask={asks.resend} onDone={asks.onResendDone} /> : null}
      {tools.find ? <FindBar find={tools.find} /> : null}
      {tools.ask ? <PermissionBar ask={tools.ask} /> : null}
      {asks.saveOffer ? (
        <SaveBar site={asks.saveOffer} onAnswer={(save) => send({ call: "browser_save_sign_in", args: { save } })} />
      ) : null}
      {webApp?.problem ? (
        <div class="br-note" role="alert">
          <span>That link opens in your web browser. {webApp.problem}</span>
        </div>
      ) : null}
      {webApp?.sign_in_refused ? (
        <CompatBar
          needs="sign_in"
          text={signInText(webApp.name)}
          onOpen={() => appCall({ call: "browser_menu", args: { item: "open_in_firefox" } })}
        />
      ) : tab?.needs_firefox ? (
        <CompatBar
          needs={tab.needs_firefox === "calls" ? "calls" : "drm"}
          onOpen={() => appCall({ call: "browser_menu", args: { item: "open_in_firefox" } })}
        />
      ) : null}
      {tab?.note ? (
        <div class="br-note" role="status">
          <span>{tab.note}</span>
          {tab.note === "Reload to send the form again?" ? (
            <button type="button" class="br-key" onClick={() => send({ call: "browser_reload" })}>
              Reload
            </button>
          ) : null}
        </div>
      ) : null}
      {refused ? (
        <Refused onFirefox={() => appCall({ call: "browser_open_firefox" })} />
      ) : (
        <div class="br-page" ref={area} data-testid="page-area" role="region" aria-label="Page">
          {!webApp && (!tab || tab.blank) ? <NewTab key={tab?.id ?? 0} tab={tab?.id ?? null} priv={priv} /> : null}
        </div>
      )}
    </div>
  );
}
