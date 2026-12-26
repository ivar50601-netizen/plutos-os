// The charts on the grid. They lie over the cells, cut off at the column
// letters and row numbers, and scroll with them; only the charts in view are
// in the page. The layer is beside the grid, not in it: a grid may hold only
// rows and cells.
//
// Mouse: press a chart to choose it, drag it to move it, drag a corner to
// resize it; Esc while dragging leaves it where it was. Keyboard: the arrow
// keys move the chosen chart, Shift with them moves its bottom right corner,
// Delete takes it off, Esc goes back to the cells. A chart always lies on
// whole cells, and one drag, or one hold of a key, is one step to undo.
import { useEffect, useRef, useState } from "preact/hooks";
import { ChartPicture, textScale } from "./Charts";
import { type Corner, CORNERS, moved, resized, sameSpot, type Spot, spotName, spotOf } from "./spot";
import { type ChartData, COL_W, HEAD_H, HEAD_W, ROW_H } from "./types";

/** What the grid shows now: how far it is scrolled and how much room it has. */
export interface Window {
  top: number;
  left: number;
  w: number;
  h: number;
}

/** A chart to go to; another object each time. */
export interface GoTo {
  id: number;
  /** Choose it too, or only bring it into view. */
  choose: boolean;
}

interface Props {
  charts: ChartData[];
  /** Another workbook is on its way: nothing can be changed. */
  locked: boolean;
  goTo: GoTo | null;
  totalRows: number;
  totalCols: number;
  gridRef: { current: HTMLDivElement | null };
  onPlace(id: number, spot: Spot): void;
  onRemove(id: number): void;
  /** A chart is being chosen: what is typed in a cell is kept first. */
  onChoose(): void;
  onUndo(): void;
  onRedo(): void;
  /** Back to the cells. */
  onLeave(): void;
}

/** The room around the drawing, and the title's line at the usual text size
 * (sheets.css has the same). */
const PAD = 12;
const TITLE = 24;
/** This close to the edge, a drag scrolls the grid. */
const EDGE = 16;
const EDGE_STEP = 24;
const EDGE_MS = 50;

const ARROWS: Record<string, [number, number]> = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };

interface Drag {
  id: number;
  corner: Corner | null;
  from: Spot;
  /** Where the press was, in the sheet's own pixels. */
  x: number;
  y: number;
  /** Where the pointer is on the screen. */
  px: number;
  py: number;
  timer: number;
}

export function ChartLayer(p: Props & { view: Window }) {
  const { view } = p;
  const layer = useRef<HTMLDivElement | null>(null);
  const [chosen, setChosen] = useState<number | null>(null);
  /** A chart on its way to another place: drawn there, not yet kept. */
  const [held, setHeld] = useState<{ id: number; spot: Spot } | null>(null);
  const heldNow = useRef<{ id: number; spot: Spot } | null>(null);
  const drag = useRef<Drag | null>(null);
  const [said, setSaid] = useState("");
  const latest = useRef(p);
  latest.current = p;

  const hold = (h: { id: number; spot: Spot } | null) => {
    heldNow.current = h;
    setHeld(h);
  };
  const chartNow = (id: number) => latest.current.charts.find((c) => c.id === id);

  /** Keeps what is held, if it is anywhere else than it was. */
  const keep = () => {
    const h = heldNow.current;
    if (!h) return;
    hold(null);
    const c = chartNow(h.id);
    if (!c || latest.current.locked || sameSpot(h.spot, spotOf(c))) return;
    latest.current.onPlace(h.id, h.spot);
    setSaid(`${c.title}: ${spotName(h.spot)}`);
  };

  const endDrag = () => {
    if (drag.current) window.clearInterval(drag.current.timer);
    drag.current = null;
  };
  useEffect(() => endDrag, []);

  /** Scrolls the grid just enough to show `s` (its top left when it is larger than the view). */
  const see = (s: Spot) => {
    const g = p.gridRef.current;
    if (!g) return;
    const { w, h } = latest.current.view;
    const top = s.row * ROW_H;
    const left = s.col * COL_W;
    if (top < g.scrollTop || s.rows * ROW_H > h) g.scrollTop = top;
    else if (top + s.rows * ROW_H > g.scrollTop + h) g.scrollTop = top + s.rows * ROW_H - h;
    if (left < g.scrollLeft || s.cols * COL_W > w) g.scrollLeft = left;
    else if (left + s.cols * COL_W > g.scrollLeft + w) g.scrollLeft = left + s.cols * COL_W - w;
  };

  useEffect(() => {
    const c = p.goTo && chartNow(p.goTo.id);
    if (!p.goTo || !c) return;
    see(spotOf(c));
    if (p.goTo.choose) layer.current?.querySelector<HTMLElement>(`[data-chart="${c.id}"]`)?.focus({ preventScroll: true });
  }, [p.goTo]);

  /** Where the pointer has brought the dragged chart. */
  const follow = () => {
    const d = drag.current;
    const g = p.gridRef.current;
    if (!d || !g) return;
    const down = Math.round((d.py + g.scrollTop - d.y) / ROW_H);
    const right = Math.round((d.px + g.scrollLeft - d.x) / COL_W);
    const sheet = { rows: latest.current.totalRows, cols: latest.current.totalCols };
    const spot = d.corner ? resized(d.from, d.corner, down, right, sheet) : moved(d.from, down, right, sheet);
    const h = heldNow.current;
    if (!h || h.id !== d.id || !sameSpot(h.spot, spot)) hold({ id: d.id, spot });
  };

  /** At the grid's edge, a drag scrolls it. */
  const nudge = () => {
    const d = drag.current;
    const g = p.gridRef.current;
    const box = layer.current?.getBoundingClientRect();
    if (!d || !g || !box) return;
    const by = (at: number, lo: number, hi: number) => (at < lo + EDGE ? -EDGE_STEP : at > hi - EDGE ? EDGE_STEP : 0);
    // Only once it has moved: a press near the edge is only a press.
    if (!heldNow.current || sameSpot(heldNow.current.spot, d.from)) return;
    g.scrollTop += by(d.py, box.top, box.bottom);
    g.scrollLeft += by(d.px, box.left, box.right);
    follow();
  };

  const onPointerDown = (e: PointerEvent, c: ChartData) => {
    const target = e.target as HTMLElement;
    if (e.button !== 0 || target.closest("button")) return;
    keep();
    p.onChoose();
    const card = e.currentTarget as HTMLElement;
    card.focus({ preventScroll: true });
    const g = p.gridRef.current;
    if (p.locked || !g || drag.current) return;
    card.setPointerCapture(e.pointerId);
    drag.current = {
      id: c.id,
      corner: (target.dataset.corner as Corner | undefined) ?? null,
      from: spotOf(c),
      x: e.clientX + g.scrollLeft,
      y: e.clientY + g.scrollTop,
      px: e.clientX,
      py: e.clientY,
      timer: window.setInterval(nudge, EDGE_MS),
    };
  };
  const onPointerMove = (e: PointerEvent) => {
    if (!drag.current) return;
    drag.current.px = e.clientX;
    drag.current.py = e.clientY;
    follow();
  };
  const onPointerUp = () => {
    if (!drag.current) return;
    endDrag();
    keep();
  };
  /** The drag was taken away (Esc, or the system): it stays where it was. */
  const giveUp = () => {
    if (!drag.current) return;
    endDrag();
    hold(null);
  };

  const onKeyDown = (e: KeyboardEvent, c: ChartData) => {
    const stop = () => {
      e.preventDefault();
      e.stopPropagation();
    };
    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k !== "z" && k !== "y") return;
      stop();
      giveUp();
      keep();
      if (k === "z" && !e.shiftKey) p.onUndo();
      else p.onRedo();
      return;
    }
    if (e.altKey) return;
    if (e.key === "Escape") {
      stop();
      if (drag.current || heldNow.current) {
        giveUp();
        hold(null);
      } else p.onLeave();
      return;
    }
    if (p.locked || drag.current) return;
    if (e.key === "Delete" || e.key === "Backspace") {
      stop();
      hold(null);
      p.onRemove(c.id);
      return;
    }
    const by = ARROWS[e.key];
    if (!by) return;
    stop();
    const from = heldNow.current?.id === c.id ? heldNow.current.spot : spotOf(c);
    const sheet = { rows: p.totalRows, cols: p.totalCols };
    const spot = e.shiftKey ? resized(from, "br", by[0], by[1], sheet) : moved(from, by[0], by[1], sheet);
    hold({ id: c.id, spot });
    see(spot);
  };

  /** The mouse wheel over a chart scrolls the grid under it. */
  const onWheel = (e: WheelEvent) => {
    if (e.ctrlKey) return;
    const unit = e.deltaMode === 1 ? ROW_H : e.deltaMode === 2 ? view.h : 1;
    p.gridRef.current?.scrollBy(e.deltaX * unit, e.deltaY * unit);
  };

  if (p.charts.length === 0) return null;
  const title = TITLE * textScale();
  return (
    <div
      ref={layer}
      class="chart-layer"
      role="group"
      aria-label="Charts on the sheet"
      style={{ left: `${HEAD_W}px`, top: `${HEAD_H}px`, width: `${view.w}px`, height: `${view.h}px` }}
      onWheel={onWheel}
    >
      <p id="chart-help" class="chart-words">
        Arrow keys move the chart. Shift and an arrow key resize it. Delete takes it off the sheet. Escape goes back to the cells.
      </p>
      <p class="chart-words" aria-live="polite">
        {said}
      </p>
      {p.charts.map((c) => {
        const s = held?.id === c.id ? held.spot : spotOf(c);
        const top = s.row * ROW_H - view.top;
        const left = s.col * COL_W - view.left;
        const w = s.cols * COL_W;
        const h = s.rows * ROW_H;
        const on = chosen === c.id;
        const shows = top < view.h && top + h > 0 && left < view.w && left + w > 0;
        // The chosen one stays, so that the keyboard isn't lost when it is scrolled away.
        if (!shows && !on && p.goTo?.id !== c.id) return null;
        return (
          <div
            key={c.id}
            data-chart={c.id}
            class={`onchart${on ? " on" : ""}`}
            role="group"
            aria-roledescription="chart"
            aria-label={`${c.title}, ${c.kind} chart, ${spotName(s)}`}
            aria-describedby="chart-help"
            tabIndex={0}
            style={{ top: `${top}px`, left: `${left}px`, width: `${w}px`, height: `${h}px` }}
            onFocusCapture={() => setChosen(c.id)}
            onBlurCapture={(e: FocusEvent) => {
              if ((e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) return;
              setChosen((now) => (now === c.id ? null : now));
              if (!drag.current) keep();
            }}
            onPointerDown={(e: PointerEvent) => onPointerDown(e, c)}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerUp}
            onPointerCancel={giveUp}
            onLostPointerCapture={giveUp}
            onKeyDown={(e: KeyboardEvent) => onKeyDown(e, c)}
            onKeyUp={(e: KeyboardEvent) => {
              if (e.key in ARROWS && !drag.current) keep();
            }}
          >
            <div class="onchart-title" dir="auto">
              {c.title}
            </div>
            <ChartPicture c={c} w={w - PAD * 2} h={Math.max(1, h - PAD * 2 - title)} />
            {on && !p.locked && (
              <>
                <button type="button" class="onchart-off" aria-label="Delete chart" onClick={() => p.onRemove(c.id)}>
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M7 7l10 10M17 7L7 17" />
                  </svg>
                </button>
                {CORNERS.map((k) => (
                  <span key={k} class={`onchart-corner ${k}`} data-corner={k} aria-hidden="true" />
                ))}
              </>
            )}
          </div>
        );
      })}
    </div>
  );
}
