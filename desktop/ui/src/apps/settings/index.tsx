// Settings: a grouped sidebar and one page at a time. Each page is its own
// file in pages/; this file is the frame: the sidebar with its search, which
// page is showing, and how the person moves between pages.
//
// Which page: the page the host launched with (`launch.page`, and the host's
// later `open_page` events) wins, then the URL's fragment (`#sound`), then the
// first page. Moving to a page puts it in the fragment, so Back and Forward
// work; the fragment is the one place the current page is kept, and the
// frame draws from it (a fragment change is a same-document move, which the
// pikko: scheme and the page's CSP allow: no request is made).
//
// The sidebar is a listbox of options in groups, in words alone, as drawn
// (PvSettings). Up and Down move through the rows (Home and End go to the ends); in a wide window the page follows the
// focus, in a narrow one Enter opens it. Ctrl+F is the search field. Under
// 720px the sidebar and the page take turns, with a back button on the page.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ComponentChild } from "preact";
import { startApp } from "@plutos/app";
import { startPap } from "@plutos/app/frame/pap";
import { onHostEvent } from "@plutos/app/appbridge";
import { Accounts } from "./pages/Accounts";
import { Ai } from "./pages/Ai";
import { About } from "./pages/About";
import { Accessibility } from "./pages/Accessibility";
import { Apps } from "./pages/Apps";
import { Appearance } from "./pages/Appearance";
import { Bluetooth } from "./pages/Bluetooth";
import { Connectors } from "./pages/Connectors";
import { Developers } from "./pages/Developers";
import { Displays } from "./pages/Displays";
import { Input } from "./pages/Input";
import { Language } from "./pages/Language";
import { Notifications } from "./pages/Notifications";
import { Power } from "./pages/Power";
import { Printers } from "./pages/Printers";
import { Security } from "./pages/Security";
import { Sound } from "./pages/Sound";
import { Storage } from "./pages/Storage";
import { Time } from "./pages/Time";
import { Updates } from "./pages/Updates";
import { Wifi } from "./pages/Wifi";
import { GROUPS, PAGES, type PageId, type PageInfo } from "./pages";
import "./settings.css";

const BODY: Record<PageId, () => ComponentChild> = {
  wifi: Wifi,
  bluetooth: Bluetooth,
  displays: Displays,
  sound: Sound,
  power: Power,
  printers: Printers,
  appearance: Appearance,
  notifications: Notifications,
  ai: Ai,
  connectors: Connectors,
  accounts: Accounts,
  language: Language,
  accessibility: Accessibility,
  input: Input,
  apps: Apps,
  storage: Storage,
  updates: Updates,
  security: Security,
  time: Time,
  about: About,
  developers: Developers,
};

const SHOWN = PAGES.filter((p) => p.ready);
const NARROW = "(max-width: 720px)";

const asPage = (id: unknown): PageId | null => {
  const hit = SHOWN.find((p) => p.id === id);
  return hit ? hit.id : null;
};
const fromHash = (): PageId | null => asPage(location.hash.slice(1));

/** Moves to a page (`null`: the list, in a narrow window). A push is a step
 * in History; a replace is not (the arrow keys, which would otherwise fill it). */
function go(id: PageId | null, how: "push" | "replace" = "push"): void {
  if (how === "replace") location.replace(id ? `#${id}` : "#");
  else if (id) location.hash = id;
  else location.hash = "";
}

function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => matchMedia(NARROW).matches);
  useEffect(() => {
    const q = matchMedia(NARROW);
    const on = () => setNarrow(q.matches);
    q.addEventListener("change", on);
    on();
    return () => q.removeEventListener("change", on);
  }, []);
  return narrow;
}

/** The page named in the fragment, kept in step with it. */
function useCurrent(launch: PageId | null): PageId | null {
  const [cur, setCur] = useState<PageId | null>(() => launch ?? fromHash());
  // A layout effect: the listeners are on before the first frame is shown,
  // so a change made at once is not missed.
  useLayoutEffect(() => {
    if (launch && fromHash() !== launch) go(launch, "replace");
    const on = () => setCur(fromHash());
    addEventListener("hashchange", on);
    const off = onHostEvent((e) => {
      const ev = e as { event?: string; data?: { page?: unknown } };
      const page = ev.event === "open_page" ? asPage(ev.data?.page) : null;
      if (page) go(page);
    });
    return () => {
      removeEventListener("hashchange", on);
      off();
    };
  }, [launch]);
  return cur;
}

const matches = (p: PageInfo, q: string): boolean => {
  const hay = `${p.label} ${p.keywords}`.toLowerCase();
  return q
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((w) => hay.includes(w));
};

function SettingsApp({ launch }: { launch: unknown }) {
  const asked = asPage((launch as { page?: unknown } | null)?.page);
  const current = useCurrent(asked);
  const narrow = useNarrow();
  const [q, setQ] = useState("");
  const [tab, setTab] = useState<PageId | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const wantSearch = useRef(false);
  const moved = useRef(false);

  // The agent reads Settings by its keys (PAP). It registers no verbs, and
  // the page offers nothing to act with but the sidebar (data-pap-see-only).
  useEffect(() => void startPap(), []);

  const page = current ?? (narrow ? null : (SHOWN[0]?.id ?? null));
  const info = SHOWN.find((p) => p.id === page);
  const showList = narrow && !info;
  const rows = SHOWN.filter((p) => matches(p, q));
  const stop = rows.find((p) => p.id === tab) ?? rows.find((p) => p.id === page) ?? rows[0];

  const focusSearch = useCallback(() => {
    const el = search.current;
    if (el && el.offsetParent !== null) {
      el.focus();
      el.select();
    } else {
      // The list is hidden behind a page (narrow): bring it back first.
      wantSearch.current = true;
      go(null);
    }
  }, []);

  useLayoutEffect(() => {
    const key = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "f") {
        e.preventDefault();
        focusSearch();
      }
    };
    addEventListener("keydown", key);
    return () => removeEventListener("keydown", key);
  }, [focusSearch]);

  // After a move the person made: a narrow window's page takes focus at its
  // heading, and the list takes it back on the row they came from.
  useLayoutEffect(() => {
    if (wantSearch.current && showList) {
      wantSearch.current = false;
      search.current?.focus();
      return;
    }
    if (!moved.current || !narrow) return;
    if (showList) list.current?.querySelector<HTMLElement>(`[data-page="${stop?.id}"]`)?.focus();
    else heading.current?.focus();
  }, [showList, narrow]);

  useEffect(() => {
    if (!showList) return;
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [showList]);

  const open = (id: PageId, how: "push" | "replace" = "push") => {
    moved.current = true;
    setTab(id);
    if (id !== current) go(id, how);
  };

  const onRowKey = (e: KeyboardEvent) => {
    const at = rows.findIndex((p) => p.id === (e.target as HTMLElement).dataset.page);
    if (at < 0) return;
    let to = -1;
    if (e.key === "ArrowDown") to = Math.min(at + 1, rows.length - 1);
    else if (e.key === "ArrowUp") to = Math.max(at - 1, 0);
    else if (e.key === "Home") to = 0;
    else if (e.key === "End") to = rows.length - 1;
    else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      open(rows[at]!.id);
      return;
    }
    if (to < 0) return;
    e.preventDefault();
    const next = rows[to]!;
    setTab(next.id);
    list.current?.querySelector<HTMLElement>(`[data-page="${next.id}"]`)?.focus();
    if (!narrow) open(next.id, "replace");
  };

  const onSearchKey = (e: KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      list.current?.querySelector<HTMLElement>(`[data-page="${stop?.id}"]`)?.focus();
    } else if (e.key === "Enter" && rows[0]) {
      e.preventDefault();
      open(rows[0].id);
    } else if (e.key === "Escape" && q) {
      e.preventDefault();
      setQ("");
    }
  };

  const Body = info ? BODY[info.id] : null;
  return (
    <div class="settings" data-narrow={narrow ? "" : undefined}>
      <nav class="settings-side" aria-label="Settings" hidden={!showList && narrow}>
        <label class="settings-search">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
            <path d="M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4" />
          </svg>
          <input
            ref={search}
            type="search"
            placeholder="Search settings"
            aria-label="Search settings"
            data-pap-key="settings.search"
            autocomplete="off"
            spellcheck={false}
            value={q}
            onInput={(e) => setQ((e.target as HTMLInputElement).value)}
            onKeyDown={onSearchKey}
          />
        </label>
        {rows.length === 0 ? (
          <p class="settings-none" role="status">
            {`No settings match \u201C${q.trim()}\u201D.`}
          </p>
        ) : (
          <div class="settings-list" role="listbox" aria-label="Settings pages" ref={list} onKeyDown={onRowKey}>
            {GROUPS.map((g) => {
              const mine = rows.filter((p) => p.group === g.id);
              return mine.length === 0 ? null : (
                <div key={g.id} class="settings-group" role="group" aria-labelledby={`settings-g-${g.id}`}>
                  <span class="settings-group-h" id={`settings-g-${g.id}`}>
                    {g.label}
                  </span>
                  {mine.map((p) => (
                    <div
                      key={p.id}
                      class="settings-row"
                      role="option"
                      data-page={p.id}
                      data-pap-key={`settings.page.${p.id}`}
                      aria-selected={p.id === page}
                      tabIndex={p.id === stop?.id ? 0 : -1}
                      onFocus={() => setTab(p.id)}
                      onClick={() => open(p.id)}
                    >
                      {p.label}
                    </div>
                  ))}
                </div>
              );
            })}
          </div>
        )}
      </nav>
      <div class="settings-content" hidden={showList}>
        {info && Body ? (
          <div class="settings-column">
            {narrow ? (
              <button type="button" class="settings-back" data-pap-key="settings.back" onClick={() => { moved.current = true; go(null); }}>
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M15 5l-7 7 7 7" />
                </svg>
                Settings
              </button>
            ) : null}
            {/* The page is published to be read, never acted on: every change in
                Settings goes through agentd's set_pref tiers, so the tree offers
                nothing here but scrolling. The back button above stays usable. */}
            <div class="settings-page" data-pap-key="settings.content" data-pap-see-only="">
              <h1 ref={heading} tabIndex={-1}>
                {info.label}
              </h1>
              <Body key={info.id} />
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}

startApp((api) => <SettingsApp launch={api.launch} />, { look: "light" });
