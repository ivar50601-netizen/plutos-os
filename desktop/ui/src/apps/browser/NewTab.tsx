// The new tab page, in the chrome where the page would be: a big search
// field, the person's own sites, and the pages they read last. The host's
// browser_start answers from this computer's history and bookmarks only, and
// nothing is fetched: a site's tile is its first letter. The words typed go
// where the address bar's go (browser_navigate). A private window shows what
// it keeps instead, and never asks for either list.
// The sites and pages are data-pap-secure: the assistant is told that
// something is there, never what, as with the title of a tab on a site the
// person didn't allow (Tabs.tsx).
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { BrowserStart } from "../../gen/apps/BrowserStart";
import { appCall } from "@plutos/app/appbridge";
import { Suggestions, inputOf, optionId, useSuggestions } from "./Suggestions";

const NOTHING: BrowserStart = { sites: [], reading: [] };
const LIST_ID = "browser-start-suggestions";
const DAY = 24 * 60 * 60 * 1000;

/** The tiles' colours (browser.css); white reads on each. */
const TILES = ["brand", "orange", "teal", "purple", "magenta", "blue"] as const;

function asStart(v: unknown): BrowserStart {
  const s = v as Partial<BrowserStart> | null;
  return s && Array.isArray(s.sites) && Array.isArray(s.reading) ? { sites: s.sites, reading: s.reading } : NOTHING;
}

/** "today", "yesterday", a weekday within the week, then the date. */
export function readWhen(at: number, now: number): string {
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  if (at >= midnight) return "today";
  if (at >= midnight - DAY) return "yesterday";
  const d = new Date(at);
  if (at >= midnight - 6 * DAY) return d.toLocaleDateString(undefined, { weekday: "long" });
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

const letterOf = (name: string) => [...name.trim()][0]?.toLocaleUpperCase() ?? "";

/** The big field: what is typed opens in this tab, as in the address bar. */
function BigSearch({ onOpen }: { onOpen: (input: string) => void }) {
  const [text, setText] = useState("");
  const [active, setActive] = useState(-1);
  // Escape closes the list and keeps the words; typing opens it again.
  const [closed, setClosed] = useState(false);
  const items = useSuggestions(text);
  const open = items.length > 0 && !closed;
  // Before the next key can arrive, as in the address bar.
  useLayoutEffect(() => setActive(-1), [items]);

  return (
    <div class="br-big" role="search">
      <div class="br-big-field">
        <svg class="br-icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
          <path d="M11 5a6 6 0 1 0 0 12 6 6 0 0 0 0-12zM16 16l4 4" />
        </svg>
        <input
          type="text"
          class="br-input"
          role="combobox"
          aria-label="Search the web"
          data-pap-key="browser.search"
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={open ? LIST_ID : undefined}
          aria-activedescendant={open && active >= 0 ? optionId(active, LIST_ID) : undefined}
          placeholder="Search or type an address"
          spellcheck={false}
          autoComplete="off"
          autoCapitalize="off"
          value={text}
          onInput={(e) => {
            setText(e.currentTarget.value);
            setActive(-1);
            setClosed(false);
          }}
          onBlur={() => setClosed(true)}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              if (!open) return;
              e.preventDefault();
              const n = items.length;
              setActive((a) => (e.key === "ArrowDown" ? (a + 1) % n : a <= 0 ? n - 1 : a - 1));
            } else if (e.key === "Enter") {
              e.preventDefault();
              const s = open && active >= 0 ? items[active] : undefined;
              const input = s ? inputOf(s) : text.trim();
              if (input) onOpen(input);
            } else if (e.key === "Escape" && open) {
              e.preventDefault();
              setActive(-1);
              setClosed(true);
            }
          }}
        />
      </div>
      {open ? <Suggestions id={LIST_ID} items={items} active={active} onPick={(s) => onOpen(inputOf(s))} /> : null}
    </div>
  );
}

function PrivateStart() {
  return (
    <section class="br-start br-start-private" aria-labelledby="br-private-title">
      <h1 id="br-private-title">Private window</h1>
      <p>
        Plutos forgets the pages you open here when you close the window. The assistant can’t see this window at all.
        Files you download stay on this computer.
      </p>
    </section>
  );
}

/** `tab` is the new tab's id, or null while the window has none yet. */
export function NewTab({ tab, priv }: { tab: number | null; priv: boolean }) {
  const [start, setStart] = useState<BrowserStart | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const shown = useRef(true);
  useEffect(() => {
    shown.current = true;
    if (!priv && tab !== null) {
      appCall({ call: "browser_start" }).then(
        (r) => shown.current && setStart(asStart(r)),
        () => shown.current && setStart(NOTHING),
      );
    }
    return () => {
      shown.current = false;
    };
  }, [tab, priv]);

  if (priv) return <PrivateStart />;
  const open = (input: string) => {
    setProblem(null);
    appCall({ call: "browser_navigate", args: { input } }).catch((e: unknown) =>
      setProblem(e instanceof Error ? e.message : String(e)),
    );
  };
  const now = Date.now();
  return (
    <section class="br-start" aria-label="New tab">
      <BigSearch onOpen={open} />
      {problem ? (
        <p class="br-start-problem" role="alert">
          {problem}
        </p>
      ) : null}
      {start && start.sites.length + start.reading.length === 0 ? (
        <p class="br-start-empty">
          Sites you bookmark or open often show here, and pages to carry on reading. Plutos keeps them on this computer.
        </p>
      ) : null}
      {start && start.sites.length > 0 ? (
        <ul class="br-sites" aria-label="Your sites" data-pap-secure="">
          {start.sites.map((s, i) => (
            <li key={s.url}>
              <button type="button" class="br-site" title={s.name} onClick={() => open(s.url)}>
                <span class="br-site-tile" data-tile={TILES[i % TILES.length]} aria-hidden="true">
                  {letterOf(s.name)}
                </span>
                <span class="br-site-name" dir="auto">
                  {s.name}
                </span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      {start && start.reading.length > 0 ? (
        <>
          <h2 class="br-reading-title" id="br-reading-title">
            Carry on reading
          </h2>
          <ul class="br-reading" aria-labelledby="br-reading-title" data-pap-secure="">
            {start.reading.map((r) => (
              <li key={r.url}>
                <button type="button" class="br-read" onClick={() => open(r.url)}>
                  <span class="br-read-title" dir="auto">
                    {r.title}
                  </span>
                  <span class="br-read-where">
                    <bdi>{r.site}</bdi>, {readWhen(r.last_ms, now)}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </section>
  );
}
