// What the Sheets module sends the page (see apps/office/src/sheets.rs). Cell
// text and every message are shown as text, never as markup.
import type { SheetFormat } from "../../gen/apps/SheetFormat";

export const ROW_H = 28;
export const COL_W = 96;
export const HEAD_W = 52;
export const HEAD_H = 28;

/** The sheet's own limits (the format's). */
export const MAX_ROWS = 1_048_576;
export const MAX_COLS = 16_384;

export interface CellData {
  sheet: number;
  row: number;
  col: number;
  /** The value as it is shown (numbers grouped, errors like #DIV/0!). */
  shown: string;
  /** What the person typed. */
  input: string;
  fmt: SheetFormat;
  bold: boolean;
  kind: "empty" | "num" | "text" | "bool" | "error";
}

export interface SheetInfo {
  name: string;
  rows: number;
  cols: number;
}

export interface BookInfo {
  open?: boolean;
  /** Names this workbook: the edits made for it carry it. */
  book?: number;
  /** `sheets_current`'s answer: the file the workbook is in. */
  token?: string;
  name?: string;
  saved?: boolean;
  dirty?: boolean;
  sheets?: SheetInfo[];
  handoff?: string;
  message?: string;
  /** Said once on opening: an Excel file's read-only reason, or what stays in it untouched. */
  notice?: string;
  /** `sheets_look`'s answer: `off`, `same`, `reloaded` (then an open's reply), `ask` or `gone`. */
  state?: "off" | "same" | "reloaded" | "ask" | "gone" | "kept";
}

/** One edit as the assistant suggested it: `before` is what the cell holds now. */
export interface Edit {
  row: number;
  col: number;
  input: string;
  before: string;
}

export interface ChartSeries {
  name: string;
  /** The cells its numbers are in, as they were typed ("B2:B10"). */
  range?: string;
  values: (number | null)[];
  labels: string[];
}

export interface ChartData {
  /** Its number while the workbook is open. */
  id: number;
  kind: "bar" | "line" | "pie";
  title: string;
  /** The row and column of its top left cell, and how many of each it covers. */
  anchor: [number, number];
  size: [number, number];
  series: ChartSeries[];
}

/** Column letters: 0 is A, 25 is Z, 26 is AA. */
export function colName(col: number): string {
  let n = col + 1;
  let out = "";
  while (n > 0) {
    const r = (n - 1) % 26;
    out = String.fromCharCode(65 + r) + out;
    n = Math.floor((n - 1) / 26);
  }
  return out;
}

/** A1-style name of a cell (0-based row and column). */
export const cellRef = (row: number, col: number): string => `${colName(col)}${row + 1}`;

export const keyOf = (row: number, col: number): string => `${row},${col}`;

export const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));
