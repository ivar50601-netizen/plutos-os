// The Apps grid's other way to open (board LaunchSide "Or slide it in from
// the side, over your work"): the dock's All apps slides a white panel in at
// the left of the screen, over the windows, with nothing laid over the rest
// of the screen. The host loads the grid's page with `?side=1` for it
// (desktop/shell/src/surfaces/appsgrid.rs).
// - "Find an app" has the focus as it opens, so typing finds an app at once,
//   the grid's own way (findApps); Return opens the first one found.
// - The apps in the board's groups: Work, Pictures and music, Internet and
//   Tools, each app only when it is installed; any other app (made, web, or
//   one the groups don't name) in "More apps" at the end. The ready-made web
//   apps are in Internet.
// - Pointing at a row or giving it the keyboard shows its card beside the
//   panel (the card under each "with a preview" board): the name, one line
//   on what it does, the "In the dock" switch (apps_pin, as the grid's pin)
//   and Open. The boards' live preview of the app's window above the card is
//   not drawn: there are no live previews.
// - Up and Down move through the rows (Up from the first goes back to the
//   field), Home and End to the first and last; Return or Space opens.
// - At its foot, "All apps" opens the whole grid (the same page, its other
//   way) and "Get more" the App store (only when it is installed).
// - Esc (the host sees it first), a press outside the panel and its card, or
//   opening an app closes it.
// App names and what is typed are outside text: text nodes only.
import type { RefObject } from "preact";
import { useLayoutEffect, useRef, useState } from "preact/hooks";
import "./side.css";
import type { AppGridItem } from "../../gen/AppGridItem";
import { AppIcon, appIconKey } from "@plutos/app/components/AppIcon";

/** The board's groups, in its order, by the apps' desktop ids (without
 * ".desktop"). An app that isn't installed is left out. */
export const SIDE_GROUPS: readonly { id: string; title: string; apps: readonly string[] }[] = [
  { id: "work", title: "Work", apps: ["org.pikkoos.Files", "org.pikkoos.Office", "org.pikkoos.Notes", "org.pikkoos.Viewer"] },
  { id: "pictures", title: "Pictures and music", apps: ["org.pikkoos.Photos", "org.pikkoos.Camera", "org.pikkoos.Music", "org.pikkoos.Video"] },
  {
    id: "internet",
    title: "Internet",
    apps: [
      "org.pikkoos.Browser",
      "org.pikkoos.News",
      // The ready-made web apps (desktop/apps/webapps/src/ready.rs), by name.
      "org.pikkoos.WebApp.GitHub",
      "org.pikkoos.WebApp.Gmail",
      "org.pikkoos.WebApp.GoogleCalendar",
      "org.pikkoos.WebApp.GoogleDrive",
      "org.pikkoos.WebApp.Wikipedia",
      "org.pikkoos.WebApp.YouTube",
    ],
  },
  { id: "tools", title: "Tools", apps: ["org.pikkoos.Calculator", "org.pikkoos.Terminal", "org.pikkoos.AppStore", "org.pikkoos.Settings"] },
];

/** Every other installed app goes here. */
export const MORE_APPS = "More apps";

/** The card's one line on what an app does, word for word from the boards.
 * A ready-made web app's says whose website it is. Any other app shows no
 * line. */
export const WHAT_IT_DOES: Readonly<Record<string, string>> = {
  "org.pikkoos.Files": "Look at your files and folders",
  "org.pikkoos.Office": "Write documents, work with numbers and make presentations",
  "org.pikkoos.Notes": "Write things down",
  "org.pikkoos.Viewer": "Look at a page of text",
  "org.pikkoos.Photos": "Look after your pictures",
  "org.pikkoos.Camera": "Take a photo or record a video",
  "org.pikkoos.Music": "Play your music",
  "org.pikkoos.Browser": "Look at websites",
  "org.pikkoos.News": "Read stories from the sites you choose",
  "org.pikkoos.Calculator": "Do sums and convert units",
  "org.pikkoos.Terminal": "Type commands to your computer",
  "org.pikkoos.AppStore": "Find and install apps",
  "org.pikkoos.Settings": "Change how your computer looks and works",
  "org.pikkoos.Video": "Play a video",
  "org.pikkoos.WebApp.GitHub": "GitHub's website, as an app",
  "org.pikkoos.WebApp.Gmail": "Google's website for email, as an app",
  "org.pikkoos.WebApp.GoogleCalendar": "Google's website for your calendar, as an app",
  "org.pikkoos.WebApp.GoogleDrive": "Google's website for your files, as an app",
  "org.pikkoos.WebApp.Wikipedia": "The Wikimedia Foundation's website, as an app",
  "org.pikkoos.WebApp.YouTube": "Google's website for videos, as an app",
};

const stem = (desktopId: string) => desktopId.replace(/\.desktop$/, "");

/** What an app does, or null for an app the boards don't describe. */
export function whatItDoes(desktopId: string): string | null {
  const s = stem(desktopId);
  return Object.hasOwn(WHAT_IT_DOES, s) ? WHAT_IT_DOES[s]! : null;
}

export type SideGroup = { id: string; title: string; apps: AppGridItem[] };

/** The installed apps in the board's groups, then "More apps" for the rest
 * (in the order the host listed them). Empty groups are left out. */
export function sideGroups(installed: AppGridItem[]): SideGroup[] {
  const byStem = new Map<string, AppGridItem>();
  for (const a of installed) if (!byStem.has(stem(a.desktop_id))) byStem.set(stem(a.desktop_id), a);
  const used = new Set<string>();
  const groups: SideGroup[] = SIDE_GROUPS.map((g) => ({
    id: g.id,
    title: g.title,
    apps: g.apps.flatMap((id) => {
      const a = byStem.get(id);
      if (!a || used.has(a.desktop_id)) return [];
      used.add(a.desktop_id);
      return [a];
    }),
  }));
  const more = installed.filter((a) => {
    if (used.has(a.desktop_id)) return false;
    used.add(a.desktop_id);
    return true;
  });
  return [...groups, { id: "more", title: MORE_APPS, apps: more }].filter((g) => g.apps.length > 0);
}

/** The magnifier in the field (the board's own drawing). */
function SearchGlyph() {
  return (
    <svg
      class="side-glyph"
      width="16"
      height="16"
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

interface Props {
  /** Every installed app: built-in, then made, then web. */
  installed: AppGridItem[];
  /** The App store is installed ("Get more" shows). */
  store: boolean;
  query: string;
  setQuery: (q: string) => void;
  /** The apps the query finds (the grid's findApps), when finding. */
  found: AppGridItem[];
  findRef: RefObject<HTMLInputElement | null>;
  launch: (desktopId: string) => void;
  /** Pins to the dock; `null` while no dock shows (no switch then). */
  setPinned: ((app: AppGridItem, on: boolean) => void) | null;
  /** The whole grid, on this page. */
  allApps: () => void;
  getMore: () => void;
  close: () => void;
  notice: string;
}

export function SidePanel(p: Props) {
  const finding = p.query.trim() !== "";
  const groups: SideGroup[] = finding ? (p.found.length > 0 ? [{ id: "found", title: "", apps: p.found }] : []) : sideGroups(p.installed);
  const rows = groups.flatMap((g) => g.apps);
  // The row whose card shows (pointed at last, or with the keyboard), and
  // the row Tab comes back to.
  const [cardId, setCardId] = useState<string | null>(null);
  const [stop, setStop] = useState<string | null>(null);
  const [cardTop, setCardTop] = useState(0);
  const panelRef = useRef<HTMLElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const card = rows.find((a) => a.desktop_id === cardId) ?? null;
  const tabStop = rows.some((a) => a.desktop_id === stop) ? stop : (rows[0]?.desktop_id ?? null);

  // The card sits beside its row, as far down the screen as it fits.
  useLayoutEffect(() => {
    const panel = panelRef.current;
    const box = cardRef.current;
    if (!panel || !box || !cardId) return;
    const row = panel.querySelector<HTMLElement>(`.side-row[data-id="${CSS.escape(cardId)}"]`);
    if (!row) return;
    const pr = panel.getBoundingClientRect();
    const rr = row.getBoundingClientRect();
    const h = box.offsetHeight;
    const want = rr.top + rr.height / 2 - h / 2 - pr.top;
    const most = window.innerHeight - 16 - h - pr.top;
    setCardTop(Math.max(0, Math.min(want, most)));
  }, [cardId, p.query, rows.length]);

  const setQuery = (q: string) => {
    setCardId(null);
    p.setQuery(q);
  };

  const rowEls = () => Array.from(panelRef.current?.querySelectorAll<HTMLElement>(".side-row") ?? []);

  const keys = (e: KeyboardEvent) => {
    const t = e.target;
    if (!(t instanceof HTMLElement)) return;
    if (t === p.findRef.current) {
      if (e.key === "Enter") {
        // Return opens the first app found.
        e.preventDefault();
        const first = p.found[0];
        if (finding && first) p.launch(first.desktop_id);
      } else if (e.key === "ArrowDown") {
        const first = rowEls()[0];
        if (first) {
          e.preventDefault();
          first.focus();
        }
      }
      return;
    }
    if (!t.classList.contains("side-row")) return;
    const all = rowEls();
    const i = all.indexOf(t);
    let next: HTMLElement | undefined;
    if (e.key === "ArrowDown") next = all[i + 1];
    else if (e.key === "ArrowUp") next = i === 0 ? (p.findRef.current ?? undefined) : all[i - 1];
    else if (e.key === "Home") next = all[0];
    else if (e.key === "End") next = all.at(-1);
    else return;
    e.preventDefault();
    next?.focus();
  };

  const row = (app: AppGridItem) => {
    const chosen = app.desktop_id === cardId;
    return (
      <li key={app.desktop_id}>
        <button
          type="button"
          class={chosen ? "side-row chosen" : "side-row"}
          data-id={app.desktop_id}
          tabIndex={app.desktop_id === tabStop ? 0 : -1}
          aria-describedby={chosen && whatItDoes(app.desktop_id) ? "side-card-line" : undefined}
          onPointerEnter={() => setCardId(app.desktop_id)}
          onFocus={() => {
            setCardId(app.desktop_id);
            setStop(app.desktop_id);
          }}
          onClick={() => p.launch(app.desktop_id)}
        >
          <AppIcon class="side-icon" name={app.name} icon={appIconKey(app.desktop_id)} />
          <span class="side-name" dir="auto">
            {app.name}
          </span>
        </button>
      </li>
    );
  };

  const first = p.found[0];
  const line = card ? whatItDoes(card.desktop_id) : null;

  return (
    <main class="side-page" aria-label="Apps">
      <div class="side-catcher" onPointerDown={p.close} />
      <section ref={panelRef} class="side" role="dialog" aria-modal="true" aria-label="App list" onKeyDown={keys}>
        <div class="side-find">
          <SearchGlyph />
          <input
            ref={p.findRef}
            id="side-find"
            class="side-field"
            type="text"
            role="searchbox"
            aria-label="Find an app"
            placeholder="Find an app"
            autocomplete="off"
            spellcheck={false}
            value={p.query}
            onFocus={() => setCardId(null)}
            onInput={(e) => setQuery(e.currentTarget.value)}
          />
        </div>

        <div class="side-list">
          {groups.map((g) =>
            g.id === "found" ? (
              <ul key="found" class="side-rows" aria-label="Apps found">
                {g.apps.map(row)}
              </ul>
            ) : (
              <div key={g.id} class={`side-group ${g.id}`} role="group" aria-labelledby={`side-h-${g.id}`}>
                <h2 id={`side-h-${g.id}`} class="side-label">
                  {g.title}
                </h2>
                <ul class="side-rows">{g.apps.map(row)}</ul>
              </div>
            ),
          )}
          <p class="side-count" role="status">
            {finding &&
              (first ? (
                <>
                  {p.found.length === 1 ? "1 app" : `${p.found.length} apps`}. Press Return to open <bdi>{first.name}</bdi>.
                </>
              ) : (
                <>
                  No apps match “<bdi>{p.query.trim()}</bdi>”.
                </>
              ))}
          </p>
        </div>

        {card && (
          <div ref={cardRef} class="side-card" role="group" aria-labelledby="side-card-name" style={{ top: `${cardTop}px` }}>
            <AppIcon class="card-icon" name={card.name} icon={appIconKey(card.desktop_id)} />
            <div class="card-words">
              <p id="side-card-name" class="card-name" dir="auto">
                {card.name}
              </p>
              {line && (
                <p id="side-card-line" class="card-line">
                  {line}
                </p>
              )}
            </div>
            {p.setPinned && (
              <button
                type="button"
                class="card-dock"
                role="switch"
                aria-checked={card.pinned ? "true" : "false"}
                onClick={() => p.setPinned?.(card, !card.pinned)}
              >
                <span class="card-dock-word">In the dock</span>
                <span class="card-track" aria-hidden="true">
                  <span class="card-knob" />
                </span>
              </button>
            )}
            <button type="button" class="card-open" aria-label={`Open ${card.name}`} onClick={() => p.launch(card.desktop_id)}>
              Open
            </button>
          </div>
        )}

        <p class="side-notice" role="status">
          {p.notice}
        </p>

        <div class="side-foot">
          <button type="button" class="side-all" onClick={p.allApps}>
            All apps
          </button>
          {p.store && (
            <button type="button" class="side-more" onClick={p.getMore}>
              Get more
            </button>
          )}
        </div>
      </section>
    </main>
  );
}
