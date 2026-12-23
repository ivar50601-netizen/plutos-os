// The Viewer (board: AppViewer; white, as drawn in PvViewer): a read-only
// look at one file as text, a white page on a grey desk.
//
// The file came to the host as a launch argument; the page never names a path
// and has no call that takes one. `viewer_info` says what the window's file is
// (name, encoding, or that it is not text), `viewer_text` gives one window of
// at most 2 MB at a time. Everything a file says is put on the page as text,
// never as markup: it goes into one text node, so "<b>" stays "<b>".
//
// The page has its own find (Ctrl+F, over the text shown so far, no
// highlighting beyond the current match) and zoom (Ctrl+plus,
// Ctrl+minus, Ctrl+0). "Open with…" is not offered here (Files has it).
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type { ViewerChunk } from "../../gen/apps/ViewerChunk";
import type { ViewerInfoReply } from "../../gen/apps/ViewerInfoReply";
import { followContrast } from "../../lib/a11y";
import { appCall, onAppMenu, onHostEvent } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import "./viewer.css";

/** The window of text the host sends at a time, in megabytes (the host's TEXT_CHUNK). */
export const CHUNK_MB = 2;
export const ZOOM_MIN = 50;
export const ZOOM_MAX = 300;
export const ZOOM_STEP = 10;
/** The most matches find keeps; past it the count says "many". */
export const MAX_MATCHES = 5000;

const NOT_TEXT = "This file isn't text, so I can't show it here.";
const EMPTY = "This file is empty.";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function report(what: string, e: unknown): void {
  console.log(`viewer: ${what} failed: ${words(e)}`);
}

/** Files read as prose: drawn in the interface font, as the board draws a page
 * of text (PvViewer). Code, data and everything else keep the code font, where
 * columns and indents line up. */
const PROSE = new Set(["txt", "text", "md", "markdown"]);

/** Whether a file's name says it is prose: its last extension, any case. */
export function isProse(name: string): boolean {
  const dot = name.lastIndexOf(".");
  return dot > 0 && PROSE.has(name.slice(dot + 1).toLowerCase());
}

/** The window title: the name and the encoding, at most 120 characters. */
export function titleFor(info: ViewerInfoReply): string {
  const tail = info.encoding === "" ? "" : ` — ${info.encoding}`;
  return [...`${info.name}${tail}`].slice(0, 120).join("");
}

/** Line ends as the page shows them: CR LF and a lone CR are one line break. */
export function lines(text: string): string {
  return text.replace(/\r\n?/g, "\n");
}

export interface Match {
  start: number;
  length: number;
}

/** Where `query` is in `text`, ignoring case, in order (at most MAX_MATCHES). */
export function findAll(text: string, query: string): Match[] {
  if (query === "") return [];
  const re = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu");
  const out: Match[] = [];
  for (const m of text.matchAll(re)) {
    if (m[0].length === 0) continue;
    out.push({ start: m.index, length: m[0].length });
    if (out.length >= MAX_MATCHES) break;
  }
  return out;
}

function clampZoom(z: number): number {
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z));
}

function restoredZoom(restored: string | null): number {
  try {
    const s = JSON.parse(restored ?? "null") as { zoom?: unknown } | null;
    return typeof s?.zoom === "number" && Number.isFinite(s.zoom) ? clampZoom(Math.round(s.zoom)) : 100;
  } catch {
    return 100;
  }
}

/** Marks the match and scrolls it into view. */
function reveal(pre: HTMLElement, scroller: HTMLElement, m: Match): void {
  const node = pre.firstChild;
  if (node === null) return;
  const range = document.createRange();
  range.setStart(node, m.start);
  range.setEnd(node, m.start + m.length);
  // Selecting it would take the keyboard out of the find box.
  CSS.highlights.set("found", new Highlight(range));
  const r = range.getBoundingClientRect();
  const s = scroller.getBoundingClientRect();
  if (r.top < s.top || r.bottom > s.bottom) {
    scroller.scrollTop += r.top - s.top - s.height / 3;
  }
}

type Phase =
  | { kind: "loading" }
  | { kind: "failed"; message: string }
  | { kind: "binary" }
  | { kind: "text" };

function Viewer({ app }: { app: AppApi }) {
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [raw, setRaw] = useState("");
  const [next, setNext] = useState<number | null>(null);
  const [lossy, setLossy] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const [more, setMore] = useState<{ busy: boolean; error: string | null }>({ busy: false, error: null });
  const [zoom, setZoom] = useState(() => restoredZoom(app.restored));
  const [prose, setProse] = useState(false);
  const [finding, setFinding] = useState(false);
  const [query, setQuery] = useState("");
  const [at, setAt] = useState(0);
  const pre = useRef<HTMLPreElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLInputElement>(null);

  const text = useMemo(() => lines(raw), [raw]);
  const matches = useMemo(() => (finding ? findAll(text, query) : []), [finding, text, query]);

  useEffect(() => {
    let live = true;
    appCall({ call: "viewer_info" }).then(
      (r) => {
        const info = r as ViewerInfoReply;
        app.setTitle(titleFor(info));
        setProse(isProse(info.name));
        if (info.binary) {
          if (live) setPhase({ kind: "binary" });
          return;
        }
        appCall({ call: "viewer_text", args: { offset: 0 } }).then(
          (c) => {
            const chunk = c as ViewerChunk;
            if (!live) return;
            setRaw(chunk.text);
            setNext(chunk.next);
            setLossy(chunk.lossy);
            setPhase({ kind: "text" });
          },
          (e: unknown) => live && setPhase({ kind: "failed", message: words(e) }),
        );
      },
      (e: unknown) => live && setPhase({ kind: "failed", message: words(e) }),
    );
    return () => {
      live = false;
    };
  }, []);

  const showMore = (): void => {
    if (next === null || more.busy) return;
    setMore({ busy: true, error: null });
    appCall({ call: "viewer_text", args: { offset: next } }).then(
      (c) => {
        const chunk = c as ViewerChunk;
        // A lone CR at the end of one window and the LF at the start of the
        // next are joined before line ends are read (`lines` runs on all).
        setRaw((t) => t + chunk.text);
        setNext(chunk.next);
        setLossy((l) => l || chunk.lossy);
        setMore({ busy: false, error: null });
      },
      (e: unknown) => {
        report("viewer_text", e);
        setMore({ busy: false, error: words(e) });
      },
    );
  };

  const edit = (): void => {
    setRefused(null);
    appCall({ call: "viewer_edit" }).catch((e: unknown) => setRefused(words(e)));
  };

  const zoomTo = (z: number): void => {
    const v = clampZoom(z);
    setZoom(v);
    app.saveState(JSON.stringify({ zoom: v }));
  };

  // Keep `at` inside the matches, and show the current one.
  useEffect(() => {
    setAt(0);
  }, [query, finding]);
  useEffect(() => {
    const m = matches[at];
    CSS.highlights.delete("found");
    if (finding && m && pre.current && scroller.current) reveal(pre.current, scroller.current, m);
  }, [matches, at, finding]);

  const step = (by: number): void => {
    if (matches.length > 0) setAt((i) => (i + by + matches.length) % matches.length);
  };

  // The menu bar's View items: what Ctrl plus, minus and 0 do. (Close is the
  // host's own.) Text has no "fit": its width is the window's, so Fit width
  // is the plain size.
  useEffect(
    () =>
      onAppMenu((item) => {
        if (item === "view.zoom_in") zoomTo(zoom + ZOOM_STEP);
        else if (item === "view.zoom_out") zoomTo(zoom - ZOOM_STEP);
        else if (item === "view.fit_width") zoomTo(100);
      }),
    [zoom],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      const ctrl = e.ctrlKey || e.metaKey;
      if (ctrl && e.key.toLowerCase() === "f") {
        e.preventDefault();
        setFinding(true);
        box.current?.focus();
        box.current?.select();
      } else if (ctrl && (e.key === "+" || e.key === "=")) {
        e.preventDefault();
        zoomTo(zoom + ZOOM_STEP);
      } else if (ctrl && (e.key === "-" || e.key === "_")) {
        e.preventDefault();
        zoomTo(zoom - ZOOM_STEP);
      } else if (ctrl && e.key === "0") {
        e.preventDefault();
        zoomTo(100);
      } else if (e.key === "Escape" && finding) {
        e.preventDefault();
        setFinding(false);
        setQuery("");
        scroller.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [zoom, finding]);

  useLayoutEffect(() => {
    if (finding) box.current?.focus();
  }, [finding]);

  if (phase.kind === "loading") return <main class="viewer" aria-busy="true" />;
  if (phase.kind === "failed") {
    return (
      <main class="viewer">
        <p class="notice" role="alert" data-part="refused">
          {phase.message}
        </p>
      </main>
    );
  }
  if (phase.kind === "binary") {
    return (
      <main class="viewer">
        <p class="notice" role="status" data-part="binary">
          {NOT_TEXT}
        </p>
      </main>
    );
  }

  const status =
    query === ""
      ? ""
      : matches.length === 0
        ? "No matches"
        : `${at + 1} of ${matches.length >= MAX_MATCHES ? `${MAX_MATCHES}+` : matches.length}`;

  return (
    <main class="viewer" style={{ "--zoom": String(zoom / 100) }}>
      {finding ? (
        <form
          class="find"
          role="search"
          data-part="find"
          onSubmit={(e) => {
            e.preventDefault();
            step(1);
          }}
        >
          <label class="sr" for="find-box">
            Find in this page
          </label>
          <input
            id="find-box"
            ref={box}
            type="text"
            value={query}
            placeholder="Find"
            autocomplete="off"
            spellcheck={false}
            onInput={(e) => setQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && e.shiftKey) {
                e.preventDefault();
                step(-1);
              }
            }}
          />
          <span class="count" role="status" data-part="find-count">
            {status}
          </span>
          <button type="button" aria-label="Previous match" onClick={() => step(-1)}>
            Previous
          </button>
          <button type="submit" aria-label="Next match">
            Next
          </button>
        </form>
      ) : null}
      <div class="scroll" ref={scroller} tabIndex={0} role="region" aria-label="File text">
        {text === "" ? (
          <p class="notice" role="status">
            {EMPTY}
          </p>
        ) : (
          <pre class="text" ref={pre} data-part="text" data-kind={prose ? "prose" : "code"}>
            {text}
          </pre>
        )}
      </div>
      <div class="bar" data-part="more">
        {next !== null ? (
          <>
            <span role="status">Showing the first {Math.round(next / (1024 * 1024))} MB.</span>
            <button type="button" class="primary" disabled={more.busy} onClick={showMore}>
              Show more
            </button>
          </>
        ) : null}
        {lossy ? <span class="lossy">Some characters couldn't be read and show as {"\u{FFFD}"}.</span> : null}
        {more.error !== null ? (
          <span class="error" role="alert">
            {more.error}
          </span>
        ) : null}
        {refused !== null ? (
          <span class="error" role="alert">
            {refused}
          </span>
        ) : null}
        <button type="button" class="edit" onClick={edit}>
          Edit
        </button>
      </div>
    </main>
  );
}

// High contrast (hc.css) when the system asks for it, or when the host says
// {"event":"contrast","data":{"high":true}}, as Clock does: the white page's
// lines turn ink and its quiet words deepen.
const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: unknown; data?: { high?: unknown } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});
startApp((app) => <Viewer app={app} />, { look: "light" });
