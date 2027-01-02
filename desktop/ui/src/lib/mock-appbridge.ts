// A stand-in for the app host (pikko-app), for UI tests only (never bundled
// into an app page). tests/harness.ts bundles this file and installs it before
// the page's own scripts: it plays WebKit's `pikko` message handler, records
// every call the page makes, and answers the Calculator's calls the way the
// real backend does (the real one is Rust: pikko_apps_core::calc, tested in
// Rust and in the rig). It is deliberately small: a sum parser, the grouping,
// the unit tables and a 30-row history, enough to drive the page.
import type { AppCall } from "../gen/apps/AppCall";
import type { AppEnvelope } from "../gen/apps/AppEnvelope";
import type { CalcState } from "../gen/apps/CalcState";
import type { ClockAlarm } from "../../../apps/clock/ui/gen/ClockAlarm";
import type { ClockCall } from "../../../apps/clock/ui/gen/ClockCall";
import type { ClockFound } from "../../../apps/clock/ui/gen/ClockFound";
import type { ClockTimer } from "../../../apps/clock/ui/gen/ClockTimer";
import type { ClockView } from "../../../apps/clock/ui/gen/ClockView";
import type { ConvCategory } from "../gen/apps/ConvCategory";
import type { HistoryRow } from "../gen/apps/HistoryRow";
import type { JobEnd } from "../gen/apps/JobEnd";
import type { JobView } from "../gen/apps/JobView";
import type { NotesSummary } from "../gen/apps/NotesSummary";
import type { Recovered } from "../gen/apps/Recovered";
import type { UnitGroup } from "../gen/apps/UnitGroup";
import type { ZipView } from "../gen/apps/ZipView";
import { DAYS, readTime, timeText } from "../../../apps/clock/ui/entry";
import { cellRef } from "../apps/sheets/types";

export interface MockNote {
  id: string;
  body: string;
  pinned: boolean;
  /** Unix seconds. */
  updated: number;
  /** What a start-up recovery replaced. */
  backup?: string;
}

/** Sheets: a chart the mock workbook has on sheet 0, drawn from cells of one column. */
export interface MockChart {
  id: number;
  kind: "bar" | "line" | "pie";
  title: string;
  anchor: [number, number];
  size: [number, number];
  /** "B2:B5" */
  values: string;
  labels: string;
}

/** Sheets: one workbook the host holds, for the PAP tests. */
export interface MockBook {
  /** The file's name, e.g. "Marks.pikkosheet". */
  name: string;
  /** The file it is in, as `sheets_current` names it. */
  token?: string;
  /** What was typed in each cell of sheet 0 ("Sheet1"), by A1 name; an empty cell has none. */
  cells: Record<string, string>;
  /** Sheet 0's number formats by A1 name (a cell without one is "general";
   * a formatted cell is sent even when empty). */
  formats?: Record<string, string>;
  /** The sheets after sheet 0. */
  others?: { name: string; cells: Record<string, string>; charts?: number }[];
  /** The charts sheet 0 has, or how many (with nothing in them). */
  charts?: number | MockChart[];
  /** The charts taken off it, as the module keeps them: with their places in the list. */
  off?: { at: number; chart: MockChart }[];
  /** What `sheets_look` says (default "off"). */
  look?: "off" | "same" | "ask";
  /** How long each `sheets_window` takes to answer, in ms. */
  windowDelayMs?: number;
}

/** Files: one item the host has. Tokens are 32 hex characters, as the
 * host's are; a renamed item gets a new token (the host forgets the old). */
export interface MockItem {
  token: string;
  name: string;
  /** The folder it is in; null for a place (Home). */
  parent: string | null;
  is_dir: boolean;
  /** In bytes; 1200 when unset. */
  size?: number;
  /** Unix seconds; a day in 2023 when unset. */
  modified?: number;
}

/** Files: a zip, and what the host says about it. */
export interface MockZip {
  /** The answer to a look: what is inside, or why it can't be opened. */
  inside: ZipView | { err: string };
  /** What is asked before its files are taken out, until `anyway`. */
  ask?: string;
  /** Why its files can't be taken out, when they can't. */
  refuse?: string;
  /** The person closes the folder dialog of "Extract to…". */
  closed?: boolean;
}

/** Files: what the host has. Every `files_*` call works on it, when set. */
export interface MockFs {
  /** Sidebar places, each a folder among `items` (Home first). */
  places: { id: string; label: string; token: string }[];
  items: MockItem[];
  /** What was moved to the Bin, newest last. */
  bin: MockItem[];
  /** The tokens `files_open` opened in another program. */
  opened: string[];
  /** What `files_drives` lists (none when unset). */
  drives?: { label: string; token: string; mounted: boolean; removable: boolean; network: boolean }[];
  /** The zips, by token. One that isn't among `items` is in a place Files can't show. */
  zips?: Record<string, MockZip>;
  /** What `files_jobs` says: a test sets these and sends the `files_jobs` event. */
  jobs?: JobView[];
  /** Each result is given once, as the host does. */
  ended?: JobEnd[];
  /** The token of what each job made, for its Undo. */
  made?: Record<number, string>;
  /** The items on a drive that has no Bin: `files_trash` leaves them where they are. */
  noBin?: string[];
  /** How many drives those are on (1 when unset). */
  noBinDrives?: number;
  /** Which limit `files_search` and `files_smart` say they stopped at (none: they looked everywhere). */
  stopped?: "time" | "items" | "depth" | "results";
}

/** Clock: what the host has. Every `clock_*` call works on it, when set. A change is told with a
 * `clock` event after the call's answer, or before it when `delays` holds the answer back. */
export interface MockClock {
  view: ClockView;
  /** What `clock_find_city` finds, by the beginning of a name. */
  places: ClockFound[];
  /** Whether the ringer is there again after `clock_try_again`, as it is unless this is false. */
  back?: boolean;
}

export interface MockApp {
  /** Notes: the files the host has (see answer(), the notes_* calls). */
  notes: MockNote[];
  bin: MockNote[];
  /** What `notes_list` says start-up recovery kept (said once). */
  recovered: Recovered[];
  /** What `notes_summarise` answers; the default is a plain answer from this device. */
  summary: NotesSummary | null;
  /** Every call's body, in the order the page made them. */
  calls: AppCall[];
  /** The tab each call named (Office), in the same order; undefined for none. */
  tabs: (number | undefined)[];
  /** What the host keeps for the page: `calc_load_state`'s state. */
  saved: CalcState | null;
  /** "western" or "indian" (LC_NUMERIC). */
  grouping: "western" | "indian";
  history: HistoryRow[];
  /** Canned answers by call name (Settings' pages): a value, or a host
   * refusal as `{ err: "words" }`. "prefs_get:<key>" and "prefs_set:<key>"
   * answer one setting, ahead of the plain call name. A call with none falls
   * through to the Calculator and Notes answers, else null. */
  replies: Record<string, unknown>;
  /** How long the answer to a call takes to reach the page, by call name
   * (ms): the host did it at once. */
  delays: Record<string, number>;
  /** Calls, by name, whose answer waits until `release` lets it go; the host does the
   * work only then (what they change is still there until it does). */
  held: string[];
  /** Answers every held call of that name, and holds no more. */
  release(call: string): void;
  /** Sheets: the workbook every `sheets_*` call works on, when set. */
  book: MockBook | null;
  /** The files exports made beside their document, by name. */
  made: string[];
  /** Files: the folders and files the host has, when set. */
  fs: MockFs | null;
  /** Clock: the alarms, timers, stopwatch and cities the host has, when set. */
  clock: MockClock | null;
  clear(): void;
}

declare global {
  interface Window {
    __mockApp?: MockApp;
  }
}

const U = (pairs: [string, string][]) => pairs.map(([id, label]) => ({ id, label }));
const UNITS: UnitGroup[] = [
  { category: "length", units: U([["mm", "Millimetres"], ["cm", "Centimetres"], ["m", "Metres"], ["km", "Kilometres"], ["in", "Inches"], ["ft", "Feet"], ["mi", "Miles"]]) },
  { category: "mass", units: U([["g", "Grams"], ["kg", "Kilograms"], ["t", "Tonnes"], ["oz", "Ounces"], ["lb", "Pounds"]]) },
  { category: "temperature", units: U([["C", "Celsius"], ["F", "Fahrenheit"], ["K", "Kelvin"]]) },
  { category: "volume", units: U([["ml", "Millilitres"], ["l", "Litres"], ["m3", "Cubic metres"], ["tsp", "Teaspoons"], ["cup", "Cups"], ["gal", "US gallons"]]) },
  { category: "area", units: U([["cm2", "Square centimetres"], ["m2", "Square metres"], ["km2", "Square kilometres"], ["ft2", "Square feet"], ["ac", "Acres"], ["ha", "Hectares"]]) },
  { category: "speed", units: U([["m/s", "Metres per second"], ["km/h", "Kilometres per hour"], ["mph", "Miles per hour"], ["kn", "Knots"]]) },
  { category: "data", units: U([["B", "Bytes"], ["kB", "Kilobytes"], ["MB", "Megabytes"], ["GB", "Gigabytes"], ["TB", "Terabytes"], ["KiB", "Kibibytes"], ["MiB", "Mebibytes"], ["GiB", "Gibibytes"], ["TiB", "Tebibytes"]]) },
];
const FACTORS: Record<string, Record<string, number>> = {
  length: { mm: 0.001, cm: 0.01, m: 1, km: 1000, in: 0.0254, ft: 0.3048, mi: 1609.344 },
  mass: { g: 0.001, kg: 1, t: 1000, oz: 0.028349523125, lb: 0.45359237 },
  volume: { ml: 0.001, l: 1, m3: 1000, tsp: 0.00492892159375, cup: 0.2365882365, gal: 3.785411784 },
  area: { cm2: 0.0001, m2: 1, km2: 1e6, ft2: 0.09290304, ac: 4046.8564224, ha: 10000 },
  speed: { "m/s": 1, "km/h": 1 / 3.6, mph: 0.44704, kn: 1852 / 3600 },
  data: { B: 1, kB: 1e3, MB: 1e6, GB: 1e9, TB: 1e12, KiB: 1024, MiB: 1048576, GiB: 1073741824, TiB: 1099511627776 },
};

class CalcErr extends Error {}
const DIV0 = "Cannot divide by zero";
const SYNTAX = "That isn't a sum I can read";
const DOMAIN = "That has no answer";

/** The engine's grammar in a few lines (the real one is pikko_apps_core::calc). */
function evaluate(src: string, scientific: boolean, degrees: boolean): number {
  const toks = src.match(/\d+\.?\d*|\.\d+|[a-z]+|π|[+\-−×÷*/^()!%]/g);
  if (!toks || toks.join("").length !== src.replace(/\s/g, "").length) throw new CalcErr(SYNTAX);
  let i = 0;
  const peek = () => toks[i];
  const next = () => toks[i++];
  const rad = (x: number) => (degrees ? (x * Math.PI) / 180 : x);
  const deg = (x: number) => (degrees ? (x * 180) / Math.PI : x);
  const FN: Record<string, (x: number) => number> = {
    sin: (x) => Math.sin(rad(x)), cos: (x) => Math.cos(rad(x)), tan: (x) => Math.tan(rad(x)),
    asin: (x) => deg(Math.asin(x)), acos: (x) => deg(Math.acos(x)), atan: (x) => deg(Math.atan(x)),
    ln: Math.log, log: Math.log10, exp: Math.exp, sqrt: Math.sqrt,
  };
  function expr(): number {
    let v = term();
    for (;;) {
      const t = peek();
      if (t === "+") { next(); v += term(); }
      else if (t === "-" || t === "−") { next(); v -= term(); }
      else return v;
    }
  }
  function term(): number {
    let v = unary();
    for (;;) {
      const t = peek();
      if (t === "*" || t === "×") { next(); v *= unary(); }
      else if (t === "/" || t === "÷") { next(); const d = unary(); if (d === 0) throw new CalcErr(DIV0); v /= d; }
      else return v;
    }
  }
  function unary(): number {
    const t = peek();
    if (t === "-" || t === "−") { next(); return -unary(); }
    if (t === "+") { next(); return unary(); }
    return power();
  }
  function power(): number {
    const b = postfix();
    if (peek() === "^") { next(); return b ** unary(); }
    return b;
  }
  function postfix(): number {
    let v = atom();
    for (;;) {
      if (peek() === "!") { next(); if (v < 0 || v > 170 || !Number.isInteger(v)) throw new CalcErr(DOMAIN); let f = 1; for (let k = 2; k <= v; k++) f *= k; v = f; }
      else if (peek() === "%") { next(); v /= 100; }
      else return v;
    }
  }
  function atom(): number {
    const t = next();
    if (t === undefined) throw new CalcErr(SYNTAX);
    if (/^[\d.]/.test(t)) return Number.parseFloat(t);
    if (t === "(") { const v = expr(); if (next() !== ")") throw new CalcErr(SYNTAX); return v; }
    if (t === "π") return Math.PI;
    if (t === "e") return Math.E;
    const f = FN[t];
    if (f && scientific && next() === "(") { const v = expr(); if (next() !== ")") throw new CalcErr(SYNTAX); const r = f(v); if (!Number.isFinite(r)) throw new CalcErr(DOMAIN); return r; }
    throw new CalcErr(SYNTAX);
  }
  const v = expr();
  if (i !== toks.length) throw new CalcErr(SYNTAX);
  if (!Number.isFinite(v)) throw new CalcErr(DOMAIN);
  return v;
}

function group(int: string, g: "western" | "indian"): string {
  let out = "";
  for (let k = 0; k < int.length; k++) {
    const rem = int.length - k;
    if (k > 0 && (g === "western" ? rem % 3 === 0 : rem === 3 || (rem > 3 && (rem - 3) % 2 === 0))) out += ",";
    out += int[k];
  }
  return out;
}

function format(v: number, g: "western" | "indian"): string {
  if (v === 0) return "0";
  // As the host does: 12 digits, and an exponent from 1e+12 up and below 1e-6.
  const [mant, power] = Math.abs(v).toExponential(11).split("e") as [string, string];
  const exp = Number(power);
  if (exp < -6 || exp >= 12) return `${v < 0 ? "-" : ""}${mant.replace(/\.?0+$/, "")}e${exp < 0 ? "-" : "+"}${Math.abs(exp)}`;
  const s = String(Number.parseFloat(Math.abs(v).toPrecision(12)));
  const [int, frac] = s.split(".");
  return (v < 0 ? "-" : "") + group(int!, g) + (frac ? `.${frac}` : "");
}

function convert(category: ConvCategory, from: string, to: string, value: string): number | null {
  const t = value.replace(/[,\s]/g, "");
  if (t === "") return null;
  if (!/^-?(\d+\.?\d*|\.\d+)$/.test(t)) throw new CalcErr(SYNTAX);
  const v = Number.parseFloat(t);
  if (category === "temperature") {
    const k = from === "C" ? v + 273.15 : from === "F" ? ((v - 32) * 5) / 9 + 273.15 : v;
    const r = to === "C" ? k - 273.15 : to === "F" ? ((k - 273.15) * 9) / 5 + 32 : k;
    return Math.round(r * 1e9) / 1e9;
  }
  const f = FACTORS[category]!;
  if (f[from] === undefined || f[to] === undefined) throw new CalcErr(SYNTAX);
  return (v * f[from]!) / f[to]!;
}

/** The calls `held` is holding, with what answers each. */
let waiting: { call: string; answer: () => void }[] = [];

const mock: MockApp = {
  notes: [],
  bin: [],
  recovered: [],
  summary: null,
  calls: [],
  tabs: [],
  saved: null,
  grouping: "indian",
  history: [],
  replies: {},
  delays: {},
  held: [],
  release(call: string) {
    mock.held = mock.held.filter((c) => c !== call);
    const go = waiting.filter((w) => w.call === call);
    waiting = waiting.filter((w) => w.call !== call);
    go.forEach((w) => w.answer());
  },
  book: null,
  made: [],
  fs: null,
  clock: null,
  clear() {
    mock.calls.length = 0;
    mock.tabs.length = 0;
  },
};

class HostErr extends Error {}

const ITEM = /^(\s*)- \[( |x|X)\] /;

function titleOf(body: string): string {
  const line = body.split("\n").map((l) => l.trim()).find((l) => l !== "");
  return [...(line ?? "")].slice(0, 80).join("");
}

function noteView(n: MockNote) {
  return { id: n.id, body: n.body, pinned: n.pinned, updated: n.updated, backup: n.backup ?? null };
}

function noteOf(id: string): MockNote {
  const n = mock.notes.find((x) => x.id === id);
  if (!n) throw new HostErr("That note isn't there any more.");
  return n;
}

const A1 = /^([A-Z]+)(\d+)$/;

/** A cell of the mock workbook as the module sends it (shown as typed). */
function cellData(sheet: number, row: number, col: number, input: string, fmt = "general") {
  const kind = input === "" ? "empty" : /^-?\d+(\.\d+)?$/.test(input) ? "num" : "text";
  return { sheet, row, col, shown: input, input, fmt, bold: false, kind };
}

function sheetCells(book: MockBook, sheet: number): Record<string, string> {
  return sheet === 0 ? book.cells : (book.others?.[sheet - 1]?.cells ?? {});
}

/** The cells of a sheet the module has: typed in, or (sheet 0) formatted. */
function bookCells(book: MockBook, sheet: number): { row: number; col: number; input: string; fmt: string }[] {
  const cells = sheetCells(book, sheet);
  const formats = sheet === 0 ? (book.formats ?? {}) : {};
  const names = new Set([...Object.keys(cells), ...Object.keys(formats)]);
  return [...names].map((name) => {
    const m = A1.exec(name)!;
    let col = 0;
    for (const ch of m[1]!) col = col * 26 + (ch.charCodeAt(0) - 64);
    return { row: Number(m[2]) - 1, col: col - 1, input: cells[name] ?? "", fmt: formats[name] ?? "general" };
  });
}

function setCell(book: MockBook, sheet: number, row: number, col: number, input: string) {
  const name = cellRef(row, col);
  const cells = sheetCells(book, sheet);
  if (input === "") delete cells[name];
  else cells[name] = input;
  return cellData(sheet, row, col, input, sheet === 0 ? (book.formats?.[name] ?? "general") : "general");
}

/** The workbook each tab holds, by the tab's number: another number each time
 * one is opened or made, as the host names them. */
const bookIds = new Map<number | undefined, number>();
let nextBook = 1;

/** What the cells of a range in one column ("B2:B5") hold. */
function column(book: MockBook, range: string): string[] {
  const [from, to] = range.split(":").map((ref) => A1.exec(ref)!);
  return Array.from({ length: Number(to![2]) - Number(from![2]) + 1 }, (_, i) => book.cells[`${from![1]}${Number(from![2]) + i}`] ?? "");
}

/** A chart as the module sends it. */
function chartData(book: MockBook, { values, labels, ...c }: MockChart) {
  const numbers = column(book, values).map((v) => (v === "" || Number.isNaN(Number(v)) ? null : Number(v)));
  return { ...c, series: [{ name: c.title, range: values, values: numbers, labels: labels === "" ? [] : column(book, labels) }] };
}

/** The Sheets calls, answered from `mock.book` (null: not a Sheets call). */
function answerBook(book: MockBook, body: AppCall): { ok: unknown } | null {
  const base = book.name.replace(/\.[^.]*$/, "");
  const tab = mock.tabs.at(-1);
  if (/^sheets_(open|new|take_theirs|recover_take)$/.test(body.call) || !bookIds.has(tab)) bookIds.set(tab, nextBook++);
  const id = bookIds.get(tab)!;
  const args: object = "args" in body ? body.args : {};
  if ("book" in args && args.book !== id) throw new HostErr("Another workbook is open in this window now, so I left it as it is.");
  switch (body.call) {
    case "sheets_current":
    case "sheets_new":
    case "sheets_take_theirs":
    case "sheets_recover_take":
    case "sheets_open": {
      const names = ["Sheet1", ...(book.others ?? []).map((o) => o.name)];
      const sheets = names.map((name, i) => {
        const cells = bookCells(book, i);
        return { name, rows: Math.max(0, ...cells.map((c) => c.row + 1)), cols: Math.max(0, ...cells.map((c) => c.col + 1)) };
      });
      const file = body.call === "sheets_current" && book.token ? { token: book.token } : {};
      return { ok: { open: true, book: id, name: book.name, saved: true, dirty: false, sheets, ...file } };
    }
    case "sheets_window": {
      const a = body.args;
      const cells = bookCells(book, a.sheet)
        .filter((c) => c.row >= a.row0 && c.row < a.row0 + Math.min(a.rows, 60) && c.col >= a.col0 && c.col < a.col0 + Math.min(a.cols, 30))
        .map((c) => cellData(a.sheet, c.row, c.col, c.input, c.fmt));
      return { ok: { sheet: a.sheet, row0: a.row0, col0: a.col0, cells } };
    }
    case "sheets_set_cell":
      return { ok: { cells: [setCell(book, body.args.sheet, body.args.row, body.args.col, body.args.input)] } };
    case "sheets_apply":
      if (body.args.edits.length > 500) throw new HostErr("That is too many changes at once.");
      return { ok: { cells: body.args.edits.map((e) => setCell(book, body.args.sheet, e.row, e.col, e.input)) } };
    case "sheets_save":
      return { ok: { name: book.name } };
    case "sheets_export":
      mock.made.push(`${base}.${body.args.format}`);
      return { ok: { name: `${base}.${body.args.format}` } };
    case "sheets_look":
      return { ok: { state: book.look ?? "off" } };
    case "sheets_recover_find":
      return { ok: { found: false } };
    case "sheets_charts": {
      if (body.args.sheet === 0 && Array.isArray(book.charts)) return { ok: { charts: book.charts.map((c) => chartData(book, c)) } };
      const n = body.args.sheet === 0 ? Number(book.charts ?? 0) : (book.others?.[body.args.sheet - 1]?.charts ?? 0);
      return { ok: { charts: Array.from({ length: n }, (_, i) => ({ id: i + 1, kind: "bar", title: "Marks", anchor: [i * 10, 3], size: [9, 4], series: [] })) } };
    }
    case "sheets_chart_add": {
      const a = body.args;
      const all = (book.charts ??= []) as MockChart[];
      const id = 100 + all.length;
      all.push({ id, kind: a.kind, title: a.title, anchor: [30, 0], size: [9, 4], values: a.values, labels: a.labels ?? "" });
      return { ok: { charts: all.map((c) => chartData(book, c)), added: id } };
    }
    case "sheets_chart_place": {
      const a = body.args;
      const c = (book.charts as MockChart[]).find((x) => x.id === a.chart);
      if (!c) throw new HostErr("That chart isn't there any more.");
      c.anchor = [a.row, a.col];
      c.size = [a.rows, a.cols];
      return { ok: null };
    }
    case "sheets_chart_remove": {
      const all = book.charts as MockChart[];
      const at = all.findIndex((c) => c.id === body.args.chart);
      if (at < 0) throw new HostErr("That chart isn't there any more.");
      (book.off ??= []).push({ at, chart: all.splice(at, 1)[0]! });
      return { ok: null };
    }
    case "sheets_chart_restore": {
      const i = (book.off ?? []).findIndex((o) => o.chart.id === body.args.chart);
      if (i < 0) throw new HostErr("That chart isn't there any more.");
      const { at, chart } = book.off!.splice(i, 1)[0]!;
      (book.charts as MockChart[]).splice(at, 0, chart);
      return { ok: null };
    }
    case "sheets_autosave":
      return { ok: null };
  }
  return null;
}

/** A fresh token: 32 hex characters, as the host mints them. */
function newToken(): string {
  return crypto.randomUUID().replace(/-/g, "");
}

function itemOf(fs: MockFs, token: string): MockItem {
  const it = fs.items.find((x) => x.token === token);
  if (!it) throw new HostErr("That isn't there any more.");
  return it;
}

function entryOf(fs: MockFs, it: MockItem) {
  const ext = /\.([a-z0-9]+)$/i.exec(it.name)?.[1]?.toLowerCase();
  const kind = it.is_dir ? "folder" : ext === "pdf" ? "pdf" : ext === "txt" ? "text" : ext === "docx" ? "document" : ext === "zip" ? "archive" : "other";
  return { token: it.token, name: it.name, kind, size: it.is_dir ? 0 : (it.size ?? 1200), modified: it.modified ?? 1_700_000_000, is_dir: it.is_dir, hidden: it.name.startsWith("."), link_outside: false, items: it.is_dir ? fs.items.filter((x) => x.parent === it.token && !x.name.startsWith(".")).length : null };
}

const PLACE_KINDS = ["home", "desktop", "documents", "downloads", "pictures", "music", "videos", "recent", "bin"];

/** The Files calls, answered from `mock.fs` (null: not a Files call). */
function answerFs(fs: MockFs, body: AppCall): { ok: unknown } | null {
  const crumbs = (token: string) => {
    const out: { label: string; token: string }[] = [];
    for (let it: MockItem | undefined = itemOf(fs, token); it; it = it.parent === null ? undefined : itemOf(fs, it.parent)) {
      out.unshift({ label: it.name, token: it.token });
    }
    return out;
  };
  const unique = (parent: string, name: string) => {
    const taken = (n: string) => fs.items.some((x) => x.parent === parent && x.name === n);
    if (!taken(name)) return name;
    for (let i = 2; ; i++) if (!taken(`${name} (${i})`)) return `${name} (${i})`;
  };
  const named = (name: string) => {
    if (name.trim() === "" || name.includes("/") || name === "." || name === "..") throw new HostErr("That name can't be used.");
  };
  const zipOf = (token: string): MockZip => {
    const zip = fs.zips?.[token];
    if (!zip) throw new HostErr("That isn't there any more.");
    return zip;
  };
  switch (body.call) {
    case "files_places":
      // As the host does, a place's kind is its id (the side bar draws its picture by it).
      return { ok: fs.places.map((p) => ({ ...p, kind: PLACE_KINDS.includes(p.id) ? p.id : "documents" })) };
    case "files_drives":
      return { ok: fs.drives ?? [] };
    case "files_bin_list":
      return { ok: { items: fs.bin.map((b) => ({ token: b.token, name: b.name, original_dir: "~", deleted_at: null, goes_in_days: 30 })), moved: [] } };
    case "files_list": {
      // A file's token lists the folder it is in.
      const it = itemOf(fs, body.args.token);
      const dir = it.is_dir ? it : itemOf(fs, it.parent!);
      if (fs.places.some((p) => p.id === "recent" && p.token === dir.token)) {
        const files = fs.items.filter((x) => !x.is_dir).map((x) => entryOf(fs, x));
        return { ok: { crumbs: crumbs(dir.token), entries: files.sort((a, b) => b.modified - a.modified), next_offset: null, stopped: fs.stopped ?? null } };
      }
      return { ok: { crumbs: crumbs(dir.token), entries: fs.items.filter((x) => x.parent === dir.token).map((x) => entryOf(fs, x)), next_offset: null, stopped: null } };
    }
    case "files_smart": {
      const { which } = body.args;
      const entries = fs.items
        .filter((x) => !x.is_dir)
        .map((x) => entryOf(fs, x))
        .filter((e) => which === "recent" || (which === "documents" && (e.kind === "document" || e.kind === "pdf")) || (which === "large_files" && e.size >= 100_000_000));
      return { ok: { crumbs: [], entries, next_offset: null, stopped: fs.stopped ?? null } };
    }
    case "files_search": {
      // What is anywhere under the folder, by name (any case).
      const under = (it: MockItem): boolean => {
        for (let p = it.parent; p !== null; p = fs.items.find((x) => x.token === p)?.parent ?? null) if (p === body.args.token) return true;
        return false;
      };
      const needle = body.args.text.trim().toLowerCase();
      const entries = fs.items.filter((x) => under(x) && x.name.toLowerCase().includes(needle)).map((x) => entryOf(fs, x));
      return { ok: { crumbs: [], entries, next_offset: null, stopped: fs.stopped ?? null } };
    }
    case "files_preview":
      if (fs.zips?.[itemOf(fs, body.args.token).token]) return { ok: { kind: "zip" } };
      return { ok: { kind: "none", reason: "No preview." } };
    case "files_open": {
      const it = itemOf(fs, body.args.token);
      if (it.is_dir) return { ok: { kind: "folder" } };
      if (fs.zips?.[it.token]) return { ok: { kind: "zip" } };
      fs.opened.push(it.token);
      return { ok: { kind: "opened" } };
    }
    case "files_new_folder": {
      const dir = itemOf(fs, body.args.parent);
      if (!dir.is_dir) throw new HostErr("That isn't a folder.");
      named(body.args.name);
      const it: MockItem = { token: newToken(), name: unique(dir.token, body.args.name), parent: dir.token, is_dir: true };
      fs.items.push(it);
      return { ok: entryOf(fs, it) };
    }
    case "files_rename": {
      const it = itemOf(fs, body.args.token);
      named(body.args.name);
      if (it.parent === null) throw new HostErr("That can't be renamed.");
      if (fs.items.some((x) => x !== it && x.parent === it.parent && x.name === body.args.name)) {
        throw new HostErr("Something with that name is already there.");
      }
      const now: MockItem = { ...it, token: newToken(), name: body.args.name };
      fs.items = fs.items.map((x) => (x === it ? now : x.parent === it.token ? { ...x, parent: now.token } : x));
      // It is the same zip, and the job that made it still finds it.
      const zip = fs.zips?.[it.token];
      if (zip) fs.zips![now.token] = zip;
      for (const [job, token] of Object.entries(fs.made ?? {})) if (token === it.token) fs.made![Number(job)] = now.token;
      return { ok: entryOf(fs, now) };
    }
    case "files_trash": {
      let count = 0;
      const no_bin: string[] = [];
      for (const t of body.args.tokens) {
        const it = fs.items.find((x) => x.token === t);
        if (!it || it.parent === null) continue;
        if (fs.noBin?.includes(t)) {
          no_bin.push(t);
          continue;
        }
        fs.items = fs.items.filter((x) => x !== it);
        fs.bin.push(it);
        count++;
      }
      // As the host: the message says nothing of what has no Bin.
      const message = count === 0 ? "" : count === 1 ? "Moved 1 item to the Bin." : `Moved ${count} items to the Bin.`;
      const no_bin_drives = no_bin.length === 0 ? 0 : (fs.noBinDrives ?? 1);
      return { ok: { message, count, failed: body.args.tokens.length - count, undoable: count > 0, no_bin, no_bin_drives } };
    }
    case "files_delete_forever": {
      // As the host: only what is in the Bin, or on a drive that has no Bin.
      let count = 0;
      for (const t of body.args.tokens) {
        if (fs.noBin?.includes(t) && fs.items.some((x) => x.token === t)) fs.items = fs.items.filter((x) => x.token !== t);
        else if (fs.bin.some((x) => x.token === t)) fs.bin = fs.bin.filter((x) => x.token !== t);
        else continue;
        count++;
      }
      const failed = body.args.tokens.length - count;
      const message = count === 1 ? "Deleted 1 item." : `Deleted ${count} items.`;
      return { ok: { message, count, failed, undoable: false } };
    }
    case "files_zip_look": {
      const { inside } = zipOf(body.args.token);
      if ("err" in inside) throw new HostErr(inside.err);
      return { ok: inside };
    }
    case "files_zip_extract":
    case "files_zip_extract_to": {
      const zip = zipOf(body.args.token);
      if (zip.refuse !== undefined) throw new HostErr(zip.refuse);
      if (zip.ask !== undefined && !body.args.anyway) return { ok: { kind: "ask", message: zip.ask } };
      return { ok: { kind: body.call === "files_zip_extract_to" && zip.closed ? "cancelled" : "started" } };
    }
    case "files_compress":
      body.args.tokens.forEach((t) => itemOf(fs, t));
      return { ok: { kind: "started" } };
    case "files_jobs": {
      const ended = fs.ended ?? [];
      fs.ended = [];
      fs.made ??= {};
      for (const e of ended) if (e.made) fs.made[e.job] = e.made.token;
      return { ok: { jobs: fs.jobs ?? [], ended } };
    }
    case "files_job_cancel":
      fs.jobs = (fs.jobs ?? []).map((j) => (j.job === body.args.job ? { ...j, state: "stopping" } : j));
      return { ok: null };
    case "files_job_undo": {
      const it = itemOf(fs, fs.made?.[body.args.job] ?? "");
      fs.items = fs.items.filter((x) => x !== it);
      fs.bin.push(it);
      return { ok: { message: "Undone.", count: 1, failed: 0, undoable: false } };
    }
  }
  return null;
}

/** The calls that need the ringer. */
const RINGER = /^clock_(say|hear|put_back|set_alarm|switch_alarm|delete_alarm|(start|pause|resume|stop)_timer)$/;
const NO_RINGER = "Alarms aren't working right now.";
const NOT_THERE = "That one isn't there any more.";
const NOT_CLEAR = "I didn't get that. Try “Wake me at 8 tomorrow” or “10 minutes for rice”.";
const NEXT = "Next alarm in 9 hours 12 minutes. Keep the lid open.";
/** As the host says them (desktop/apps-core/src/clock/stopwatch.rs, kept.rs). */
const TOO_MANY_LAPS = "That's 99 laps, the most Clock can keep.";
const TOO_MANY_CITIES = "That's 30 cities, the most Clock can keep. Remove one first.";

/** When `view` was last brought up to now. */
let clockAt: number | null = null;
/** The last alarm or timer that was taken away: the only one that can be put back. */
let taken: ClockAlarm | ClockTimer | null = null;
// A message comes after the promise the call is answered with, also while a test has the timers stand.
const clockChanged = new MessageChannel();
clockChanged.port1.onmessage = () => window.__pikko?.onEvent(JSON.stringify({ event: "clock", data: mock.clock?.view }));

function clockTime({ h12 }: ClockView, minutes: number): string {
  const at = minutes % (24 * 60);
  return timeText(at, h12) + (h12 ? (at >= 12 * 60 ? " PM" : " AM") : "");
}

function daysText(days: number): string {
  if (days === 0b111_1111) return "Every day";
  if (days === 0b001_1111) return "Weekdays";
  return DAYS.filter((_, i) => days & (1 << i)).join(" and ");
}

function answerClock({ view, places, back }: MockClock, sent: { call: string }): { ok: unknown } | null {
  if (!sent.call.startsWith("clock_")) return null;
  const body = sent as ClockCall;
  if (view.ringer !== "here" && RINGER.test(body.call)) throw new HostErr(NO_RINGER);
  const now = Date.now();
  const passed = Math.max(0, now - (clockAt ?? now));
  clockAt = now;
  for (const t of view.timers) if (!t.paused) t.left_ms = Math.max(0, t.left_ms - passed);
  if (view.stopwatch.runs) view.stopwatch.elapsed_ms += passed;

  const tell = (ok: unknown = null) => {
    clockChanged.port2.postMessage(null);
    return { ok };
  };
  const inList = <T extends { id: number }>(list: T[], id: number): T => {
    const it = list.find((x) => x.id === id);
    if (!it) throw new HostErr(NOT_THERE);
    return it;
  };
  const freeId = () => Math.max(0, ...view.alarms.map((a) => a.id), ...view.timers.map((t) => t.id), taken?.id ?? 0) + 1;
  const keep = (alarm: ClockAlarm) => {
    const rest = view.alarms.filter((a) => a.id !== alarm.id);
    view.alarms = [...rest, alarm].sort((a, b) => a.hour * 60 + a.minute - b.hour * 60 - b.minute);
    return tell({ id: alarm.id });
  };
  /** Whether that time of the day is still to come today. */
  const later = (minutes: number) => minutes > (readTime(view.time, false, false) ?? 0);
  const alarm = (id: number, hour: number, minute: number, days: number, name: string, on: boolean, date: string | null): ClockAlarm => {
    const day = days === 0 ? (date ?? (later(hour * 60 + minute) ? "Today" : "Tomorrow")) : null;
    return { id, hour, minute, time: clockTime(view, hour * 60 + minute), when: day ?? daysText(days), days, date: day, name, on };
  };
  const ready = (seconds: number) => {
    const [hour = 0, minute = 0] = view.time.split(":").map((n) => Number.parseInt(n, 10));
    return `Ready at ${clockTime(view, hour * 60 + minute + Math.round(seconds / 60))}`;
  };
  const timer = (seconds: number, name: string) => {
    const id = freeId();
    const label = `${Math.round(seconds / 60)} minute timer`;
    view.timers.push({ id, name, label, when: ready(seconds), paused: false, length_s: seconds, left_ms: seconds * 1000 });
    return tell({ id });
  };

  switch (body.call) {
    case "clock_state":
      return { ok: view };
    case "clock_try_again":
      // As the host does: it asks, and tells what it heard.
      view.ringer = "asked";
      view.sentence = "";
      setTimeout(() => {
        view.ringer = back === false ? "gone" : "here";
        view.sentence = back === false ? NO_RINGER : NEXT;
        clockChanged.port2.postMessage(null);
      }, 50);
      return tell();
    case "clock_say": {
      const { text, half } = body.args;
      const said = (made: { ok: unknown }) => ({ ok: { ...(made.ok as { id: number }), which: null } });
      const minutes = /^(\d+) minutes?(?: for (.+))?$/i.exec(text);
      const time = /\bat (\d{1,2})(?::(\d\d))?(?: ?([ap])m)?\b/i.exec(text);
      if (minutes) return said(timer(Number(minutes[1]) * 60, minutes[2] ?? ""));
      if (!time) throw new HostErr(NOT_CLEAR);
      const [hour, minute] = [Number(time[1]) % 24, Number(time[2] ?? 0)];
      // As the ringer does on a 12-hour clock: an hour without AM or PM is asked about.
      const pm = time[3] ? time[3].toLowerCase() === "p" : half ? half === "pm" : null;
      if (view.h12 && hour <= 12 && pm === null) {
        const question = hour % 12 === 0 ? "Noon or midnight?" : "Morning or evening?";
        return { ok: { id: null, which: { question, am: clockTime(view, (hour % 12) * 60 + minute), pm: clockTime(view, (hour % 12 + 12) * 60 + minute) } } };
      }
      const at = view.h12 && hour <= 12 ? (hour % 12) + (pm ? 12 : 0) : hour;
      return said(keep(alarm(freeId(), at, minute, 0, "", true, null)));
    }
    case "clock_set_alarm": {
      const { id, hour, minute, days, name, on } = body.args;
      const was = id === null ? null : inList(view.alarms, id);
      // As the host does: a one-time alarm keeps its day while that is still to come at the new time.
      const ahead = was?.date === "Today" ? later(hour * 60 + minute) : true;
      const date = was?.days === 0 && days === 0 && ahead ? was.date : null;
      return keep(alarm(id ?? freeId(), hour, minute, days, name, on, date));
    }
    case "clock_switch_alarm":
      inList(view.alarms, body.args.id).on = body.args.on;
      return tell();
    case "clock_delete_alarm":
      taken = inList(view.alarms, body.args.id);
      view.alarms = view.alarms.filter((a) => a !== taken);
      return tell();
    case "clock_start_timer":
      return timer(body.args.seconds, body.args.name);
    case "clock_pause_timer":
    case "clock_resume_timer": {
      const t = inList(view.timers, body.args.id);
      t.paused = body.call === "clock_pause_timer";
      t.when = t.paused ? "Paused" : ready(t.left_ms / 1000);
      return tell();
    }
    case "clock_stop_timer":
      taken = inList(view.timers, body.args.id);
      view.timers = view.timers.filter((t) => t !== taken);
      return tell();
    case "clock_put_back": {
      if (taken?.id !== body.args.id) throw new HostErr(NOT_THERE);
      const back = taken;
      taken = null;
      if ("hour" in back) keep(back);
      else view.timers.push(back);
      return tell();
    }
    case "clock_stopwatch": {
      const w = view.stopwatch;
      const { press } = body.args;
      if (press === "lap") {
        if (w.laps.length >= 99) throw new HostErr(TOO_MANY_LAPS);
        w.laps.push(w.elapsed_ms - w.laps.reduce((sum, ms) => sum + ms, 0));
      } else if (press === "reset") view.stopwatch = { runs: false, elapsed_ms: 0, laps: [] };
      else w.runs = press === "start";
      return tell();
    }
    case "clock_find_city": {
      const text = body.args.text.toLowerCase();
      return { ok: { cities: places.filter((p) => p.name.toLowerCase().startsWith(text)).slice(0, 6) } };
    }
    case "clock_add_city": {
      const { id, at } = body.args;
      if (!view.cities.some((c) => c.id === id)) {
        if (view.cities.length >= 30) throw new HostErr(TOO_MANY_CITIES);
        view.cities.splice(at ?? view.cities.length, 0, { id, name: inList(places, id).name, time: view.time, apart: "The same time as you" });
      }
      return tell();
    }
    case "clock_remove_city":
      view.cities = view.cities.filter((c) => c.id !== body.args.id);
      return tell();
  }
  return { ok: null };
}

/** The document or deck each tab holds, by the tab's number; another number
 * each time one is opened or made, as the host names them. */
const docIds = new Map<number | undefined, number>();
let nextDoc = 1;

/** `answer`, with the host's rule for Docs and Slides: a call for a document
 * the tab doesn't hold any more is refused, and does nothing. */
function answerDoc(body: AppCall): unknown {
  const tab = mock.tabs.at(-1);
  const args: object = "args" in body ? body.args : {};
  if (/^(docs|slides)_/.test(body.call) && "doc" in args && args.doc !== (docIds.get(tab) ?? 0)) {
    const kind = body.call.startsWith("docs") ? "document" : "deck";
    const what = body.call.endsWith("_add_image") ? "the picture wasn't added" : "nothing was saved";
    throw new HostErr(`Another ${kind} is open here now, so ${what}.`);
  }
  const r = answer(body);
  if (/^(docs|slides)_/.test(body.call) && r && typeof r === "object" && "body_url" in r) {
    docIds.set(tab, nextDoc++);
    return { ...r, doc: docIds.get(tab) };
  }
  return r;
}

/** The `replies` name a call is answered by: "prefs_get:<key>" (or
 * "prefs_set:<key>") when the test gave that setting its own answer, else the
 * call's name. */
function replyName(body: AppCall): string {
  if (body.call === "prefs_get" || body.call === "prefs_set") {
    const keyed = `${body.call}:${body.args.pref}`;
    if (Object.prototype.hasOwnProperty.call(mock.replies, keyed)) return keyed;
  }
  return body.call;
}

function answer(body: AppCall): unknown {
  // Office: each recent file's picture, by its token.
  if (body.call === "office_preview") {
    return (mock.replies.office_preview as Record<string, unknown> | undefined)?.[body.args.token] ?? { state: "none", why: "gone" };
  }
  const name = replyName(body);
  if (Object.prototype.hasOwnProperty.call(mock.replies, name)) {
    const r = mock.replies[name] as { err?: unknown } | null;
    if (r && typeof r === "object" && typeof r.err === "string" && Object.keys(r).length === 1) {
      throw new HostErr(r.err);
    }
    return r;
  }
  if (mock.book) {
    const r = answerBook(mock.book, body);
    if (r) return r.ok;
  }
  if (mock.fs) {
    const r = answerFs(mock.fs, body);
    if (r) return r.ok;
  }
  if (mock.clock) {
    const r = answerClock(mock.clock, body);
    if (r) return r.ok;
  }
  switch (body.call) {
    case "docs_export":
    case "slides_export": {
      const name = `Untitled.${body.args.format}`;
      mock.made.push(name);
      return { name };
    }
    case "app_ready":
      return { state: null };
    case "calc_grouping":
      return { grouping: mock.grouping };
    case "calc_load_state":
      return { state: mock.saved, units: UNITS };
    case "calc_save_state":
      mock.saved = body.args.state;
      mock.history = body.args.state.history.slice(0, 30);
      return null;
    case "calc_eval": {
      try {
        const v = evaluate(body.args.expr, body.args.mode === "scientific", body.args.angle === "degrees");
        const text = format(v, mock.grouping);
        mock.history = [{ expr: body.args.expr, result: text }, ...mock.history].slice(0, 30);
        return { text, error: null, history: mock.history };
      } catch (e) {
        return { text: "", error: e instanceof CalcErr ? e.message : SYNTAX, history: mock.history };
      }
    }
    case "calc_convert": {
      try {
        const r = convert(body.args.category, body.args.from, body.args.to, body.args.value);
        return { text: r === null ? "" : format(r, mock.grouping), error: null, history: mock.history };
      } catch (e) {
        return { text: "", error: e instanceof CalcErr ? e.message : SYNTAX, history: mock.history };
      }
    }
    case "notes_list": {
      const notes = [...mock.notes]
        .sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updated - a.updated)
        .map((n) => ({ id: n.id, title: titleOf(n.body), updated: n.updated, pinned: n.pinned }));
      const recovered = mock.recovered;
      mock.recovered = [];
      return { notes, recovered };
    }
    case "notes_get":
      return noteView(noteOf(body.args.id));
    case "notes_new": {
      const n: MockNote = { id: crypto.randomUUID(), body: "", pinned: false, updated: Math.floor(Date.now() / 1000) };
      mock.notes.push(n);
      return noteView(n);
    }
    case "notes_draft":
      noteOf(body.args.id);
      return null;
    case "notes_save": {
      const n = noteOf(body.args.id);
      n.body = body.args.body;
      n.pinned = body.args.pinned;
      n.updated = Math.floor(Date.now() / 1000);
      return noteView(n);
    }
    case "notes_delete": {
      const n = noteOf(body.args.id);
      mock.notes = mock.notes.filter((x) => x !== n);
      mock.bin.push(n);
      return null;
    }
    case "notes_restore": {
      const n = mock.bin.find((x) => x.id === body.args.id);
      if (!n) throw new HostErr("That note isn't there any more.");
      mock.bin = mock.bin.filter((x) => x !== n);
      mock.notes.push(n);
      return null;
    }
    case "notes_toggle_item": {
      const n = noteOf(body.args.id);
      n.body = n.body
        .split("\n")
        .map((l, i) => {
          const m = ITEM.exec(l);
          return i === body.args.line && m ? `${m[1]}- [${m[2] === " " ? "x" : " "}] ${l.slice(m[0].length)}` : l;
        })
        .join("\n");
      return noteView(n);
    }
    case "notes_summarise":
      noteOf(body.args.id);
      return mock.summary ?? { kind: "done", message: "Milk, eggs and bread.", place: "device" };
    case "notes_cloud_choice":
      return null;
    default:
      return null;
  }
}

window.__mockApp = mock;
window.webkit = {
  messageHandlers: {
    pikko: {
      postMessage(message: string): Promise<unknown> {
        const env = JSON.parse(message) as AppEnvelope;
        mock.calls.push(env.body);
        mock.tabs.push(env.tab);
        if (mock.held.includes(env.body.call)) {
          return new Promise((resolve) => {
            const answer = () => {
              try {
                resolve({ id: env.id, ok: answerDoc(env.body), err: null });
              } catch (e) {
                if (!(e instanceof HostErr)) throw e;
                resolve({ id: env.id, ok: null, err: e.message });
              }
            };
            waiting.push({ call: env.body.call, answer });
          });
        }
        const delay = mock.delays[env.body.call] ?? (env.body.call === "sheets_window" ? (mock.book?.windowDelayMs ?? 0) : 0);
        // A held-back answer is held back whether it is an answer or a refusal.
        const reply = (answer: { id: number; ok: unknown; err: string | null }): Promise<unknown> =>
          delay > 0 ? new Promise((resolve) => setTimeout(() => resolve(answer), delay)) : Promise.resolve(answer);
        try {
          const ok = answerDoc(env.body);
          return reply({ id: env.id, ok, err: null });
        } catch (e) {
          if (e instanceof HostErr) return reply({ id: env.id, ok: null, err: e.message });
          throw e;
        }
      },
    },
  },
};
