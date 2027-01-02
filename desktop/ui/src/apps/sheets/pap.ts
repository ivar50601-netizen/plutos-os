// Sheets' app verbs for the agent, the parts that need no page: reading a
// cell's A1 name, and planning `sheet.insert_row` as plain cell edits (the
// module has no row insert of its own). Inserting a row above row N moves
// every cell from row N down by one and moves the references in the sheet's
// formulas that point there, as a spreadsheet does; the plan is the edits
// that do it and the edits that take it back, one step either way.
//
// What a plan cannot move: references to this sheet from other sheets,
// whole-row ranges (5:7), charts, and a cell's number format and bold (they
// stay with the place, not the text). The page refuses an insert that would
// need any of them moved (namesSheet, hasRowRange, the sheet's charts), and
// the plan refuses one that would leave a moved cell under another cell's
// format, rather than corrupt the sheet: a host-side row insert would cover
// them all.
import type { SheetFormat } from "../../gen/apps/SheetFormat";
import { MAX_COLS, MAX_ROWS } from "./types";

export interface CellInput {
  row: number;
  col: number;
  input: string;
  /** Its number format and bold, as one word ("general" when plain). */
  style?: string;
  /** The number format it gets when written (one that undoes a step puts it back). */
  fmt?: SheetFormat;
}

/** The style of a plain cell. */
export const PLAIN = "general";

/** A cell's 0-based row and column from its A1 name ("B7", "$b$7"), or null. */
export function parseA1(name: string): { row: number; col: number } | null {
  const m = /^\$?([A-Za-z]{1,3})\$?(\d{1,7})$/.exec(name.trim());
  if (!m) return null;
  let col = 0;
  for (const ch of m[1]!.toUpperCase()) col = col * 26 + (ch.charCodeAt(0) - 64);
  const row = Number(m[2]);
  if (row < 1 || row > MAX_ROWS || col > MAX_COLS) return null;
  return { row: row - 1, col: col - 1 };
}

/** The formula parts of `input` outside quoted text, or none when it is not a
 * formula. */
function formulaParts(input: string): string[] {
  if (!input.startsWith("=")) return [];
  return input.split(/("(?:[^"]|"")*")/).filter((_, i) => i % 2 === 0);
}

/** A sheet name before `!`: quoted, or plain ASCII (the lead is the
 * character before it, or none at the start). */
const QUALIFIER = /(^|[^\p{L}\p{N}_.$'])('(?:[^']|'')+'|[A-Za-z_][A-Za-z0-9_.]*)!/gu;

/** The sheet names formula `input` uses, or null when it uses one this
 * reader can't be sure of: a 3D reference (Sheet1:Sheet3!A1) or a name it
 * can't read (one written with letters past ASCII and no quotes). A page that
 * moves references refuses then rather than guess. */
export function sheetNamesIn(input: string): string[] | null {
  const out: string[] = [];
  for (const part of formulaParts(input)) {
    let seen = 0;
    for (const m of part.matchAll(QUALIFIER)) {
      seen++;
      const name = m[2]!;
      const quoted = name.startsWith("'");
      const plain = quoted ? name.slice(1, -1).replace(/''/g, "'") : name;
      // Sheet:Sheet! (or 'Sheet:Sheet'!): a range of sheets.
      if (m[1] === ":" || plain.includes(":")) return null;
      out.push(plain);
    }
    // Every `!` outside quoted text ends a sheet name; one not read is one not understood.
    if (seen !== part.split("!").length - 1) return null;
  }
  return out;
}

/** Why a row insert is refused when a formula names sheets unreadably. */
export const UNREADABLE_NAME =
  "A formula names sheets in a way I can't read safely (like Sheet1:Sheet3!A1, or a name with letters outside English without quotes), so I can't insert rows safely yet.";

/** Whether formula `input` refers to sheet `sheet` by name (an unreadable
 * name counts, see sheetNamesIn). */
export function namesSheet(input: string, sheet: string): boolean {
  const names = sheetNamesIn(input);
  return names === null || names.some((n) => n.toLowerCase() === sheet.toLowerCase());
}

/** Whether formula `input` has a whole-row range such as 5:7 or $5:$7. */
export function hasRowRange(input: string): boolean {
  return formulaParts(input).some((part) => /(^|[^A-Za-z0-9_.$])\$?\d{1,7}:\$?\d{1,7}(?![0-9.])/.test(part));
}

/** The column number (1-based) of column letters, as A1 names count them. */
function colNumber(letters: string): number {
  let col = 0;
  for (const ch of letters.toUpperCase()) col = col * 26 + (ch.charCodeAt(0) - 64);
  return col;
}

/** A reference: an optional sheet name (`Sheet2!`, `'My marks'!`), then the
 * cell, not part of a longer name and not a function's name. */
const REF = /(^|[^A-Za-z0-9_.$!'])((?:'(?:[^']|'')+'|[A-Za-z_][A-Za-z0-9_.]*)!)?(\$?[A-Za-z]{1,3}\$?)(\d{1,7})(?![A-Za-z0-9_(.!])/g;

/**
 * `input` with every reference to a row at or below `at` (0-based) of this
 * sheet moved down one row; an input that is not a formula comes back as it
 * is. Null when a reference would go past the sheet's last row.
 */
export function shiftRefs(input: string, at: number, sheet: string): string | null {
  if (!input.startsWith("=")) return input;
  let past = false;
  // Text in quotes is never a reference: only the parts between are read.
  const parts = input.split(/("(?:[^"]|"")*")/);
  const out = parts.map((part, i) => {
    if (i % 2 === 1) return part;
    return part.replace(REF, (all, lead: string, qual: string | undefined, col: string, digits: string) => {
      // Past the sheet's last column or row it is a name, not a cell.
      if (colNumber(col.replace(/\$/g, "")) > MAX_COLS || Number(digits) < 1 || Number(digits) > MAX_ROWS) return all;
      if (qual !== undefined) {
        const name = qual.slice(0, -1);
        const plain = name.startsWith("'") ? name.slice(1, -1).replace(/''/g, "'") : name;
        if (plain.toLowerCase() !== sheet.toLowerCase()) return all;
      }
      const row = Number(digits);
      if (row - 1 < at) return all;
      if (row + 1 > MAX_ROWS) {
        past = true;
        return all;
      }
      return `${lead}${qual ?? ""}${col}${row + 1}`;
    });
  });
  return past ? null : out.join("");
}

export interface RowPlan {
  /** What to write: the moved cells, the emptied ones and the formulas whose
   * references moved. */
  edits: CellInput[];
  /** What puts every one of those cells back. */
  back: CellInput[];
}

/**
 * The edits that insert an empty row at `at` (0-based) into a sheet holding
 * `cells` (every non-empty cell); an error in words when it can't be done.
 */
export function insertRowPlan(cells: readonly CellInput[], at: number, sheet: string): RowPlan | { error: string } {
  const key = (row: number, col: number) => `${row},${col}`;
  const before = new Map<string, CellInput>();
  // Formats of every cell the module sent, the empty ones too.
  const styles = new Map<string, string>();
  for (const c of cells) {
    styles.set(key(c.row, c.col), c.style ?? PLAIN);
    if (c.input !== "") before.set(key(c.row, c.col), c);
    if (sheetNamesIn(c.input) === null) return { error: UNREADABLE_NAME };
  }
  const after = new Map<string, CellInput>();
  for (const c of before.values()) {
    const row = c.row >= at ? c.row + 1 : c.row;
    if (row >= MAX_ROWS) return { error: "The sheet's last row isn't empty, so there is no room for a new row." };
    if (row !== c.row && (c.style ?? PLAIN) !== (styles.get(key(row, c.col)) ?? PLAIN)) {
      return { error: "Cells below that row have their own formatting, which would end up on the wrong rows. Insert this row by hand." };
    }
    const input = shiftRefs(c.input, at, sheet);
    if (input === null) return { error: "A formula refers to the sheet's last row, so there is no room for a new row." };
    after.set(key(row, c.col), { row, col: c.col, input });
  }
  const edits: CellInput[] = [];
  const back: CellInput[] = [];
  const seen = new Set<string>();
  for (const c of [...after.values(), ...before.values()]) {
    const k = key(c.row, c.col);
    if (seen.has(k)) continue;
    seen.add(k);
    const was = before.get(k)?.input ?? "";
    const now = after.get(k)?.input ?? "";
    if (was === now) continue;
    edits.push({ row: c.row, col: c.col, input: now });
    back.push({ row: c.row, col: c.col, input: was });
  }
  return { edits, back };
}
