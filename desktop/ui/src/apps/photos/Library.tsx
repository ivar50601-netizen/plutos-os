// The library: a heading (the group shown; for all photos, the month of the
// first ones in view, which changes on the way down) over the grid. It is virtualised: only the rows in view (and one
// either side) are in the page, so 20,000 photos cost the same few dozen
// elements. Photos arrive from the host 200 at a time as they are needed, and
// each thumbnail is an <img> of a pikko:// address the host serves from its
// cache. A file name is drawn as a text node, never as markup.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { appCall } from "@plutos/app/appbridge";
import { type Item, type ListReply, monthOf, PAGE, words } from "./types";

// A photo as drawn: 160 by 110, 10 apart.
const WIDTH = 160;
const HEIGHT = 110;
const GAP = 10;
const COL = WIDTH + GAP;
const ROW = HEIGHT + GAP;
const OVERSCAN = 1;

export interface Pages {
  /** The photo at this place in the group, once its page has arrived. */
  get(i: number): Item | undefined;
  total: number;
  /** Brings in the page that holds place `i` (the viewer walks past what the grid showed). */
  ensure(i: number): Promise<void>;
  /** Forgets every page (a photo was removed, so places have shifted) and loads them again. */
  invalidate(): void;
}

interface Props {
  group: string;
  /** What is over the photos; null: the month of the first ones in view. */
  heading: string | null;
  /** Changes when the scan has found more, so the loaded pages are fetched again. */
  generation: number;
  focusIndex: number;
  onOpen(index: number): void;
  onFocusIndex(i: number): void;
  onTotal(total: number): void;
  pagesRef: { current: Pages };
  onError(text: string): void;
}

export function Library({ group, heading, generation, focusIndex, onOpen, onFocusIndex, onTotal, pagesRef, onError }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const sizer = useRef<HTMLDivElement>(null);
  const items = useRef(new Map<number, Item>());
  const asked = useRef(new Set<number>());
  const inflight = useRef(new Map<number, Promise<void>>());
  const epoch = useRef(0);
  const [version, bump] = useState(0);
  const [total, setTotal] = useState(0);
  const current = useRef(group);
  current.current = group;
  const [view, setView] = useState({ top: 0, width: 600, height: 400 });

  const cols = Math.max(1, Math.floor((view.width + GAP) / COL));
  const rows = Math.ceil(total / cols);


  // A new group, or more found by the scan: start again from what the host has.
  useEffect(() => {
    items.current = new Map();
    asked.current = new Set();
    if (box.current) box.current.scrollTop = 0;
    bump((n) => n + 1);
  }, [group]);
  useEffect(() => {
    asked.current = new Set();
    bump((n) => n + 1);
  }, [generation]);

  const load = useCallback(
    (page: number): Promise<void> => {
      if (asked.current.has(page)) return inflight.current.get(page) ?? Promise.resolve();
      asked.current.add(page);
      const mine = group;
      const ep = epoch.current;
      const p: Promise<void> = appCall({ call: "photos_list", args: { group: mine, offset: page * PAGE, limit: PAGE } })
        .then(
          (r) => {
            if (mine !== current.current || ep !== epoch.current) return;
            const reply = r as ListReply;
            reply.items.forEach((it, k) => {
              items.current.set(page * PAGE + k, it);
            });
            setTotal(reply.total);
            onTotal(reply.total);
            bump((n) => n + 1);
          },
          (e: unknown) => {
            asked.current.delete(page);
            onError(words(e));
          },
        )
        .finally(() => {
          if (inflight.current.get(page) === p) inflight.current.delete(page);
        });
      inflight.current.set(page, p);
      return p;
    },
    [group, onTotal, onError],
  );

  pagesRef.current = {
    get: (i) => items.current.get(i),
    total,
    ensure: (i) => load(Math.floor(i / PAGE)),
    invalidate: () => {
      epoch.current += 1;
      items.current = new Map();
      asked.current = new Set();
      inflight.current = new Map();
      bump((n) => n + 1);
    },
  };

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setView((v) => ({ ...v, width: sizer.current?.clientWidth ?? el.clientWidth, height: el.clientHeight }));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const first = Math.max(0, Math.floor(view.top / ROW) - OVERSCAN);
  const last = Math.min(rows - 1, Math.ceil((view.top + view.height) / ROW) + OVERSCAN);

  // The first page, and the pages under the rows in view.
  useEffect(() => {
    if (total === 0) {
      load(0);
      return;
    }
    for (let p = Math.floor((first * cols) / PAGE); p <= Math.floor(((last + 1) * cols - 1) / PAGE); p++) load(p);
  }, [first, last, cols, total, load, generation, version]);

  // Keep the focused cell in view.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const top = Math.floor(focusIndex / cols) * ROW;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW > el.scrollTop + el.clientHeight) el.scrollTop = top + ROW - el.clientHeight;
  }, [focusIndex, cols]);

  const onKeyDown = (e: KeyboardEvent) => {
    let next = focusIndex;
    if (e.key === "ArrowRight") next += 1;
    else if (e.key === "ArrowLeft") next -= 1;
    else if (e.key === "ArrowDown") next += cols;
    else if (e.key === "ArrowUp") next -= cols;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = total - 1;
    else return;
    e.preventDefault();
    wantFocus.current = true;
    onFocusIndex(Math.max(0, Math.min(total - 1, next)));
  };

  // After the focus moves, the cell that now holds it takes the keyboard.
  const wantFocus = useRef(false);
  useEffect(() => {
    if (!wantFocus.current) return;
    const el = box.current?.querySelector<HTMLElement>(`[data-i="${focusIndex}"]`);
    if (el) {
      el.focus();
      wantFocus.current = false;
    }
  });

  const cells = [];
  for (let r = first; r <= last; r++) {
    for (let c = 0; c < cols; c++) {
      const i = r * cols + c;
      if (i >= total) break;
      const it = items.current.get(i);
      cells.push(
        <button
          type="button"
          key={i}
          data-i={i}
          class="ph-cell"
          style={{ top: `${r * ROW}px`, left: `${c * COL}px`, width: `${WIDTH}px`, height: `${HEIGHT}px` }}
          tabIndex={i === focusIndex ? 0 : -1}
          aria-label={it ? it.name : "Photo"}
          onClick={() => {
            onFocusIndex(i);
            if (it) onOpen(i);
          }}
          onKeyDown={onKeyDown}
        >
          {it ? <img src={it.thumb} alt="" width={WIDTH} height={HEIGHT} decoding="async" /> : null}
        </button>,
      );
    }
  }

  // The month at the top: of the first photo with a date, from the first row
  // that is at least half in view.
  let title = heading;
  if (title === null) {
    title = "All photos";
    for (let i = Math.round(view.top / ROW) * cols; i < Math.min(total, (last + 1) * cols); i++) {
      const taken = items.current.get(i)?.taken;
      if (taken === undefined || taken === null) continue;
      title = monthOf(taken);
      break;
    }
  }

  return (
    <div class="ph-library">
      {total > 0 ? (
        <h2 class="ph-heading" dir="auto">
          {title}
        </h2>
      ) : null}
      <div
        class="ph-grid"
        ref={box}
        role="region"
        aria-label="Photos"
        onScroll={(e) => {
          const top = (e.currentTarget as HTMLDivElement).scrollTop;
          setView((v) => (Math.abs(v.top - top) >= ROW / 2 ? { ...v, top } : v));
        }}
      >
        <div class="ph-sizer" ref={sizer} style={{ height: `${Math.max(0, rows * ROW)}px` }}>
          {cells}
        </div>
      </div>
    </div>
  );
}
