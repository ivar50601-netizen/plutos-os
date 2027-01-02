// The Viewer's PDF page (Task 23), pdf.js drawing into canvases.
//
// This page alone is served with the wider policy (connect-src and worker-src
// pikko:, 'wasm-unsafe-eval'): pdf.js fetches the document's bytes from
// pikko://app/viewer/doc/<token> (a token the host issued for the one file
// this window was launched with) and loads its worker, decoders and fonts
// from the folder beside this page. Nothing here can reach a network, and
// the page never names a path.
//
// What the document says is data: pdf.js runs with scripting off and no
// eval; links are drawn (the host-drawn borders in the page itself) but a
// click on one only says "Links are turned off in this viewer."; forms are
// shown as they are drawn, never editable; a password-protected file gets a
// plain message, because a password field is a secret field that this page
// may not own.
import * as pdfjs from "pdfjs-dist";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import type { ViewerPdfInfoReply } from "../../../gen/apps/ViewerPdfInfoReply";
import { appCall, onAppMenu } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import "./pdf.css";

export const ZOOM_MIN = 50;
export const ZOOM_MAX = 400;
/** The zoom steps of the buttons and Ctrl plus / minus, in percent. */
export const ZOOM_STEPS = [50, 75, 100, 125, 150, 200, 300, 400];
/** The most matches find keeps; past it the count says "N+". */
export const MAX_MATCHES = 2000;
/** The most pixels one page's canvas may have. */
const MAX_PIXELS = 16 * 1024 * 1024;
/** Space around a page, in CSS pixels. */
const GUTTER = 16;

const TOO_BIG = "That PDF is too big to open here.";
const NEEDS_PASSWORD = "This PDF needs a password. I can't open it here yet.";
const DAMAGED = "That PDF looks damaged.";
const LINKS_OFF = "Links are turned off in this viewer.";

const here = (path: string): string => new URL(path, document.baseURI).href;

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function report(what: string, e: unknown): void {
  console.log(`pdf: ${what} failed: ${words(e)}`);
}

/** The plain words for why a document did not open. */
export function whyNot(e: unknown): string {
  const name = (e as { name?: unknown } | null)?.name;
  if (name === "PasswordException") return NEEDS_PASSWORD;
  if (e instanceof Error && e.message === TOO_BIG) return TOO_BIG;
  if (name === "InvalidPDFException" || name === "FormatError" || name === "MissingPDFException") return DAMAGED;
  // The host's own plain words (it checked the file first) come through as they are.
  if (e instanceof Error && !/pdf|stream|xref|object|trailer|header|worker|fetch/i.test(e.message)) {
    return e.message;
  }
  return DAMAGED;
}

function clampZoom(z: number): number {
  return Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z));
}

/** The next step up (`dir` 1) or down (-1) from `percent`. */
export function stepZoom(percent: number, dir: 1 | -1): number {
  if (dir === 1) return ZOOM_STEPS.find((s) => s > percent + 0.5) ?? ZOOM_MAX;
  return [...ZOOM_STEPS].reverse().find((s) => s < percent - 0.5) ?? ZOOM_MIN;
}

type Zoom = "fit" | number;

function restoredZoom(restored: string | null): Zoom {
  try {
    const s = JSON.parse(restored ?? "null") as { zoom?: unknown } | null;
    if (typeof s?.zoom === "number" && Number.isFinite(s.zoom)) return clampZoom(Math.round(s.zoom));
  } catch {
    // keeps fit width
  }
  return "fit";
}

interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

interface PageSize {
  width: number;
  height: number;
}

interface Hit {
  page: number;
  /** The index of the text run on that page. */
  run: number;
}

/** Text runs of a page: the strings of its text items, in the order the text layer makes its spans. */
async function runsOf(doc: PDFDocumentProxy, n: number): Promise<string[]> {
  const page = await doc.getPage(n);
  const content = await page.getTextContent();
  const out: string[] = [];
  for (const item of content.items) {
    if ("str" in item) out.push(item.str);
  }
  return out;
}

function PdfPage(props: {
  doc: PDFDocumentProxy;
  n: number;
  scale: number;
  guess: PageSize;
  root: HTMLElement | null;
  hits: Set<number>;
  current: number | null;
  onLink: () => void;
}) {
  const { doc, n, scale, guess, root, hits, current, onLink } = props;
  const wrap = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const layer = useRef<HTMLDivElement>(null);
  const divs = useRef<HTMLElement[]>([]);
  const [near, setNear] = useState(n <= 2);
  const [size, setSize] = useState<PageSize | null>(null);
  const [links, setLinks] = useState<Box[]>([]);
  const [drawn, setDrawn] = useState(0);

  // Near the visible part (a screen's worth either way): draw; far: let go.
  useEffect(() => {
    const el = wrap.current;
    if (!el) return;
    const io = new IntersectionObserver((entries) => setNear(entries.some((e) => e.isIntersecting)), {
      root,
      rootMargin: "100% 0px 100% 0px",
    });
    io.observe(el);
    return () => io.disconnect();
  }, [root]);

  useEffect(() => {
    const c = canvas.current;
    const t = layer.current;
    if (!c || !t) return;
    if (!near) {
      c.width = 0;
      c.height = 0;
      t.replaceChildren();
      divs.current = [];
      setLinks([]);
      setDrawn(0);
      return;
    }
    let live = true;
    let task: { cancel(): void; promise: Promise<unknown> } | null = null;
    let text: { cancel(): void } | null = null;
    (async () => {
      const page = await doc.getPage(n);
      if (!live) return;
      const viewport = page.getViewport({ scale });
      const fit = { width: viewport.width / scale, height: viewport.height / scale };
      setSize(fit);
      // Sharp on high-density screens, but never more pixels than MAX_PIXELS.
      const dpr = Math.min(window.devicePixelRatio || 1, Math.sqrt(MAX_PIXELS / (viewport.width * viewport.height)));
      c.width = Math.max(1, Math.floor(viewport.width * dpr));
      c.height = Math.max(1, Math.floor(viewport.height * dpr));
      const render = page.render({
        canvas: c,
        viewport,
        transform: dpr === 1 ? undefined : [dpr, 0, 0, dpr, 0, 0],
      });
      task = render;
      await render.promise;
      if (!live) return;
      t.replaceChildren();
      t.style.setProperty("--total-scale-factor", String(scale));
      const tl = new pdfjs.TextLayer({
        textContentSource: await page.getTextContent(),
        container: t,
        viewport,
      });
      text = tl;
      await tl.render();
      if (!live) return;
      divs.current = tl.textDivs;
      // Link boxes: drawn by the page, not followable.
      const found: Box[] = [];
      for (const a of await page.getAnnotations()) {
        if (a.subtype !== "Link" || !Array.isArray(a.rect)) continue;
        const [r1, r2, r3, r4] = a.rect as number[];
        if (r1 === undefined || r2 === undefined || r3 === undefined || r4 === undefined) continue;
        const [x1, y1] = viewport.convertToViewportPoint(r1, r2) as [number, number];
        const [x2, y2] = viewport.convertToViewportPoint(r3, r4) as [number, number];
        found.push({ left: Math.min(x1, x2), top: Math.min(y1, y2), width: Math.abs(x2 - x1), height: Math.abs(y2 - y1) });
      }
      if (!live) return;
      setLinks(found);
      setDrawn((d) => d + 1);
    })().catch((e: unknown) => {
      // A cancelled render is only the page being let go or zoomed.
      if ((e as { name?: string } | null)?.name !== "RenderingCancelledException") report(`page ${n}`, e);
    });
    return () => {
      live = false;
      task?.cancel();
      text?.cancel();
    };
  }, [doc, n, scale, near]);

  // Marks the text runs that match (one mark: the current one is stronger).
  useEffect(() => {
    divs.current.forEach((d, i) => {
      d.classList.toggle("hit", hits.has(i));
      d.classList.toggle("current", current === i);
    });
    if (current !== null) divs.current[current]?.scrollIntoView({ block: "center", inline: "nearest" });
  }, [hits, current, drawn]);

  const w = (size ?? guess).width * scale;
  const h = (size ?? guess).height * scale;
  return (
    <div
      class="page"
      ref={wrap}
      data-page={n}
      style={{ width: `${w}px`, height: `${h}px`, "--total-scale-factor": String(scale) }}
    >
      <canvas ref={canvas} aria-hidden="true" />
      <div class="textLayer" ref={layer} data-part="text" />
      {links.map((b, i) => (
        <div
          key={i}
          class="link"
          data-part="link"
          style={{ left: `${b.left}px`, top: `${b.top}px`, width: `${b.width}px`, height: `${b.height}px` }}
          onClick={(e) => {
            e.preventDefault();
            e.stopPropagation();
            onLink();
          }}
        />
      ))}
    </div>
  );
}

type Phase = { kind: "loading" } | { kind: "failed"; message: string } | { kind: "ready"; doc: PDFDocumentProxy };

function Pdf({ app }: { app: AppApi }) {
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [guess, setGuess] = useState<PageSize>({ width: 612, height: 792 });
  const [zoom, setZoom] = useState<Zoom>(() => restoredZoom(app.restored));
  const [width, setWidth] = useState(0);
  const [current, setCurrent] = useState(1);
  const [pageBox, setPageBox] = useState("1");
  const [notice, setNotice] = useState<string | null>(null);
  const [finding, setFinding] = useState(false);
  const [query, setQuery] = useState("");
  const [matches, setMatches] = useState<Hit[]>([]);
  const [at, setAt] = useState(0);
  const scroller = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLInputElement>(null);
  const runs = useRef(new Map<number, string[]>());
  const noticeTimer = useRef(0);

  const doc = phase.kind === "ready" ? phase.doc : null;
  const pages = doc?.numPages ?? 0;
  const scale =
    zoom === "fit" ? Math.min(ZOOM_MAX / 100, Math.max(0.25, (width - 2 * GUTTER) / guess.width)) : zoom / 100;
  const percent = Math.round(scale * 100);

  useEffect(() => {
    let live = true;
    let task: { destroy(): Promise<void> } | null = null;
    (async () => {
      const info = (await appCall({ call: "viewer_pdf_info" })) as ViewerPdfInfoReply;
      app.setTitle([...info.name].slice(0, 120).join(""));
      pdfjs.GlobalWorkerOptions.workerSrc = here("pdf.worker.min.mjs");
      const params = {
        url: `pikko://app/viewer/doc/${info.token}`,
        isEvalSupported: false,
        enableScripting: false,
        disableAutoFetch: true,
        useSystemFonts: false,
        useWorkerFetch: false,
        wasmUrl: here("wasm/"),
        cMapUrl: here("cmaps/"),
        cMapPacked: true,
        standardFontDataUrl: here("fonts/"),
        iccUrl: here("iccs/"),
      } as Parameters<typeof pdfjs.getDocument>[0];
      const loading = pdfjs.getDocument(params);
      task = loading;
      const loaded = await loading.promise;
      const first = await loaded.getPage(1);
      const vp = first.getViewport({ scale: 1 });
      if (!live) return;
      setGuess({ width: vp.width, height: vp.height });
      setPhase({ kind: "ready", doc: loaded });
    })().catch((e: unknown) => {
      report("open", e);
      if (live) setPhase({ kind: "failed", message: whyNot(e) });
    });
    return () => {
      live = false;
      void task?.destroy();
    };
  }, []);

  // The width fit-width is measured against.
  useEffect(() => {
    const el = scroller.current;
    if (!el || phase.kind !== "ready") return;
    const ro = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.observe(el);
    setWidth(el.clientWidth);
    return () => ro.disconnect();
  }, [phase.kind]);

  const say = (words: string): void => {
    setNotice(words);
    window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 4000);
  };

  const goTo = (n: number): void => {
    const target = Math.min(pages, Math.max(1, Math.round(n)));
    const el = scroller.current?.querySelector<HTMLElement>(`[data-page="${target}"]`);
    el?.scrollIntoView({ block: "start" });
    setCurrent(target);
    setPageBox(String(target));
  };

  // The page the reader is on: the one covering the middle of the window.
  const onScroll = (): void => {
    const s = scroller.current;
    if (!s) return;
    const mid = s.getBoundingClientRect().top + s.clientHeight / 2;
    for (const el of s.querySelectorAll<HTMLElement>("[data-page]")) {
      const r = el.getBoundingClientRect();
      if (r.top <= mid && r.bottom >= mid) {
        const n = Number(el.dataset.page);
        if (n !== current) {
          setCurrent(n);
          if (document.activeElement?.id !== "page-box") setPageBox(String(n));
        }
        return;
      }
    }
  };

  const zoomTo = (z: Zoom): void => {
    const keep = current;
    setZoom(z);
    app.saveState(JSON.stringify({ zoom: z }));
    requestAnimationFrame(() => goTo(keep));
  };

  // Find: every page's text runs are read once (as the search needs them).
  useEffect(() => {
    if (!doc || !finding || query === "") {
      setMatches([]);
      return;
    }
    let live = true;
    const needle = query.toLowerCase();
    (async () => {
      const found: Hit[] = [];
      for (let n = 1; n <= doc.numPages && found.length < MAX_MATCHES; n++) {
        let r = runs.current.get(n);
        if (!r) {
          r = await runsOf(doc, n);
          if (!live) return;
          runs.current.set(n, r);
        }
        r.forEach((s, run) => {
          if (found.length < MAX_MATCHES && s.toLowerCase().includes(needle)) found.push({ page: n, run });
        });
        if (n % 25 === 0 || n === doc.numPages) setMatches([...found]);
      }
    })().catch((e: unknown) => report("find", e));
    return () => {
      live = false;
    };
  }, [doc, finding, query]);

  useEffect(() => {
    setAt(0);
  }, [query, finding]);

  const target = matches[at];
  useEffect(() => {
    if (finding && target) goTo(target.page);
  }, [target?.page, target?.run, finding]);

  const hitsOn = useMemo(() => {
    const m = new Map<number, Set<number>>();
    for (const h of matches) {
      const s = m.get(h.page) ?? new Set<number>();
      s.add(h.run);
      m.set(h.page, s);
    }
    return m;
  }, [matches]);
  const none = useMemo(() => new Set<number>(), []);

  // Esc and the Close button: clear the search and give the page the focus.
  const closeFind = (): void => {
    setFinding(false);
    setQuery("");
    scroller.current?.focus();
  };

  const step = (by: number): void => {
    if (matches.length > 0) setAt((i) => (i + by + matches.length) % matches.length);
  };

  // The menu bar's View items: what Ctrl plus, minus and 0 do. (Close is the
  // host's own.)
  useEffect(
    () =>
      onAppMenu((item) => {
        if (item === "view.zoom_in") zoomTo(stepZoom(percent, 1));
        else if (item === "view.zoom_out") zoomTo(stepZoom(percent, -1));
        else if (item === "view.fit_width") zoomTo("fit");
      }),
    [percent, current],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      const ctrl = e.ctrlKey || e.metaKey;
      const typing = e.target instanceof HTMLInputElement;
      if (ctrl && e.key.toLowerCase() === "f") {
        e.preventDefault();
        setFinding(true);
        box.current?.focus();
        box.current?.select();
      } else if (ctrl && (e.key === "+" || e.key === "=")) {
        e.preventDefault();
        zoomTo(stepZoom(percent, 1));
      } else if (ctrl && (e.key === "-" || e.key === "_")) {
        e.preventDefault();
        zoomTo(stepZoom(percent, -1));
      } else if (ctrl && e.key === "0") {
        e.preventDefault();
        zoomTo("fit");
      } else if (e.key === "Escape" && finding) {
        e.preventDefault();
        closeFind();
      } else if (!typing && !ctrl && !e.altKey) {
        if (e.key === "PageDown") {
          e.preventDefault();
          goTo(current + 1);
        } else if (e.key === "PageUp") {
          e.preventDefault();
          goTo(current - 1);
        } else if (e.key === "Home") {
          e.preventDefault();
          goTo(1);
        } else if (e.key === "End") {
          e.preventDefault();
          goTo(pages);
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [percent, finding, current, pages]);

  useEffect(() => {
    if (finding) box.current?.focus();
  }, [finding]);

  if (phase.kind === "loading") return <main class="pdfv" aria-busy="true" />;
  if (phase.kind === "failed") {
    return (
      <main class="pdfv">
        <p class="notice" role="alert" data-part="refused">
          {phase.message}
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
    <main class="pdfv">
      <div class="tools" role="toolbar" aria-label="PDF tools">
        <label class="sr" for="page-box">
          Page number
        </label>
        <input
          id="page-box"
          class="pagebox"
          data-part="page-box"
          type="text"
          inputMode="numeric"
          autocomplete="off"
          value={pageBox}
          onInput={(e) => setPageBox(e.currentTarget.value)}
          onBlur={() => setPageBox(String(current))}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              const n = Number.parseInt(pageBox, 10);
              if (Number.isFinite(n)) goTo(n);
              else setPageBox(String(current));
              scroller.current?.focus();
            }
          }}
        />
        <span class="of" data-part="page-count">
          of {pages}
        </span>
        <span class="gap" />
        <button type="button" aria-label="Zoom out" onClick={() => zoomTo(stepZoom(percent, -1))}>
          −
        </button>
        <span class="zoom" role="status" data-part="zoom">
          {zoom === "fit" ? "Fit width" : `${percent}%`}
        </span>
        <button type="button" aria-label="Zoom in" onClick={() => zoomTo(stepZoom(percent, 1))}>
          +
        </button>
        <button type="button" onClick={() => zoomTo("fit")}>
          Fit width
        </button>
      </div>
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
            Find in this PDF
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
          <button type="button" aria-label="Close find" onClick={closeFind}>
            Close
          </button>
        </form>
      ) : null}
      <div class="scroll" ref={scroller} tabIndex={0} role="region" aria-label="PDF pages" onScroll={onScroll}>
        {Array.from({ length: pages }, (_, i) => i + 1).map((n) => (
          <PdfPage
            key={n}
            doc={phase.doc}
            n={n}
            scale={scale}
            guess={guess}
            root={scroller.current}
            hits={hitsOn.get(n) ?? none}
            current={target && target.page === n && finding ? target.run : null}
            onLink={() => say(LINKS_OFF)}
          />
        ))}
      </div>
      {notice !== null ? (
        <p class="toast" role="status" data-part="notice">
          {notice}
        </p>
      ) : null}
    </main>
  );
}

startApp((app) => <Pdf app={app} />, { look: "light" });
