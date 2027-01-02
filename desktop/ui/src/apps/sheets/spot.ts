// Where a chart sits: the block of cells it covers. A chart always starts and
// ends on a cell's edge, so it covers the same cells here, in the file and in
// an Excel copy. The host has the same limits and the last word.
import { cellRef, type ChartData } from "./types";

export interface Spot {
  row: number;
  col: number;
  rows: number;
  cols: number;
}

/** A corner of a chart: top or bottom, then left or right (the grid runs from
 * left to right in every language). */
export type Corner = "tl" | "tr" | "bl" | "br";
export const CORNERS: readonly Corner[] = ["tl", "tr", "bl", "br"];

/** The fewest and the most cells a chart covers (pikko-doc's CHART_MIN and CHART_MAX). */
const MIN = { rows: 4, cols: 2 };
const MAX = { rows: 100, cols: 40 };

const clamp = (n: number, lo: number, hi: number): number => Math.max(lo, Math.min(hi, n));

export const spotOf = (c: ChartData): Spot => ({ row: c.anchor[0], col: c.anchor[1], rows: c.size[0], cols: c.size[1] });

export const sameSpot = (a: Spot, b: Spot): boolean => a.row === b.row && a.col === b.col && a.rows === b.rows && a.cols === b.cols;

/** The cells it covers, by name: "E2 to H10". */
export const spotName = (s: Spot): string => `${cellRef(s.row, s.col)} to ${cellRef(s.row + s.rows - 1, s.col + s.cols - 1)}`;

/** Moved by so many rows and columns, and no further than the sheet's edges. */
export const moved = (s: Spot, down: number, right: number, sheet: { rows: number; cols: number }): Spot => ({
  ...s,
  row: clamp(s.row + down, 0, Math.max(0, sheet.rows - s.rows)),
  col: clamp(s.col + right, 0, Math.max(0, sheet.cols - s.cols)),
});

/** One of its edges moved from `at`: the other edge stays. */
const start = (at: number, by: number, end: number, min: number, max: number): number => clamp(at + by, Math.max(0, end - max), end - min);
const length = (now: number, by: number, from: number, all: number, min: number, max: number): number =>
  clamp(now + by, min, Math.max(min, Math.min(max, all - from)));

/** With one corner moved; the corner across from it stays where it is. */
export function resized(s: Spot, corner: Corner, down: number, right: number, sheet: { rows: number; cols: number }): Spot {
  const out = { ...s };
  if (corner[0] === "t") {
    out.row = start(s.row, down, s.row + s.rows, MIN.rows, MAX.rows);
    out.rows = s.row + s.rows - out.row;
  } else out.rows = length(s.rows, down, s.row, sheet.rows, MIN.rows, MAX.rows);
  if (corner[1] === "l") {
    out.col = start(s.col, right, s.col + s.cols, MIN.cols, MAX.cols);
    out.cols = s.col + s.cols - out.col;
  } else out.cols = length(s.cols, right, s.col, sheet.cols, MIN.cols, MAX.cols);
  return out;
}
