// The App store, a white window. Tabs: Today, Games, Apps, Events, Charts, Library; a search
// field beside them; and over a tab, an app's page, a list, the results,
// Made for you or Websites, each with Back.
//
// The page holds no secrets, starts nothing itself and never goes online.
// Installing, updating and removing are typed calls; agentd's question is
// shown on the shell's dock, never in this window, and the host sends a
// `settled` event when it ends. A button is busy from the first click (one
// call per click sequence: `pendingRef` is set before the call goes out).
// Everything the host says, including listings from the stores, is shown as
// text, never markup.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import { AppPage } from "./AppPage";
import { Apps, Games, List } from "./Apps";
import { Charts } from "./Charts";
import { EventPage, Events } from "./Events";
import { Library, MadeApps } from "./Library";
import { Search } from "./Search";
import { StoreContext, type StoreState } from "./state";
import { Today } from "./Today";
import "./store.css";
import {
  type CategoryReply,
  type ChartKind,
  type ChartsReply,
  type EntryView,
  type EventsReply,
  GENERIC_ICON,
  type InstalledReply,
  isSource,
  type Loaded,
  type MadeAppView,
  type Pending,
  type SearchReply,
  type Settled,
  sourceKey,
  type Tab,
  type TodayReply,
  type UpdatesReply,
  type UpdateView,
  type View,
  words,
} from "./types";
import { WebApps } from "./WebApp";

const TABS: { value: Tab; label: string }[] = [
  { value: "today", label: "Today" },
  { value: "games", label: "Games" },
  { value: "apps", label: "Apps" },
  { value: "events", label: "Events" },
  { value: "charts", label: "Charts" },
  { value: "library", label: "Library" },
];

/** The tabs of the store before this one, in a saved state. */
const OLD_TABS: Record<string, Tab> = { installed: "library", made: "library", websites: "apps" };

function report(what: string, e: unknown): void {
  console.log(`store: ${what} failed: ${words(e)}`);
}

/** The saved state of the page: the tab and the last search. */
function restore(text: string | null): { tab: Tab; query: string } {
  try {
    const s = JSON.parse(text ?? "null") as { tab?: unknown; query?: unknown } | null;
    const tab = TABS.find((t) => t.value === s?.tab)?.value ?? (Object.hasOwn(OLD_TABS, String(s?.tab)) ? OLD_TABS[String(s?.tab)]! : "today");
    const query = typeof s?.query === "string" ? s.query.slice(0, 100) : "";
    return { tab, query };
  } catch {
    return { tab: "today", query: "" };
  }
}

/** What is open, and what to come back to: how far down, and on what. */
interface Step {
  view: View;
  top: number;
  from: string | null;
}

function Tabs({ tab, updates, onPick }: { tab: Tab; updates: number; onPick(t: Tab): void }) {
  const onKeys = (e: KeyboardEvent) => {
    const rtl = getComputedStyle(e.currentTarget as HTMLElement).direction === "rtl";
    const at = TABS.findIndex((t) => t.value === tab);
    const n = TABS.length;
    let next: number;
    if (e.key === "ArrowRight") next = (at + (rtl ? n - 1 : 1)) % n;
    else if (e.key === "ArrowLeft") next = (at + (rtl ? 1 : n - 1)) % n;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = n - 1;
    else return;
    e.preventDefault();
    onPick(TABS[next]!.value);
    document.getElementById(`store-tab-${TABS[next]!.value}`)?.focus();
  };
  return (
    <div class="tabs" role="tablist" aria-label="App store" onKeyDown={onKeys}>
      {TABS.map((t) => (
        <button
          key={t.value}
          type="button"
          role="tab"
          class="tab"
          id={`store-tab-${t.value}`}
          aria-selected={t.value === tab ? "true" : "false"}
          aria-controls="store-panel"
          aria-label={t.value === "library" && updates > 0 ? `Library, ${updates} ${updates === 1 ? "update" : "updates"}` : undefined}
          tabIndex={t.value === tab ? 0 : -1}
          data-pap-key={`store.tab.${t.value}`}
          onClick={() => onPick(t.value)}
        >
          {t.label}
          {t.value === "library" && updates > 0 ? <span class="badge">{updates}</span> : null}
        </button>
      ))}
    </div>
  );
}

function Store({ app }: { app: AppApi }) {
  const before = restore(app.restored);
  const [tab, setTab] = useState<Tab>(before.tab);
  const [query, setQuery] = useState(before.query);
  const [steps, setSteps] = useState<Step[]>(() => {
    const d = ((app.launch ?? null) as { detail?: { source?: unknown; id?: unknown } | null } | null)?.detail;
    // `store --detail` opens straight on that app.
    if (!d || !isSource(d.source) || typeof d.id !== "string") return [];
    const entry: EntryView = {
      source: d.source,
      source_label: { apt: "Ubuntu", snap: "Snap Store", flatpak: "Flathub" }[d.source],
      id: d.id,
      name: d.id,
      summary: "",
      icon: GENERIC_ICON,
      verified: false,
      size_text: "",
    };
    return [{ view: { kind: "app", entry, row: null }, top: 0, from: null }];
  });
  const [ready, setReady] = useState(false);
  const [found, setFound] = useState<Loaded<SearchReply>>(null);
  const [today, setToday] = useState<Loaded<TodayReply>>(null);
  const [picked, setPicked] = useState<EntryView[]>([]);
  const [lists, setLists] = useState<Record<string, Loaded<CategoryReply>>>({});
  const [charts, setCharts] = useState<StoreState["charts"]>({});
  const [events, setEvents] = useState<Loaded<EventsReply>>(null);
  const [chart, setChart] = useState<ChartKind>("games");
  const [installed, setInstalled] = useState<InstalledReply | null>(null);
  const [updates, setUpdates] = useState<Loaded<UpdatesReply>>(null);
  const [made, setMade] = useState<MadeAppView[] | null>(null);
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  // Set before the call goes out, so a second click can't send a second call.
  const pendingRef = useRef<string | null>(null);
  // Update all: what is left, and what didn't work.
  const queue = useRef<{ left: UpdateView[]; bad: { name: string; why: string }[] } | null>(null);
  const [updatingAll, setUpdatingAll] = useState(false);
  const asked = useRef(new Set<string>());
  const searchSeq = useRef(0);
  const panel = useRef<HTMLDivElement>(null);
  const comeBack = useRef<Step | null>(null);
  const moved = useRef(false);

  const loadInstalled = () =>
    appCall({ call: "store_installed" }).then(
      (r) => setInstalled(r as InstalledReply),
      (e: unknown) => {
        report("store_installed", e);
        setInstalled((i) => i ?? { apps: [], failed: ["all"], saved: [], web_apps: [], ready_apps: [] });
      },
    );
  const loadMade = () =>
    appCall({ call: "store_made_apps" }).then(
      (r) => setMade((r as { apps: MadeAppView[] }).apps),
      (e: unknown) => {
        report("store_made_apps", e);
        setMade((m) => m ?? []);
      },
    );
  const loadToday = () => {
    setToday(null);
    appCall({ call: "store_today" }).then(
      (r) => setToday({ ok: r as TodayReply }),
      (e: unknown) => setToday({ error: words(e) }),
    );
  };
  const loadList = (word: string, again?: boolean) => {
    if (asked.current.has(word) && !again) return;
    asked.current.add(word);
    setLists((l) => ({ ...l, [word]: null }));
    appCall({ call: "store_category", args: { category: word } }).then(
      (r) => setLists((l) => ({ ...l, [word]: { ok: r as CategoryReply } })),
      (e: unknown) => {
        // Asked for again the next time it is opened.
        asked.current.delete(word);
        setLists((l) => ({ ...l, [word]: { error: words(e) } }));
      },
    );
  };

  const loadCharts = (kind: ChartKind, again?: boolean) => {
    const key = `charts:${kind}`;
    if (asked.current.has(key) && !again) return;
    asked.current.add(key);
    setCharts((c) => ({ ...c, [kind]: null }));
    appCall({ call: "store_charts", args: { kind } }).then(
      (r) => setCharts((c) => ({ ...c, [kind]: { ok: r as ChartsReply } })),
      (e: unknown) => {
        asked.current.delete(key);
        setCharts((c) => ({ ...c, [kind]: { error: words(e) } }));
      },
    );
  };

  const loadEvents = (again?: boolean) => {
    if (asked.current.has("events") && !again) return;
    asked.current.add("events");
    setEvents(null);
    appCall({ call: "store_events" }).then(
      (r) => setEvents({ ok: r as EventsReply }),
      (e: unknown) => {
        asked.current.delete("events");
        setEvents({ error: words(e) });
      },
    );
  };

  // First open: read what is installed, get the list ready ("Getting the app
  // list…"), and then the pages made from it.
  useEffect(() => {
    void loadInstalled();
    void loadMade();
    appCall({ call: "store_refresh" })
      .catch((e: unknown) => report("store_refresh", e))
      .finally(() => {
        setReady(true);
        loadToday();
        appCall({ call: "store_picked" }).then(
          (r) => setPicked((r as { apps: EntryView[] }).apps),
          (e: unknown) => report("store_picked", e),
        );
        appCall({ call: "store_updates" }).then(
          (r) => setUpdates({ ok: r as UpdatesReply }),
          (e: unknown) => setUpdates({ error: words(e) }),
        );
      });
  }, []);

  const dropUpdate = (key: string) =>
    setUpdates((u) => (u && "ok" in u ? { ok: { ...u.ok, apps: u.ok.apps.filter((a) => sourceKey(a.source, a.id) !== key) } } : u));

  const ask = (key: string, action: Settled["action"], call: AppCall): void => {
    if (pendingRef.current !== null) return;
    pendingRef.current = key;
    setPending({ key, action, waiting: false });
    setNotice(null);
    appCall(call).then(
      (r) => {
        const a = r as { state: string; message: string };
        if (a.state === "waiting") {
          if (pendingRef.current === key) setPending({ key, action, waiting: true });
          return;
        }
        ended(key, action, "approved", a.message);
        void loadInstalled();
        void loadMade();
      },
      (e: unknown) => ended(key, action, "failed", words(e)),
    );
  };

  /** A question is over: say how, and go on with Update all. */
  const ended = (key: string, action: Settled["action"], how: Settled["how"], message: string) => {
    pendingRef.current = null;
    setPending(null);
    if (how === "approved" && action !== "install") dropUpdate(key);
    const q = queue.current;
    if (q === null) {
      setNotice({ text: message, bad: how === "failed" });
      return;
    }
    const done = q.left.shift();
    if (how === "failed" && done) q.bad.push({ name: done.name, why: message });
    // A no, or no answer, stops the rest: asking on would be nagging.
    if (q.left.length > 0 && how !== "declined" && how !== "expired") {
      next();
      return;
    }
    queue.current = null;
    setUpdatingAll(false);
    const [first, ...more] = q.bad;
    // One failure is said with its own reason, not with how the last app ended.
    if (first) setNotice({ text: `Not updated: ${q.bad.map((b) => b.name).join(", ")}. ${more.length === 0 ? first.why : "Please try again."}`, bad: true });
    else setNotice({ text: how === "approved" ? "Everything is updated." : message, bad: false });
  };

  const next = () => {
    const u = queue.current?.left[0];
    if (u) ask(sourceKey(u.source, u.id), "update", { call: "store_update", args: { source: u.source, id: u.id } });
  };
  const updateAll = () => {
    if (pendingRef.current !== null || !updates || !("ok" in updates) || updates.ok.apps.length === 0) return;
    queue.current = { left: [...updates.ok.apps], bad: [] };
    setUpdatingAll(true);
    next();
  };

  // How an approval ended. The handler is always this render's.
  const settled = useRef<(d: Settled) => void>(() => {});
  settled.current = (d) => {
    if (d.installed) setInstalled(d.installed);
    if (d.made) setMade(d.made.apps);
    ended(pendingRef.current ?? sourceKey(d.source ?? "made", d.id), d.action, d.how, d.message);
  };
  useEffect(
    () =>
      onHostEvent((event) => {
        const e = event as { event?: string; data?: Settled } | null;
        if (e?.event === "settled" && e.data) settled.current(e.data);
      }),
    [],
  );

  useEffect(() => {
    app.saveState(JSON.stringify({ tab, query }));
  }, [tab, query]);

  const view = steps[steps.length - 1]?.view ?? null;

  const go = (v: View) => {
    const el = document.activeElement;
    const from = el instanceof HTMLElement ? (el.dataset["open"] ?? null) : null;
    moved.current = true;
    comeBack.current = null;
    setNotice(null);
    setSteps((s) => [...s, { view: v, top: panel.current?.scrollTop ?? 0, from }]);
  };
  const back = () => {
    moved.current = true;
    comeBack.current = steps[steps.length - 1] ?? null;
    setNotice(null);
    setSteps((s) => s.slice(0, -1));
  };
  // A page opens at its top, on its heading; Back returns to where it was
  // left, on what opened it.
  useLayoutEffect(() => {
    if (!moved.current || !panel.current) return;
    moved.current = false;
    const to = comeBack.current;
    const opener = to?.from ? [...panel.current.querySelectorAll<HTMLElement>("[data-open]")].find((e) => e.dataset["open"] === to.from) : undefined;
    (opener ?? panel.current.querySelector<HTMLElement>("h1"))?.focus({ preventScroll: true });
    panel.current.scrollTop = to?.top ?? 0;
  }, [steps, tab]);

  const pickTab = (t: Tab) => {
    setTab(t);
    setSteps([]);
    setNotice(null);
    if (panel.current) panel.current.scrollTop = 0;
  };

  const search = (q: string) => {
    const seq = ++searchSeq.current;
    setFound(null);
    appCall({ call: "store_search", args: { query: q } }).then(
      (r) => {
        if (seq === searchSeq.current) setFound({ ok: r as SearchReply });
      },
      (e: unknown) => {
        if (seq === searchSeq.current) setFound({ error: words(e) });
      },
    );
  };
  const submit = (e: Event) => {
    e.preventDefault();
    const q = query.trim();
    if (q === "") return;
    search(q);
    // There is one list of results: a new search takes the old one's place,
    // so Back never leads to a search whose results are gone.
    const at = steps.findIndex((s) => s.view.kind === "search");
    if (at < 0) {
      go({ kind: "search", query: q });
      return;
    }
    moved.current = true;
    comeBack.current = null;
    setNotice(null);
    setSteps([...steps.slice(0, at), { ...steps[at]!, view: { kind: "search", query: q } }]);
  };

  const here = new Map((installed?.apps ?? []).map((a) => [sourceKey(a.source, a.id), a]));
  const newer = new Map((updates && "ok" in updates ? updates.ok.apps : []).map((u) => [sourceKey(u.source, u.id), u]));

  const state: StoreState = {
    ready,
    pending,
    installed,
    here,
    newer,
    updates,
    today,
    picked: picked.filter((a) => !here.has(sourceKey(a.source, a.id))),
    lists,
    charts,
    events,
    chart,
    made,
    saved: new Set((installed?.saved ?? []).map((a) => sourceKey(a.source, a.id))),
    updatingAll,
    ask,
    updateAll,
    loadToday,
    loadList,
    loadCharts,
    loadEvents,
    show: (t) => {
      // The link is gone with its page: the focus goes to the new one's heading.
      moved.current = true;
      comeBack.current = null;
      pickTab(t);
    },
    setChart,
    launch: (source, id) => {
      setNotice(null);
      appCall({ call: "store_open", args: { source, id } }).catch((e: unknown) => setNotice({ text: words(e), bad: true }));
    },
    save: (entry, on) => {
      if (!isSource(entry.source)) return;
      setNotice(null);
      appCall({ call: "store_save", args: { source: entry.source, id: entry.id, on } }).then(
        (r) => setInstalled((i) => (i ? { ...i, saved: (r as { saved: EntryView[] }).saved } : i)),
        (e: unknown) => setNotice({ text: words(e), bad: true }),
      );
    },
    open: (entry, row = null) => {
      if (entry.source === "made") go({ kind: "made" });
      else if (entry.source === "web") go({ kind: "websites" });
      else go({ kind: "app", entry, row });
    },
    go,
    back,
    setWeb: (web) => setInstalled((i) => ({ apps: [], failed: [], saved: [], ...i, ...web })),
  };

  const page = () => {
    switch (view?.kind) {
      case "app":
        return (
          <AppPage
            entry={view.entry}
            row={view.row}
            // Another source of the same app is the same step, so the choice keeps the focus.
            onSource={(entry) => setSteps((s) => [...s.slice(0, -1), { ...s[s.length - 1]!, view: { ...view, entry } }])}
          />
        );
      case "event":
        return <EventPage event={view.event} />;
      case "search":
        return <Search query={view.query} found={found} again={() => search(view.query)} />;
      case "list":
        return (
          <>
            <h1 tabIndex={-1}>{view.label}</h1>
            <List word={view.word} label={view.label} />
          </>
        );
      case "made":
        return <MadeApps />;
      case "websites":
        return <WebApps apps={installed?.web_apps ?? null} ready={installed?.ready_apps ?? []} onChange={state.setWeb} />;
      default:
        return tab === "today" ? <Today /> : tab === "games" ? <Games /> : tab === "apps" ? <Apps /> : tab === "events" ? <Events /> : tab === "charts" ? <Charts /> : <Library />;
    }
  };

  return (
    <StoreContext.Provider value={state}>
      <main class="store">
        <header class="top">
          <Tabs tab={tab} updates={newer.size} onPick={pickTab} />
          <form class="searchbar" role="search" onSubmit={submit}>
            <input
              type="search"
              aria-label="Search for apps"
              maxLength={100}
              placeholder="Games and apps"
              value={query}
              autocomplete="off"
              data-pap-key="store.query"
              onInput={(e) => setQuery((e.currentTarget as HTMLInputElement).value)}
            />
            <button type="submit" class="btn" data-pap-key="store.search">
              Search
            </button>
          </form>
        </header>
        <div class="told">
          {ready ? null : (
            <p class="hint" role="status">
              Getting the app list…
            </p>
          )}
          {notice !== null ? (
            <p class={notice.bad ? "notice error" : "notice"} role={notice.bad ? "alert" : "status"} data-part="notice">
              {notice.text}
            </p>
          ) : null}
        </div>
        <div class="body" id="store-panel" role="tabpanel" aria-labelledby={`store-tab-${tab}`} ref={panel}>
          {view !== null ? (
            <button type="button" class="back" data-pap-key="store.back" onClick={back}>
              <span aria-hidden="true">‹ </span>
              Back
            </button>
          ) : null}
          <div key={view === null ? tab : `${steps.length}:${view.kind}`} class="page">
            {page()}
          </div>
        </div>
      </main>
    </StoreContext.Provider>
  );
}

startApp((app) => <Store app={app} />, { look: "light" });
