// The launchpad (boards LaunchAll "Every app, over your wallpaper" and
// LaunchFind "Type to find one"), opened by the command bar's "Apps", the
// home's All apps, or the side panel's All apps. The dock's All apps opens
// this page its other way, as the side panel (`?side=1`, board LaunchSide:
// side.tsx). The wallpaper stays in view under a navy tint; Esc
// closes it (the host sees Esc first and closes it from anywhere), and so
// does a press on the tint itself.
// - "Apps", a white search pill ("Find an app") and "Get more apps" (only
//   when the App Store is installed).
// - Sections: "Built in" (the apps Pikko ships), "Made by you" and "From the
//   web" (only when they have apps: agentd phase 2). An empty section is not
//   drawn at all.
// - Typing in the pill shows only the apps whose name, or a word in it,
//   starts with what is typed (whole names first, each by name), and says
//   how many and what Return opens: "2 apps. Press Return to open
//   Calculator." Return opens the first one.
// - Each app is a tile: Open (the tile itself) starts it and the grid closes.
//   Pointing at a tile or moving the focus into it shows a small white card
//   under its name with the pin switch ("Pin {name} to the dock"), which
//   writes the dock's pinned apps, and Remove (made and web apps only, never
//   built-in ones), which asks first. The pin switch (and the side panel's
//   "In the dock") shows only while the host says a dock shows
//   (`dock_shown`); beside the conversation home there is none.
// - The arrow keys move between tiles; Down from the pill goes to the first
//   tile and Up from the top row back to the pill.
// App names and what is typed are outside text: text nodes only.
import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import { startMotion } from "../../lib/motion";
import { usePresence } from "../../lib/presence";
import "./appsgrid.css";
import { call, on, startShellProvider } from "../../lib/bridge";
import type { AppGridItem } from "../../gen/AppGridItem";
import { AppIcon, appIconKey } from "@plutos/app/components/AppIcon";
import { Button } from "@plutos/app/components/Button";
import { SidePanel } from "./side";

export const APP_STORE_ID = "org.pikkoos.AppStore.desktop";

/** Opened as the side panel (the dock's All apps): the host adds this to the
 * page's address (desktop/shell/src/surfaces/appsgrid.rs, SIDE_QUERY). */
const OPENS_AT_SIDE = new URLSearchParams(location.search).get("side") === "1";

/** The remove question, in the exact words. */
export function removeQuestion(name: string): string {
  return `Remove ${name}? Your other apps stay as they are.`;
}

/** Folded for finding: no case, no accents. */
function fold(s: string): string {
  return s.normalize("NFD").replace(/\p{M}/gu, "").toLocaleLowerCase();
}

/** How well `name` is found by `query`: 0 when the name starts with what was
 * typed, 1 when one of its words does ("st" finds App store), null when
 * neither ("ca" finds Calculator and Camera, not Notes). */
export function match(name: string, query: string): 0 | 1 | null {
  const q = fold(query.trim());
  const n = fold(name);
  if (n.startsWith(q)) return 0;
  return n.split(/[\s\-_.]+/).some((w) => w.startsWith(q)) ? 1 : null;
}

const byName = new Intl.Collator(undefined, { sensitivity: "base", numeric: true });

/** The apps found: names that start with what was typed first, then names
 * with a word that does, each in the order of their names (the board's
 * "ca": Calculator, then Camera). */
export function findApps<T extends { app: { name: string } }>(all: T[], query: string): T[] {
  return all
    .flatMap((f) => {
      const m = match(f.app.name, query);
      return m === null ? [] : [{ f, m }];
    })
    .sort((a, b) => a.m - b.m || byName.compare(a.f.app.name, b.f.app.name))
    .map(({ f }) => f);
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

type Section = { id: string; title: string; apps: AppGridItem[]; removable: boolean };
type Found = { app: AppGridItem; removable: boolean };

/** The next tile in `dir` from `from`: the nearest one in that direction (rows for up and down, the
 * same row for left and right), so it works across sections and any width. */
function neighbour(from: HTMLElement, dir: "left" | "right" | "up" | "down"): HTMLElement | null {
  const all = Array.from(document.querySelectorAll<HTMLElement>(".open"));
  const a = from.getBoundingClientRect();
  const cx = a.left + a.width / 2;
  const cy = a.top + a.height / 2;
  let best: HTMLElement | null = null;
  let bestScore = Infinity;
  for (const el of all) {
    if (el === from) continue;
    const r = el.getBoundingClientRect();
    const x = r.left + r.width / 2;
    const y = r.top + r.height / 2;
    const sameRow = Math.abs(y - cy) < a.height / 2;
    let score: number;
    if (dir === "left" || dir === "right") {
      const dx = dir === "right" ? x - cx : cx - x;
      if (!sameRow || dx <= 0) continue;
      score = dx;
    } else {
      const dy = dir === "down" ? y - cy : cy - y;
      if (sameRow || dy <= 0) continue;
      score = dy * 1000 + Math.abs(x - cx);
    }
    if (score < bestScore) {
      bestScore = score;
      best = el;
    }
  }
  return best;
}

/** The magnifier in the pill (the board's own drawing). */
function SearchGlyph() {
  return (
    <svg
      class="find-glyph"
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14z" />
      <path d="M16.2 16.2L21 21" />
    </svg>
  );
}

/** What the find line says: how many were found and what Return opens. */
function FoundLine({ found, query }: { found: Found[]; query: string }) {
  const first = found[0];
  if (!first) {
    return (
      <>
        No apps match “<bdi>{query.trim()}</bdi>”.
      </>
    );
  }
  return (
    <>
      {found.length === 1 ? "1 app" : `${found.length} apps`}. Press Return to open <bdi>{first.app.name}</bdi>.
    </>
  );
}

function AppsGrid() {
  const [builtin, setBuiltin] = useState<AppGridItem[]>([]);
  const [made, setMade] = useState<AppGridItem[]>([]);
  const [web, setWeb] = useState<AppGridItem[]>([]);
  const [store, setStore] = useState(false);
  const [loaded, setLoaded] = useState(false);
  /** A dock shows (the host's `dock_shown`): only then are the pin switches offered. */
  const [dockShown, setDockShown] = useState(false);
  const [notice, setNotice] = useState("");
  const [query, setQuery] = useState("");
  // The side panel until its All apps opens the whole grid, here on the page.
  const [side, setSide] = useState(OPENS_AT_SIDE);
  const [removing, setRemoving] = useState<AppGridItem | null>(null);
  // The question stays drawn (as `leaving`) while its exit plays.
  const askPresence = usePresence(removing !== null);
  const keptRemoving = useRef<AppGridItem | null>(null);
  if (removing) keptRemoving.current = removing;
  const askShown = removing ?? (askPresence.leaving ? keptRemoving.current : null);
  const findRef = useRef<HTMLInputElement>(null);
  const notNowRef = useRef<HTMLButtonElement>(null);
  const returnTo = useRef<string | null>(null);

  const close = () => void call({ call: "surface_close" }).catch(() => undefined);

  useEffect(() => {
    const offs = [
      on("apps_grid", (d) => {
        setBuiltin(d.builtin);
        setMade(d.made);
        setWeb(d.web);
        setStore(d.store);
        setLoaded(true);
      }),
      on("dock_shown", (d) => setDockShown(d.on)),
    ];
    call({ call: "surface_ready" }).catch(() => undefined);
    return () => offs.forEach((off) => off());
  }, []);

  // The pill (the side panel's or the grid's) has the focus as it opens, so
  // typing finds an app at once; a screen reader says "Apps" (the page) and
  // "Find an app".
  useEffect(() => {
    findRef.current?.focus();
  }, [side]);

  /** Esc closes the question first (the host closes the whole grid itself,
   * from anywhere). */
  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      if (removing) closeAsk();
      else close();
    };
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  }, [removing]);

  useEffect(() => {
    if (removing) notNowRef.current?.focus();
  }, [removing]);

  const closeAsk = () => {
    setRemoving(null);
    const sel = returnTo.current;
    returnTo.current = null;
    if (sel) window.setTimeout(() => document.querySelector<HTMLElement>(sel)?.focus(), 0);
  };

  const launch = (desktopId: string) => {
    setNotice("");
    call({ call: "apps_launch", args: { desktop_id: desktopId } }).catch((e: unknown) => setNotice(message(e)));
  };

  const setPinned = (app: AppGridItem, on: boolean) => {
    const apply = (list: AppGridItem[]) => list.map((a) => (a.desktop_id === app.desktop_id ? { ...a, pinned: on } : a));
    setNotice("");
    setBuiltin(apply);
    setMade(apply);
    setWeb(apply);
    call({ call: "apps_pin", args: { desktop_id: app.desktop_id, on } }).catch((e: unknown) => {
      const undo = (list: AppGridItem[]) => list.map((a) => (a.desktop_id === app.desktop_id ? { ...a, pinned: !on } : a));
      setBuiltin(undo);
      setMade(undo);
      setWeb(undo);
      setNotice(message(e));
    });
  };

  const askRemove = (app: AppGridItem) => {
    returnTo.current = `[data-remove="${CSS.escape(app.desktop_id)}"]`;
    setRemoving(app);
  };

  const remove = () => {
    const app = removing;
    if (!app) return;
    closeAsk();
    setNotice("");
    call({ call: "apps_remove", args: { id: app.desktop_id } }).catch((e: unknown) => setNotice(message(e)));
  };

  const sections: Section[] = [
    { id: "builtin", title: "Built in", apps: builtin, removable: false },
    { id: "made", title: "Made by you", apps: made, removable: true },
    { id: "web", title: "From the web", apps: web, removable: true },
  ].filter((s) => s.apps.length > 0);

  const finding = query.trim() !== "";
  const found: Found[] = finding ? findApps(sections.flatMap((s) => s.apps.map((app) => ({ app, removable: s.removable }))), query) : [];

  if (side) {
    return (
      <SidePanel
        installed={[...builtin, ...made, ...web]}
        store={store}
        query={query}
        setQuery={setQuery}
        found={found.map((f) => f.app)}
        findRef={findRef}
        launch={launch}
        setPinned={dockShown ? setPinned : null}
        allApps={() => {
          setNotice("");
          setQuery("");
          setSide(false);
        }}
        getMore={() => launch(APP_STORE_ID)}
        close={close}
        notice={notice}
      />
    );
  }

  const keys = (e: KeyboardEvent) => {
    const t = e.target;
    if (!(t instanceof HTMLElement)) return;
    if (t === findRef.current) {
      if (e.key === "Enter") {
        // Return opens the first app found.
        e.preventDefault();
        const first = found[0];
        if (first) launch(first.app.desktop_id);
      } else if (e.key === "ArrowDown") {
        const first = document.querySelector<HTMLElement>(".open");
        if (first) {
          e.preventDefault();
          first.focus();
        }
      }
      return;
    }
    if (!t.classList.contains("open")) return;
    const dir = ({ ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" } as const)[
      e.key as "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown"
    ];
    if (!dir) return;
    e.preventDefault();
    const next = neighbour(t, dir);
    if (next) next.focus();
    else if (dir === "up") findRef.current?.focus();
  };

  /** A press on the tint itself, away from every app, word and control,
   * closes the grid, as a click outside any other panel does. */
  const pressed = (e: PointerEvent) => {
    const t = e.target;
    if (!(t instanceof Element)) return;
    if (t.closest("button, input, h1, h2, .cell, .find, .count, .notice, .empty")) return;
    close();
  };

  const tile = (app: AppGridItem, removable: boolean) => (
    <li key={app.desktop_id} class="cell">
      <button type="button" class="open" onClick={() => launch(app.desktop_id)}>
        <AppIcon class="icon" name={app.name} icon={appIconKey(app.desktop_id)} />
        <span class="name" dir="auto">
          {app.name}
        </span>
      </button>
      {/* Only with something in it: with no dock, a built-in app has no card. */}
      {(dockShown || removable) && (
        <div class="cell-actions">
          {dockShown && (
            <button
              type="button"
              class="pin"
              role="switch"
              aria-checked={app.pinned ? "true" : "false"}
              aria-label={`Pin ${app.name} to the dock`}
              onClick={() => setPinned(app, !app.pinned)}
            >
              <span class="pin-word">Dock</span>
              <span class="pin-track" aria-hidden="true">
                <span class="pin-knob" />
              </span>
            </button>
          )}
          {removable && (
            <button type="button" class="remove" data-remove={app.desktop_id} aria-label={`Remove ${app.name}`} onClick={() => askRemove(app)}>
              Remove
            </button>
          )}
        </div>
      )}
    </li>
  );

  const sectionView = (s: Section) => (
    <section key={s.id} class={`group ${s.id}`} aria-labelledby={`h-${s.id}`}>
      <h2 id={`h-${s.id}`}>{s.title}</h2>
      <ul class="grid">{s.apps.map((app) => tile(app, s.removable))}</ul>
    </section>
  );
  const builtinSection = sections.find((s) => s.id === "builtin");
  // "Made by you" and "From the web" sit side by side when both have apps.
  const others = sections.filter((s) => s.id !== "builtin");

  return (
    <>
      <main class={finding ? "apps finding" : "apps"} aria-label="Apps" onKeyDown={keys} onPointerDown={pressed}>
        <div class="top">
          <h1>Apps</h1>
          <div class="find">
            <SearchGlyph />
            <input
              ref={findRef}
              id="find"
              class="find-field"
              type="text"
              role="searchbox"
              aria-label="Find an app"
              placeholder="Find an app"
              autocomplete="off"
              spellcheck={false}
              value={query}
              onInput={(e) => setQuery(e.currentTarget.value)}
            />
          </div>
          {store && !finding && (
            <button type="button" class="more" onClick={() => launch(APP_STORE_ID)}>
              Get more apps
            </button>
          )}
        </div>

        {finding ? (
          found.length > 0 && (
            <ul class="found" aria-label="Apps found">
              {found.map((f) => tile(f.app, f.removable))}
            </ul>
          )
        ) : (
          <>
            {builtinSection && sectionView(builtinSection)}
            {others.length > 0 && <div class={others.length === 2 ? "others both" : "others"}>{others.map(sectionView)}</div>}
            {loaded && sections.length === 0 && <p class="empty">No apps are installed yet.</p>}
          </>
        )}

        <p class="count" role="status">
          {finding && <FoundLine found={found} query={query} />}
        </p>

        <p class="notice" role="status">
          {notice}
        </p>
      </main>

      {askShown && (
        <div
          key={askPresence.opens}
          class={askPresence.leaving ? "veil leaving" : "veil"}
          inert={askPresence.leaving}
          onPointerDown={(e) => {
            if (e.target === e.currentTarget) closeAsk();
          }}
        >
          <div class="ask" role="alertdialog" aria-modal="true" aria-labelledby="ask-text">
            <p id="ask-text" class="ask-text" dir="auto">
              {removeQuestion(askShown.name)}
            </p>
            <div class="actions">
              <Button primary onClick={remove}>
                Remove
              </Button>
              <Button btnRef={notNowRef} onClick={closeAsk}>
                Not now
              </Button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

// Opens and closes with the host: see lib/motion.ts.
startMotion();
const root = document.getElementById("root");
if (root) render(<AppsGrid />, root);
// What the app grid shows, for the assistant to read (see-only).
startShellProvider("appgrid");
