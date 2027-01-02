// The grid. Only the cells in view are in the page: a sticky viewport holds
// the visible rows and columns (a few hundred cells at most, whatever the
// size of the sheet), and a tall empty "sizer" gives the scroll bar its length.
// Numbers and words arrive from the module already worked out; a cell's text
// is shown as text, never as markup. Keyboard: arrows, Enter (down), Tab
// (right), Shift+Tab (left), F2 (edit), Home and End within the sheet, and
// any printable key starts typing in the formula bar.
//
// For the agent, each cell that shows is keyed `sheet.cell.<A1>`; the cells
// drawn just past the edges (to fill a partly scrolled row or column) are
// not, so a key always names a cell one can see.
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { type CellData, cellRef, colName, COL_W, HEAD_H, HEAD_W, keyOf, ROW_H } from "./types";

/** The most cells ever in the page at once. */
export const MAX_DOM_CELLS = 500;
const MAX_VIS_ROWS = 40;
const MAX_VIS_COLS = 12;

export interface View {
  row0: number;
  rows: number;
  col0: number;
  cols: number;
}

interface Props {
  totalRows: number;
  totalCols: number;
  /** The sheet's own last column (the spare columns after it aren't it). */
  lastCol: number;
  cells: Map<string, CellData>;
  /** Bumped whenever `cells` changed (the map is mutated in place). */
  version: number;
  row: number;
  col: number;
  /** The text being typed into the selected cell, or null. */
  draft: string | null;
  onSelect(row: number, col: number): void;
  onType(first: string): void;
  onEdit(): void;
  onView(view: View): void;
  onUndo(): void;
  onRedo(): void;
  gridRef: { current: HTMLDivElement | null };
  /** What lies over the cells (the charts): told how far they are scrolled and how much room they have. */
  over(view: { top: number; left: number; w: number; h: number }): ComponentChildren;
}

const clamp = (n: number, lo: number, hi: number): number => Math.max(lo, Math.min(hi, n));

export function Grid(p: Props) {
  const [scroll, setScroll] = useState({ top: 0, left: 0 });
  const [size, setSize] = useState({ w: 800, h: 400 });
  const frame = useRef(0);
  const last = useRef("");

  const bodyH = Math.max(0, size.h - HEAD_H);
  const bodyW = Math.max(0, size.w - HEAD_W);
  const firstRow = Math.floor(scroll.top / ROW_H);
  const firstCol = Math.floor(scroll.left / COL_W);
  const nRows = clamp(Math.ceil(bodyH / ROW_H) + 1, 1, MAX_VIS_ROWS);
  const nCols = clamp(Math.ceil(bodyW / COL_W) + 1, 1, MAX_VIS_COLS);
  const rowEnd = Math.min(p.totalRows, firstRow + nRows);
  const colEnd = Math.min(p.totalCols, firstCol + nCols);

  // Tell the page what is in view (once per change) so it fetches those cells.
  useEffect(() => {
    const v = { row0: firstRow, rows: rowEnd - firstRow, col0: firstCol, cols: colEnd - firstCol };
    const id = `${v.row0},${v.rows},${v.col0},${v.cols}`;
    if (id !== last.current) {
      last.current = id;
      p.onView(v);
    }
  });

  useEffect(() => {
    const el = p.gridRef.current;
    if (!el) return;
    const measure = () => setSize({ w: el.clientWidth, h: el.clientHeight });
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Keep the selected cell in view.
  useEffect(() => {
    const el = p.gridRef.current;
    if (!el) return;
    const top = p.row * ROW_H;
    const left = p.col * COL_W;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW_H > el.scrollTop + bodyH) el.scrollTop = top + ROW_H - bodyH;
    if (left < el.scrollLeft) el.scrollLeft = left;
    else if (left + COL_W > el.scrollLeft + bodyW) el.scrollLeft = left + COL_W - bodyW;
  }, [p.row, p.col]);

  const onScroll = () => {
    if (frame.current) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      const el = p.gridRef.current;
      if (el) setScroll({ top: el.scrollTop, left: el.scrollLeft });
    });
  };

  const go = (row: number, col: number) =>
    p.onSelect(clamp(row, 0, p.totalRows - 1), clamp(col, 0, p.totalCols - 1));

  const onKeyDown = (e: KeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === "z" && !e.shiftKey) {
        e.preventDefault();
        p.onUndo();
      } else if (k === "y" || k === "z") {
        e.preventDefault();
        p.onRedo();
      }
      return;
    }
    if (e.altKey) return;
    const page = Math.max(1, Math.floor(bodyH / ROW_H) - 1);
    switch (e.key) {
      case "ArrowDown":
        return stop(e, () => go(p.row + 1, p.col));
      case "ArrowUp":
        return stop(e, () => go(p.row - 1, p.col));
      case "ArrowRight":
        return stop(e, () => go(p.row, p.col + 1));
      case "ArrowLeft":
        return stop(e, () => go(p.row, p.col - 1));
      case "Enter":
        return stop(e, () => go(p.row + (e.shiftKey ? -1 : 1), p.col));
      case "Tab":
        return stop(e, () => go(p.row, p.col + (e.shiftKey ? -1 : 1)));
      case "PageDown":
        return stop(e, () => go(p.row + page, p.col));
      case "PageUp":
        return stop(e, () => go(p.row - page, p.col));
      case "Home":
        return stop(e, () => go(p.row, 0));
      case "End":
        return stop(e, () => go(p.row, p.lastCol));
      case "F2":
        return stop(e, p.onEdit);
      case "Delete":
      case "Backspace":
        return stop(e, () => p.onType(""));
      default:
        if (e.key.length === 1) stop(e, () => p.onType(e.key));
    }
  };

  const rowTop = (r: number) => (r - firstRow) * ROW_H - (scroll.top - firstRow * ROW_H);
  const colLeft = (c: number) => (c - firstCol) * COL_W - (scroll.left - firstCol * COL_W);
  // Focus stays on the grid; it names the selected cell while that cell is in the page.
  const selectedShown = p.row >= firstRow && p.row < rowEnd && p.col >= firstCol && p.col < colEnd;
  const rows = [];
  for (let r = firstRow; r < rowEnd; r++) {
    const cells = [];
    const rowShows = rowTop(r) < bodyH && rowTop(r) + ROW_H > 0;
    for (let c = firstCol; c < colEnd; c++) {
      const shows = rowShows && colLeft(c) < bodyW && colLeft(c) + COL_W > 0;
      const selected = r === p.row && c === p.col;
      const data = p.cells.get(keyOf(r, c));
      const text = selected && p.draft !== null ? p.draft : (data?.shown ?? "");
      const kind = selected && p.draft !== null ? "text" : (data?.kind ?? "empty");
      cells.push(
        <div
          key={c}
          id={`cell-${cellRef(r, c)}`}
          role="gridcell"
          aria-colindex={c + 2}
          aria-selected={selected ? "true" : "false"}
          aria-label={text === "" ? cellRef(r, c) : `${cellRef(r, c)}, ${text}`}
          class={`cell ${kind}${selected ? " sel" : ""}${data?.bold ? " bold" : ""}`}
          data-cell={cellRef(r, c)}
          data-pap-key={shows ? `sheet.cell.${cellRef(r, c)}` : undefined}
          style={{ left: `${colLeft(c)}px`, width: `${COL_W}px` }}
          onMouseDown={(e) => {
            e.preventDefault();
            p.gridRef.current?.focus();
            p.onSelect(r, c);
          }}
          onDblClick={p.onEdit}
        >
          {text}
        </div>,
      );
    }
    rows.push(
      <div
        key={r}
        role="row"
        aria-rowindex={r + 2}
        class="row"
        style={{ top: `${HEAD_H + rowTop(r)}px`, height: `${ROW_H}px` }}
      >
        <div role="rowheader" class={`rowhead${r === p.row ? " on" : ""}`} style={{ width: `${HEAD_W}px` }}>
          {r + 1}
        </div>
        <div class="row-cells" role="presentation" style={{ left: `${HEAD_W}px` }}>
          {cells}
        </div>
      </div>,
    );
  }

  const heads = [];
  for (let c = firstCol; c < colEnd; c++) {
    heads.push(
      <div
        key={c}
        role="columnheader"
        aria-colindex={c + 2}
        class={`colhead${c === p.col ? " on" : ""}`}
        style={{ left: `${(c - firstCol) * COL_W - (scroll.left - firstCol * COL_W)}px`, width: `${COL_W}px` }}
      >
        {colName(c)}
      </div>,
    );
  }

  return (
    <div class="grid-wrap">
      <div
        ref={(el) => {
          p.gridRef.current = el;
        }}
        class="grid"
        role="grid"
        tabIndex={0}
        aria-label="Spreadsheet"
        aria-activedescendant={selectedShown ? `cell-${cellRef(p.row, p.col)}` : undefined}
        aria-rowcount={p.totalRows + 1}
        aria-colcount={p.totalCols + 1}
        onScroll={onScroll}
        onKeyDown={onKeyDown}
      >
        <div class="sizer" role="presentation" style={{ width: `${HEAD_W + p.totalCols * COL_W}px`, height: `${HEAD_H + p.totalRows * ROW_H}px` }}>
          <div class="viewport" role="presentation" style={{ width: `${size.w}px`, height: `${size.h}px` }}>
            <div role="row" aria-rowindex={1} class="head-row" style={{ height: `${HEAD_H}px` }}>
              <div class="corner" style={{ width: `${HEAD_W}px` }} role="columnheader" aria-colindex={1} aria-label="Row numbers" />
              <div class="head-cells" role="presentation" style={{ left: `${HEAD_W}px` }}>
                {heads}
              </div>
            </div>
            {rows}
          </div>
        </div>
      </div>
      {p.over({ top: scroll.top, left: scroll.left, w: bodyW, h: bodyH })}
    </div>
  );
}

function stop(e: KeyboardEvent, f: () => void): void {
  e.preventDefault();
  f();
}
