// Sheets (board: "Sheets: formula bar, AI total column"). The workbook and its
// formula engine live in the host (pikko-office's SheetsModule); the page holds
// only what it draws: the shown values of the cells in view, as text. Typing a
// cell sends what was typed (`input`) up, and the reply lists every cell whose
// shown value changed. Files are host tokens, never paths. Every 5 seconds,
// when something changed, the host keeps the unsaved workbook in this window's
// draft slot. The assistant is asked only when the person presses Ask; its
// suggested edits are checked again by the host before they reach this page,
// are shown as a diff, and Apply is one undo step.
import { useEffect, useRef, useState } from "preact/hooks";
import type { SheetFormat } from "../../gen/apps/SheetFormat";
import type { OfficeTemplate } from "../../gen/apps/OfficeTemplate";
import type { Where } from "../../gen/Where";
import { appCall } from "@plutos/app/appbridge";
import { registerUndoVerb, registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import { type AppApi, startApp } from "@plutos/app";
import { focusWhenHere } from "@plutos/app/frame/keyboard";
import { BarIcon, BarKey, BarLine, BarPick, EditorBar } from "../office/EditorBar";
import { useOnlyOffice } from "../office/OnlyOffice";
import { documentsChanged, done, failed, OPENING, refused, startPap, UndoTokens, useSettle } from "@plutos/app/frame/pap";
import { word } from "../office/words";
import { AskPanel, type AskResult } from "./Ask";
import { ChartLayer, type GoTo } from "./ChartLayer";
import { Charts } from "./Charts";
import { FormulaBar } from "./FormulaBar";
import { Grid, type View } from "./Grid";
import { type CellInput, hasRowRange, insertRowPlan, namesSheet, parseA1, sheetNamesIn, UNREADABLE_NAME } from "./pap";
import "./sheets.css";
import { sameSpot, type Spot, spotOf } from "./spot";
import { type BookInfo, type CellData, cellRef, type ChartData, type Edit, keyOf, MAX_COLS, MAX_ROWS, type SheetInfo, words } from "./types";

export const AUTOSAVE_MS = 5000;
/** Block sizes the page fetches (inside the host's 60 x 30 limit). */
const BLOCK_ROWS = 30;
const BLOCK_COLS = 15;
const MAX_UNDO = 100;
/** The module's window limits and its most edits in one step. */
const WINDOW_ROWS = 60;
const WINDOW_COLS = 30;
const MAX_EDITS = 500;
/** The most windows one verb reads (a sheet of 6,000 rows by 60 columns). */
const MAX_WINDOWS = 200;

type Choice = "save" | "discard" | "cancel";
type Notice = { text: string; bad: boolean } | null;

const FORMATS: { value: SheetFormat; label: string }[] = [
  { value: "general", label: "General" },
  { value: "number2", label: "Number (2 places)" },
  { value: "percent", label: "Percent" },
  { value: "rupee", label: "Rupees" },
  { value: "rupee_lakh", label: "Rupees (lakh grouping)" },
  { value: "date", label: "Date" },
];

/** One cell's edit; with `fmt`, the cell gets that number format too. */
type CellEdit = { row: number; col: number; input: string; fmt?: SheetFormat };

interface CellStep {
  sheet: number;
  /** What the cells held before, with their formats: putting these back undoes the step. */
  back: CellEdit[];
  /** What the step put in them: putting these in again redoes it. */
  again: { row: number; col: number; input: string }[];
  /** A change of one cell's number format (the edits are then empty). */
  format?: { row: number; col: number; back: SheetFormat; again: SheetFormat };
}

/** A chart added, moved, resized or taken off: where it was and where it went,
 * null when it is not on the sheet. */
interface ChartStep {
  sheet: number;
  chart: number;
  back: Spot | null;
  again: Spot | null;
}

type Step = CellStep | ChartStep;

/** A change made for the agent, kept for `sheet.undo`: what it wrote, and
 * what puts it back. It is taken back only while every cell it wrote still
 * holds what it wrote. */
interface AgentChange {
  sheet: number;
  applied: CellInput[];
  back: CellInput[];
}

const BUSY_TYPING = "A cell is being typed in. Try again once it's done.";
const CHANGED_WHILE_READING = "The sheet changed while I was reading it, so I didn't insert the row. Try again.";
const CHANGED_ON_DISK = "The file changed on disk while I was reading it, so I didn't insert the row.";
const TOO_BIG = "This workbook is too big to change that way here.";
const NO_FILE_EXPORT = "I can only export a workbook that was opened from a file, so it can be undone. Export it with the Export PDF button.";
/** The most a cell holds, in characters (the module's limit). */
const MAX_INPUT_CHARS = 32_767;

/** How often a visible window compares its file with the disk. */
export const LOOK_MS = 2000;
/** What a save says (its start) when the file changed from outside and was not answered. */
export const CHANGED_OUTSIDE = "changed_outside";
/** What the host says to edits for a workbook this window no longer holds: none was made. */
const ANOTHER_BOOK = "Another workbook is open in this window now, so I left it as it is.";
const LOST_TO_RELOAD = "Something else changed this file, so its new version is open. What you typed just now wasn't kept.";
/** A verb's answer to a call that went wrong. */
const notDone = (e: unknown): VerbResult => ([ANOTHER_BOOK, OPENING].includes(words(e)) ? refused(words(e)) : failed(words(e)));

/** What an export answers. */
interface Made {
  name: string;
  /** It is a PDF, which has the cells only, and the workbook has charts. */
  charts_left_out?: boolean;
}
const madeWords = (m: Made): string => `Made ${m.name} next to your workbook.${m.charts_left_out ? " The charts are not in it: a PDF has only the cells for now." : ""}`;

const report = (what: string, e: unknown): void => console.log(`sheets: ${what} failed: ${words(e)}`);
const two = (n: number): string => String(n).padStart(2, "0");
const clock = (d: Date): string => `${two(d.getHours())}:${two(d.getMinutes())}`;

/** What is under way; null when nothing is. */
type Underway = { current: Promise<void> | null };
/** Runs `run`, which `underway` then waits for, with all that already was. */
const track = <T,>(underway: Underway, run: () => Promise<T>): Promise<T> => {
  const going = run();
  const all: Promise<void> = Promise.allSettled([underway.current, going]).then(() => {
    if (underway.current === all) underway.current = null;
  });
  underway.current = all;
  return going;
};

function Sheets({ app }: { app: AppApi }) {
  const [info, setInfo] = useState<BookInfo>({});
  const [name, setName] = useState("Untitled");
  const [dirty, setDirty] = useState(false);
  const [hasFile, setHasFile] = useState(false);
  const [sheet, setSheet] = useState(0);
  const [sel, setSel] = useState({ row: 0, col: 0 });
  const [draft, setDraft] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [notice, setNotice] = useState<Notice>(null);
  const [panel, setPanel] = useState<"none" | "ask" | "charts">("none");
  const [ask, setAsk] = useState<AskResult>({ kind: "idle" });
  /** The charts of the sheet shown; null until the host has said. */
  const [charts, setCharts] = useState<ChartData[] | null>(null);
  const [goTo, setGoTo] = useState<GoTo | null>(null);
  const [recover, setRecover] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<((c: Choice) => void) | null>(null);
  const [autosaveOff, setAutosaveOff] = useState<string | null>(null);
  const [draftAt, setDraftAt] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Saving, exporting or a file operation: busy for the agent too.
  useSettle(busy);
  const [started, setStarted] = useState(false);
  /** Another workbook is on its way here: the one still shown can't be changed. */
  const [opening, setOpening] = useState(false);
  /** The file changed from outside while this window holds unsaved edits (`ask`), or is gone. */
  const [outside, setOutside] = useState<"ask" | "gone" | null>(null);

  /** `charts` as it is now, how many changes to them are on their way to the
   * host, and which question about them was the last. */
  const chartsNow = useRef({ list: null as ChartData[] | null, busy: 0, asked: 0 });
  const cells = useRef(new Map<string, CellData>());
  const fetched = useRef(new Set<string>());
  const undo = useRef<Step[]>([]);
  /** The steps taken back, until something else is changed. */
  const redo = useRef<Step[]>([]);
  const barRef = useRef<HTMLInputElement | null>(null);
  const gridRef = useRef<HTMLDivElement | null>(null);
  const view = useRef<View>({ row0: 0, rows: 0, col0: 0, cols: 0 });
  // What handlers must see now, not as of the render that made them.
  // `changes` counts every change to what the page shows (an edit, another
  // workbook or sheet): a verb that read the sheet checks it before writing.
  // `edits` counts the edits alone, and `book` names the workbook shown.
  // `opening` counts the workbooks being opened, and `leaving` is `edits` when
  // the person said "Don't save".
  const cur = useRef({ opening: 0, leaving: null as number | null, sheet: 0, row: 0, col: 0, draft: null as string | null, dirty: false, changed: false, hasFile: false, saving: false, drafting: false, busy: false, goneSaid: false, changes: 0, edits: 0, book: 0 });
  /** The edits sent to the host, until what it answers is dealt with here. */
  const writing: Underway = useRef<Promise<void> | null>(null);
  /** The workbooks on their way here, and a look at the file, which may open its newer version. */
  const loading: Underway = useRef<Promise<void> | null>(null);
  /** Changes made for the agent, kept for `sheet.undo` (one workbook's). */
  const tokens = useRef(new UndoTokens<AgentChange>("sheet")).current;
  /** The token of the workbook shown, when it was opened by one (the agent's
   * snapshot names it); a new or saved-as workbook has none. */
  const fileToken = useRef<string | null>(null);
  cur.current.sheet = sheet;
  cur.current.row = sel.row;
  cur.current.col = sel.col;
  cur.current.draft = draft;

  const bump = () => setVersion((v) => v + 1);
  const markChanged = () => {
    cur.current.changes++;
    cur.current.edits++;
    cur.current.dirty = true;
    cur.current.changed = true;
    setDirty(true);
    setDraftAt(null);
  };

  /** Keeps a step for Undo. */
  const record = (step: Step) => {
    undo.current.push(step);
    if (undo.current.length > MAX_UNDO) undo.current.shift();
    redo.current = [];
  };
  const forgetSteps = () => {
    undo.current = [];
    redo.current = [];
  };

  const sheetInfo = info.sheets?.[sheet];
  // A chart may be past the last cell in use.
  const spots = (charts ?? []).map(spotOf);
  const totalRows = Math.min(MAX_ROWS, Math.max(sheetInfo?.rows ?? 0, 100, ...spots.map((s) => s.row + s.rows)) + 100);
  const totalCols = Math.min(MAX_COLS, Math.max(sheetInfo?.cols ?? 0, 26, ...spots.map((s) => s.col + s.cols)) + 10);
  const here = cells.current.get(keyOf(sel.row, sel.col));
  const inputHere = here?.input ?? "";

  // ---- cells in view -------------------------------------------------------------

  const put = (list: CellData[]) => {
    for (const c of list) if (c.sheet === cur.current.sheet) cells.current.set(keyOf(c.row, c.col), c);
    bump();
  };

  const fetchBlocks = async (v: View) => {
    if (v.rows <= 0 || v.cols <= 0) return;
    const sh = cur.current.sheet;
    const wanted: [number, number][] = [];
    for (let br = Math.floor(v.row0 / BLOCK_ROWS); br <= Math.floor((v.row0 + v.rows - 1) / BLOCK_ROWS); br++) {
      for (let bc = Math.floor(v.col0 / BLOCK_COLS); bc <= Math.floor((v.col0 + v.cols - 1) / BLOCK_COLS); bc++) {
        if (!fetched.current.has(`${sh}:${br},${bc}`)) wanted.push([br, bc]);
      }
    }
    for (const [br, bc] of wanted) {
      const id = `${sh}:${br},${bc}`;
      fetched.current.add(id);
      try {
        const r = (await appCall({
          call: "sheets_window",
          args: { sheet: sh, row0: br * BLOCK_ROWS, rows: BLOCK_ROWS, col0: bc * BLOCK_COLS, cols: BLOCK_COLS },
        })) as { cells?: CellData[] };
        if (sh !== cur.current.sheet) return;
        // A cell typed while this was on its way is newer: keep it.
        const fresh = (r.cells ?? []).filter((c) => !cells.current.has(keyOf(c.row, c.col)));
        put(fresh);
      } catch (e) {
        fetched.current.delete(id);
        report("sheets_window", e);
      }
    }
  };

  const onView = (v: View) => {
    view.current = v;
    void fetchBlocks(v);
  };

  const refreshInfo = async () => {
    try {
      const r = (await appCall({ call: "sheets_current" })) as BookInfo;
      if (r.open) setInfo(r);
    } catch (e) {
      report("sheets_current", e);
    }
  };

  const showCharts = (list: ChartData[] | null) => {
    chartsNow.current.list = list;
    setCharts(list);
  };

  /** Asks for the charts of the sheet shown. */
  const refreshCharts = async () => {
    const now = chartsNow.current;
    // The last change on its way asks again when it is done.
    if (now.busy > 0) return;
    const mine = ++now.asked;
    const { sheet: sh, book } = cur.current;
    try {
      const r = (await appCall({ call: "sheets_charts", args: { sheet: sh } })) as { charts?: ChartData[] } | null;
      // An older answer, or one about a sheet that isn't shown any more, is dropped.
      if (mine === now.asked && sh === cur.current.sheet && book === cur.current.book) showCharts(r?.charts ?? []);
    } catch (e) {
      report("sheets_charts", e);
    }
  };

  /** The cells changed: so may the numbers the charts are drawn from. */
  const cellsChanged = () => {
    if (chartsNow.current.list?.length !== 0) void refreshCharts();
  };

  /** Runs `open` with the workbook shown locked: it goes once another is open,
   * so what was typed meanwhile would be lost. It can be changed again if it stays. */
  const locked = <T,>(open: () => Promise<T>): Promise<T> =>
    track(loading, async () => {
      setOpening(++cur.current.opening > 0);
      try {
        return await open();
      } finally {
        setOpening(--cur.current.opening > 0);
        cur.current.leaving = null;
      }
    });

  /** Asks the host for another workbook with `body` and shows it (see `show`). */
  const load = (body: Parameters<typeof appCall>[0]): Promise<boolean> => locked(async () => show((await appCall(body)) as BookInfo));

  /** Shows a workbook the host opened or made; false for a hand-off. */
  const show = (r: BookInfo): boolean => {
    if (r.handoff) {
      setNotice({ text: r.message ?? "Sheets can't open that kind of file.", bad: false });
      return false;
    }
    cells.current = new Map();
    fetched.current = new Set();
    forgetSteps();
    // Another workbook: the agent's changes to the last one can't be taken back here.
    tokens.clear();
    cur.current.changes++;
    cur.current.book = r.book ?? 0;
    cur.current.sheet = 0;
    cur.current.dirty = r.dirty === true;
    cur.current.changed = r.dirty === true;
    cur.current.hasFile = r.saved === true;
    setInfo(r);
    setSheet(0);
    setSel({ row: 0, col: 0 });
    setDraft(null);
    setMessage(null);
    setName(r.name ?? "Untitled");
    setDirty(r.dirty === true);
    setHasFile(r.saved === true);
    setAsk({ kind: "idle" });
    showCharts(null);
    setGoTo(null);
    setAutosaveOff(null);
    setDraftAt(null);
    setNotice(r.notice ? { text: r.notice, bad: false } : null);
    setOutside(null);
    bump();
    // Fetch what is in view in the new workbook.
    view.current = { ...view.current };
    void fetchBlocks(view.current);
    void refreshCharts();
    focusWhenHere(gridRef.current);
    return true;
  };

  /** Shows the file's newer version, which a look at it has opened. */
  const reload = (r: BookInfo) => {
    // Typed or changed in the moment the look took: the version it was in is gone.
    const late = cur.current.draft !== null || cur.current.dirty || writing.current !== null;
    show(r);
    if (late) setNotice({ text: LOST_TO_RELOAD, bad: true });
  };

  // ---- editing ----------------------------------------------------------------------

  /** Keeps the typed text in the cell. True when it is in (or there was nothing to do). */
  const commit = async (): Promise<boolean> => {
    const c = cur.current;
    const text = c.draft;
    if (text === null) return true;
    // The text stays in the bar until the other workbook is open, or isn't.
    if (c.opening > 0) return false;
    const { sheet: sh, row, col, book } = c;
    const before = cells.current.get(keyOf(row, col))?.input ?? "";
    if (text === before) {
      setDraft(null);
      setMessage(null);
      return true;
    }
    try {
      const r = (await appCall({ call: "sheets_set_cell", args: { book, sheet: sh, row, col, input: text } })) as {
        cells?: CellData[];
        /** The cell as it was, its format too: typing a date may have given it the Date format. */
        was?: CellEdit[];
        unsupported?: string;
        message?: string;
      };
      // Another workbook is shown by now: these cells aren't its.
      if (cur.current.book !== book) return true;
      if (r.unsupported) {
        // The text stays in the bar: nothing is lost.
        setMessage(r.message ?? `Plutos Sheets doesn't know ${r.unsupported} yet`);
        return false;
      }
      put(r.cells ?? []);
      record({ sheet: sh, back: r.was ?? [{ row, col, input: before }], again: [{ row, col, input: text }] });
      setDraft(null);
      setMessage(null);
      markChanged();
      void refreshInfo();
      cellsChanged();
      return true;
    } catch (e) {
      report("sheets_set_cell", e);
      setMessage(words(e));
      return false;
    }
  };

  const select = async (row: number, col: number) => {
    if (!(await commit())) return;
    setSel({ row, col });
  };

  const clearCell = async () => {
    const c = cur.current;
    const before = cells.current.get(keyOf(c.row, c.col))?.input ?? "";
    if (before === "") return;
    setDraft("");
    cur.current.draft = "";
    await commit();
  };

  const startTyping = (first: string) => {
    if (cur.current.opening > 0) return;
    if (first === "") {
      void clearCell();
      return;
    }
    setDraft(first);
    cur.current.draft = first;
    setMessage(null);
    barRef.current?.focus();
  };

  const startEdit = () => {
    if (cur.current.opening > 0) return;
    setDraft(inputHere);
    cur.current.draft = inputHere;
    setMessage(null);
    barRef.current?.focus();
  };

  const cancelEdit = () => {
    setDraft(null);
    setMessage(null);
    gridRef.current?.focus();
  };

  const commitAndMove = async (dRow: number, dCol: number) => {
    if (!(await commit())) return;
    setSel((s) => ({
      row: Math.max(0, Math.min(totalRows - 1, s.row + dRow)),
      col: Math.max(0, Math.min(totalCols - 1, s.col + dCol)),
    }));
    gridRef.current?.focus();
  };

  /** Takes the last step of `from` back, or puts it in again, and keeps it in `to` for the way back. */
  const step = async (from: { current: Step[] }, to: { current: Step[] }, what: "back" | "again") => {
    if (cur.current.draft !== null || cur.current.opening > 0) return;
    const one = from.current.pop();
    if (!one) return;
    if ("chart" in one) {
      to.current.push(one);
      await sendChart(one, what);
      return;
    }
    const { book } = cur.current;
    try {
      await track(writing, async () => {
        const f = one.format;
        const r = (await appCall(
          f
            ? { call: "sheets_set_format", args: { book, sheet: one.sheet, row: f.row, col: f.col, fmt: f[what] } }
            : { call: "sheets_apply", args: { book, sheet: one.sheet, edits: one[what] } },
        )) as { cells?: CellData[] };
        // Another workbook is shown by now: these cells aren't its.
        if (cur.current.book !== book) return;
        to.current.push(one);
        put(r.cells ?? []);
        markChanged();
        void refreshInfo();
        cellsChanged();
      });
    } catch (e) {
      report("sheets_apply", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  // ---- charts on the grid --------------------------------------------------------------

  /** Puts a chart where `one` says it was (`back`) or went (`again`). The page
   * shows it at once; if the host can't, the step is forgotten and the charts
   * are shown as the host has them. */
  const sendChart = async (one: ChartStep, what: "back" | "again") => {
    const { sheet: sh, chart } = one;
    const { book } = cur.current;
    const now = chartsNow.current;
    const spot = one[what];
    const here = one[what === "back" ? "again" : "back"] !== null;
    // Its card goes: the keyboard goes back to the cells.
    if (spot === null && document.activeElement?.closest(`[data-chart="${chart}"]`)) gridRef.current?.focus();
    if (now.list && spot === null) showCharts(now.list.filter((c) => c.id !== chart));
    else if (now.list && spot) {
      showCharts(now.list.map((c): ChartData => (c.id === chart ? { ...c, anchor: [spot.row, spot.col], size: [spot.rows, spot.cols] } : c)));
    }
    now.busy++;
    // An answer on its way was given before this change.
    now.asked++;
    try {
      await track(writing, async () => {
        const args = { book, sheet: sh, chart };
        if (spot === null) await appCall({ call: "sheets_chart_remove", args });
        else if (here) await appCall({ call: "sheets_chart_place", args: { ...args, ...spot } });
        else await appCall({ call: "sheets_chart_restore", args });
        if (cur.current.book === book) markChanged();
      });
    } catch (e) {
      report("a chart", e);
      if (cur.current.book === book) {
        undo.current = undo.current.filter((s) => s !== one);
        redo.current = redo.current.filter((s) => s !== one);
        setNotice({ text: words(e), bad: true });
      }
    } finally {
      now.busy--;
      void refreshCharts();
    }
  };

  const chartNow = (id: number) => chartsNow.current.list?.find((c) => c.id === id);

  const placeChart = (id: number, spot: Spot) => {
    const c = chartNow(id);
    if (!c || cur.current.opening > 0 || sameSpot(spotOf(c), spot)) return;
    const one: ChartStep = { sheet: cur.current.sheet, chart: id, back: spotOf(c), again: spot };
    record(one);
    void sendChart(one, "again");
  };

  const removeChart = (id: number) => {
    const c = chartNow(id);
    if (!c || cur.current.opening > 0) return;
    const one: ChartStep = { sheet: cur.current.sheet, chart: id, back: spotOf(c), again: null };
    record(one);
    void sendChart(one, "again");
    setNotice({ text: "Chart deleted. Press Ctrl+Z to bring it back.", bad: false });
  };

  const undoStep = () => step(undo, redo, "back");
  const redoStep = () => step(redo, undo, "again");

  /** Starts a sum of the numbers above the cell, else of those before it; Enter keeps it. */
  const sumHere = () => {
    const { row, col } = cur.current;
    if (cur.current.draft !== null || cur.current.opening > 0) return;
    const number = (r: number, c: number) => cells.current.get(keyOf(r, c))?.kind === "num";
    let top = row;
    while (top > 0 && number(top - 1, col)) top--;
    let left = col;
    while (left > 0 && number(row, left - 1)) left--;
    const from = top < row ? cellRef(top, col) : cellRef(row, left);
    const to = top < row ? cellRef(row - 1, col) : cellRef(row, col - 1);
    // Nothing to add up beside it: the person names the cells.
    startTyping(top < row || left < col ? `=SUM(${from === to ? from : `${from}:${to}`})` : "=SUM(");
  };

  const setFormat = async (fmt: SheetFormat) => {
    if (!(await commit()) || cur.current.opening > 0) return;
    const { sheet: sh, row, col, book } = cur.current;
    const before = cells.current.get(keyOf(row, col))?.fmt ?? "general";
    try {
      await track(writing, async () => {
        const r = (await appCall({ call: "sheets_set_format", args: { book, sheet: sh, row, col, fmt } })) as { cells?: CellData[] };
        if (cur.current.book !== book) return;
        put(r.cells ?? []);
        if (before !== fmt) record({ sheet: sh, back: [], again: [], format: { row, col, back: before, again: fmt } });
        markChanged();
      });
    } catch (e) {
      report("sheets_set_format", e);
      setNotice({ text: words(e), bad: true });
    }
    gridRef.current?.focus();
  };

  const switchSheet = async (i: number) => {
    if (i === cur.current.sheet || !(await commit()) || cur.current.opening > 0) return;
    cells.current = new Map();
    fetched.current = new Set();
    forgetSteps();
    cur.current.changes++;
    cur.current.sheet = i;
    setSheet(i);
    setSel({ row: 0, col: 0 });
    bump();
    void fetchBlocks(view.current);
    showCharts(null);
    setGoTo(null);
    void refreshCharts();
  };

  // ---- unsaved changes, save, open, new --------------------------------------------

  const askUnsaved = () => new Promise<Choice>((resolve) => setConfirm(() => resolve));

  /** True when it is fine to leave this workbook: nothing unsaved, or saved, or
   * discarded on purpose (and not changed since). */
  const guard = async (): Promise<boolean> => {
    // An edit the host is still making is a change too.
    for (;;) {
      if (!(await commit())) return false;
      if (writing.current === null) break;
      await writing.current;
    }
    if (!cur.current.dirty || cur.current.leaving === cur.current.edits) return true;
    const choice = await askUnsaved();
    setConfirm(null);
    if (choice === "cancel") return false;
    // Changed again while it was saved: asked again.
    if (choice === "save") return (await save(false)) && guard();
    cur.current.leaving = cur.current.edits;
    return guard();
  };

  const save = async (asNew: boolean): Promise<boolean> => {
    if (cur.current.saving) return false;
    if (!(await commit())) return false;
    const { book } = cur.current;
    cur.current.saving = true;
    setBusy(true);
    try {
      if (asNew || !cur.current.hasFile) {
        const r = (await appCall({ call: "sheets_save_as", args: { book } })) as { cancelled?: boolean };
        if (r.cancelled) return false;
        // Another file now, whose token this page was never given.
        setFileToken(null);
      }
      const { edits } = cur.current;
      const r = (await appCall({ call: "sheets_save", args: { book } })) as { name: string; dirty?: boolean };
      // Another workbook is shown by now: the name and file are the last one's.
      if (cur.current.book !== book) return true;
      cur.current.hasFile = true;
      setHasFile(true);
      setName(r.name.replace(/\.pikkosheet$/i, ""));
      // Changed while the save ran: still unsaved.
      const late = r.dirty === true || cur.current.edits !== edits;
      cur.current.dirty = late;
      cur.current.changed = late;
      setDirty(late);
      setNotice({ text: "Saved.", bad: false });
      return true;
    } catch (e) {
      report("save", e);
      if (words(e).startsWith(CHANGED_OUTSIDE)) setOutside("ask");
      else setNotice({ text: words(e), bad: true });
      return false;
    } finally {
      cur.current.saving = false;
      setBusy(false);
    }
  };

  const openToken = async (token: string) => {
    try {
      if (await load({ call: "sheets_open", args: { token } })) setFileToken(token);
    } catch (e) {
      report("sheets_open", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const openDialog = async () => {
    if (!(await guard())) return;
    try {
      const r = (await appCall({ call: "sheets_pick_open" })) as { token?: string };
      // Changed while the dialog was open: asked about too.
      if (r.token && (await guard())) await openToken(r.token);
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    } finally {
      cur.current.leaving = null;
    }
  };

  const newBook = async () => {
    if (!(await guard())) return;
    try {
      if (await load({ call: "sheets_new" })) setFileToken(null);
    } catch (e) {
      report("sheets_new", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const closeWindow = async () => {
    if (await guard()) app.close();
  };

  const exportAs = async (format: "xlsx" | "pdf") => {
    const { book } = cur.current;
    // The copy is made from the saved file, so save first.
    if (cur.current.dirty || !cur.current.hasFile) {
      if (!(await save(false))) return;
    }
    setBusy(true);
    try {
      const r = (await appCall({ call: "sheets_export", args: { book, format } })) as Made;
      setNotice({ text: madeWords(r), bad: false });
    } catch (e) {
      report("sheets_export", e);
      setNotice({ text: words(e), bad: true });
    } finally {
      setBusy(false);
    }
  };

  // ---- the agent's verbs (PAP) ----------------------------------------------------------

  function setFileToken(t: string | null) {
    if (fileToken.current === t) return;
    fileToken.current = t;
    documentsChanged();
  }

  const readWindow = async (sh: number, row0: number, col0: number): Promise<CellInput[]> => {
    const r = (await appCall({ call: "sheets_window", args: { sheet: sh, row0, rows: WINDOW_ROWS, col0, cols: WINDOW_COLS } })) as {
      cells?: CellData[];
    };
    return (r.cells ?? [])
      .filter((c) => c.sheet === sh)
      .map((c) => ({ row: c.row, col: c.col, input: c.input, style: c.bold ? `${c.fmt}+bold` : c.fmt }));
  };

  /** Every cell the module sends of sheet `sh` (its used rows and columns),
   * reading at most `budget.windows` more windows; null past that. */
  const readSheet = async (sh: number, s: SheetInfo, budget: { windows: number }): Promise<CellInput[] | null> => {
    const down = Math.ceil(s.rows / WINDOW_ROWS);
    const across = Math.ceil(s.cols / WINDOW_COLS);
    budget.windows -= down * across;
    if (budget.windows < 0) return null;
    const cells: CellInput[] = [];
    for (let i = 0; i < down; i++) for (let j = 0; j < across; j++) cells.push(...(await readWindow(sh, i * WINDOW_ROWS, j * WINDOW_COLS)));
    return cells;
  };

  /** What the cells at `at` hold now, by keyOf (an empty cell is absent). */
  const readAt = async (sh: number, at: readonly { row: number; col: number }[]): Promise<Map<string, string>> => {
    const blocks = new Map<string, [number, number]>();
    for (const c of at) {
      const b: [number, number] = [Math.floor(c.row / WINDOW_ROWS) * WINDOW_ROWS, Math.floor(c.col / WINDOW_COLS) * WINDOW_COLS];
      blocks.set(String(b), b);
    }
    if (blocks.size > MAX_WINDOWS) throw new Error("That is too many cells to read at once.");
    const out = new Map<string, string>();
    for (const [row0, col0] of blocks.values()) for (const c of await readWindow(sh, row0, col0)) out.set(keyOf(c.row, c.col), c.input);
    return out;
  };

  /** `readAt`, again while anything the page shows moves meanwhile; null when
   * another workbook is shown by then. */
  const readStill = async (sh: number, at: readonly { row: number; col: number }[]): Promise<Map<string, string> | null> => {
    const { book } = cur.current;
    for (;;) {
      const { changes } = cur.current;
      const now = await readAt(sh, at);
      if (cur.current.book !== book) return null;
      if (cur.current.changes === changes) return now;
    }
  };

  /** Throws unless `book` is the workbook shown, with no other on its way:
   * what is done to one that goes is in no file, so a verb must not call it done. */
  const stays = (book: number) => {
    if (cur.current.book !== book) throw new Error(ANOTHER_BOOK);
    if (cur.current.opening > 0) throw new Error(OPENING);
  };

  /** Writes `edits` to sheet `sh` of workbook `book` as one step, refused when
   * the window holds another by then, or is about to; `back` takes it back,
   * and is the student's Ctrl+Z step too when `history`. Returns the edits as
   * the module kept them. */
  const writeStep = async (book: number, sh: number, edits: CellInput[], back: CellInput[], history: boolean): Promise<CellInput[]> => {
    stays(book);
    const got = await track(writing, async () => {
      const r = (await appCall({ call: "sheets_apply", args: { book, sheet: sh, edits } })) as { cells?: CellData[]; was?: CellEdit[] };
      const cells = r.cells ?? [];
      // Another workbook is shown by now: these cells aren't its.
      if (cur.current.book !== book) return cells;
      // Taking it back puts each cell's format back too (a date may have given it the Date format).
      for (const b of back) {
        const fmt = r.was?.find((w) => w.row === b.row && w.col === b.col)?.fmt;
        if (fmt) b.fmt = fmt;
      }
      put(cells);
      if (history) record({ sheet: sh, back, again: edits.map(({ row, col, input }) => ({ row, col, input })) });
      // Taken back for the agent: what was undone before it may not fit any more.
      else redo.current = [];
      markChanged();
      void refreshInfo();
      cellsChanged();
      return cells;
    });
    // One that opens over it meanwhile (a reload, "Use the other version") decides whether it is done.
    while (loading.current !== null) await loading.current;
    stays(book);
    const kept = new Map(got.filter((c) => c.sheet === sh).map((c) => [keyOf(c.row, c.col), c.input]));
    return edits.map((e) => ({ ...e, input: kept.get(keyOf(e.row, e.col)) ?? e.input }));
  };

  /** `sheet.insert_row`: an empty row above row `above` (1-based) of the sheet shown. */
  const insertRow = async (above: number): Promise<VerbResult> => {
    if (!Number.isInteger(above) || above < 1 || above > MAX_ROWS) return refused(`Give a row number from 1 to ${MAX_ROWS}.`);
    if (cur.current.draft !== null) return refused(BUSY_TYPING);
    const sh = cur.current.sheet;
    const { changes: stamp, book: shown } = cur.current;
    const mark = tokens.mark();
    try {
      const book = (await appCall({ call: "sheets_current" })) as BookInfo;
      const sheets = book.sheets ?? [];
      const s = sheets[sh];
      if (!book.open || !s) return refused("The workbook isn't open.");
      const budget = { windows: MAX_WINDOWS };
      const cells = await readSheet(sh, s, budget);
      if (!cells) return refused(TOO_BIG);
      // What a row insert made of cell edits can't move: refused, never half done.
      if (cells.some((c) => hasRowRange(c.input))) return refused("A formula in this sheet uses whole rows (like 5:7), so I can't insert rows safely yet.");
      if (cells.some((c) => sheetNamesIn(c.input) === null)) return refused(UNREADABLE_NAME);
      // A chart's ranges stay where they are, so a chart on any sheet (which
      // may plot this one) is refused.
      for (let i = 0; i < sheets.length; i++) {
        const charts = ((await appCall({ call: "sheets_charts", args: { sheet: i } })) as { charts?: unknown[] }).charts ?? [];
        if (charts.length === 0) continue;
        return refused(
          i === sh
            ? "This sheet has a chart, so I can't insert rows safely yet."
            : "Another sheet has a chart, which may use this sheet, so I can't insert rows safely yet.",
        );
      }
      for (let i = 0; i < sheets.length; i++) {
        if (i === sh) continue;
        const other = await readSheet(i, sheets[i]!, budget);
        if (!other) return refused(TOO_BIG);
        if (other.some((c) => sheetNamesIn(c.input) === null)) return refused(UNREADABLE_NAME);
        if (other.some((c) => namesSheet(c.input, s.name))) return refused("Another sheet's formulas use this sheet, so I can't insert rows safely yet.");
      }
      const plan = insertRowPlan(cells, above - 1, s.name);
      if ("error" in plan) return refused(plan.error);
      // Below the last row in use with nothing pointing there: nothing moves.
      if (plan.edits.length === 0) {
        stays(shown);
        return done();
      }
      if (plan.edits.length > MAX_EDITS) return refused(`That would change more than ${MAX_EDITS} cells at once, so insert this row by hand.`);
      // The plan is of the sheet as it was read: not if it changed since,
      // here, in the file on disk (another window), or in the module.
      stays(shown);
      const look = (await appCall({ call: "sheets_look" })) as BookInfo;
      if (look.state === "reloaded") reload(look);
      if (look.state === "ask") setOutside("ask");
      if (look.state === "reloaded" || look.state === "ask") return refused(CHANGED_ON_DISK);
      const now = await readAt(sh, plan.back);
      if (plan.back.some((b) => (now.get(keyOf(b.row, b.col)) ?? "") !== b.input)) return refused(CHANGED_WHILE_READING);
      if (cur.current.draft !== null || cur.current.changes !== stamp || cur.current.sheet !== sh) return refused(CHANGED_WHILE_READING);
      const applied = await writeStep(shown, sh, plan.edits, plan.back, true);
      return done(tokens.issue({ sheet: sh, applied, back: plan.back }, mark));
    } catch (e) {
      report("sheet.insert_row", e);
      return notDone(e);
    }
  };

  /** `sheet.set_cell`: types `value` into the cell named `cell` (A1) of the sheet shown. */
  const setCellVerb = async (cell: string, value: string): Promise<VerbResult> => {
    const at = parseA1(cell);
    if (!at) return refused("Name a cell the way the sheet does, such as B7.");
    if ([...value].length > MAX_INPUT_CHARS) return refused(`That is longer than a cell can hold (${MAX_INPUT_CHARS.toLocaleString("en")} characters).`);
    if (cur.current.draft !== null) return refused(BUSY_TYPING);
    const { sheet: sh, book } = cur.current;
    const mark = tokens.mark();
    try {
      const now = await readStill(sh, [at]);
      if (!now) return refused(ANOTHER_BOOK);
      if (cur.current.draft !== null) return refused(BUSY_TYPING);
      const was = now.get(keyOf(at.row, at.col)) ?? "";
      stays(book);
      if (was === value) return done();
      const back = [{ ...at, input: was }];
      const applied = await writeStep(book, sh, [{ ...at, input: value }], back, true);
      return done(tokens.issue({ sheet: sh, applied, back }, mark));
    } catch (e) {
      report("sheet.set_cell", e);
      return notDone(e);
    }
  };

  /** `sheet.export_pdf`: as Export PDF, but never asks where to save (an
   * unsaved new workbook is refused) and says how it went. */
  const exportPdf = async (): Promise<VerbResult> => {
    if (cur.current.draft !== null) return refused(BUSY_TYPING);
    // Without its token Plutos can't keep a copy of the file to undo with.
    if (!cur.current.hasFile || fileToken.current === null) return refused(NO_FILE_EXPORT);
    const { book } = cur.current;
    if (cur.current.dirty && !(await save(false))) return failed("The workbook couldn't be saved, so it wasn't exported.");
    setBusy(true);
    try {
      const r = (await appCall({ call: "sheets_export", args: { book, format: "pdf" } })) as Made;
      setNotice({ text: madeWords(r), bad: false });
      return done();
    } catch (e) {
      report("sheets_export", e);
      setNotice({ text: words(e), bad: true });
      return failed(words(e));
    } finally {
      setBusy(false);
    }
  };

  /** `sheet.undo`: takes back the change `token` names, if every cell it
   * wrote still holds what it wrote. It writes only into the workbook it read:
   * not into one opened meanwhile, which may hold the same cells. */
  const undoChange = async (token: string): Promise<VerbResult> => {
    const c = tokens.take(token);
    if (!c) return refused("That change can't be undone here any more.");
    if (cur.current.draft !== null) {
      tokens.keep(token, c);
      return refused(BUSY_TYPING);
    }
    const { book } = cur.current;
    try {
      const now = await readStill(c.sheet, c.applied);
      if (!now) return refused(ANOTHER_BOOK);
      if (c.applied.some((e) => (now.get(keyOf(e.row, e.col)) ?? "") !== e.input)) {
        return refused("Those cells changed since, so I left them as they are.");
      }
      if (cur.current.draft !== null) {
        tokens.keep(token, c);
        return refused(BUSY_TYPING);
      }
      await writeStep(book, c.sheet, c.back, c.applied, false);
      return done();
    } catch (e) {
      tokens.keep(token, c);
      report("sheet.undo", e);
      return notDone(e);
    }
  };

  const latest = useRef({ insertRow, setCellVerb, exportPdf, undoChange });
  latest.current = { insertRow, setCellVerb, exportPdf, undoChange };

  useEffect(() => {
    startPap(() => (fileToken.current ? [fileToken.current] : []));
    const off = [
      registerVerb(
        { id: "sheet.insert_row", label: word("verbSheetInsertRow"), params: [{ name: "above", kind: "number" }], risk: "change", undo: "app" },
        (p) => latest.current.insertRow(p.above as number),
      ),
      registerVerb(
        {
          id: "sheet.set_cell",
          label: word("verbSheetSetCell"),
          params: [
            { name: "cell", kind: "string" },
            { name: "value", kind: "string" },
          ],
          risk: "change",
          undo: "app",
        },
        (p) => latest.current.setCellVerb(p.cell as string, p.value as string),
      ),
      registerVerb(
        { id: "sheet.export_pdf", label: word("verbSheetExportPdf"), params: [], risk: "change", undo: "files" },
        () => latest.current.exportPdf(),
      ),
      registerUndoVerb("sheet", word("verbUndo"), (token) => latest.current.undoChange(token)),
    ];
    return () => off.forEach((f) => f());
    // Once: the verbs read the latest state through refs.
  }, []);

  // ---- autosave ----------------------------------------------------------------------

  useEffect(() => {
    const timer = window.setInterval(() => {
      const c = cur.current;
      if (!c.changed || c.drafting || c.saving) return;
      c.changed = false;
      c.drafting = true;
      const { book } = c;
      appCall({ call: "sheets_autosave", args: { book } })
        .then(() => {
          if (c.book !== book) return;
          setAutosaveOff(null);
          setDraftAt(clock(new Date()));
        })
        .catch((e: unknown) => {
          report("sheets_autosave", e);
          // Another workbook is shown by now: nothing in it was changed.
          if (c.book !== book) return;
          c.changed = true;
          setAutosaveOff(words(e));
        })
        .finally(() => {
          c.drafting = false;
        });
    }, AUTOSAVE_MS);
    return () => window.clearInterval(timer);
  }, []);

  // ---- the file changing underneath this window --------------------------------------
  // On every focus and every 2 seconds while visible the host compares the file with what this
  // window last read or saved. Nothing unsaved: it reloads, with a quiet note. Unsaved edits:
  // the person chooses. With agent mode off the host says `off` and this stops asking.

  useEffect(() => {
    let off = false;
    let looking = false;
    const look = async () => {
      // Not while a cell is being typed in or a save runs: a reload would take the text away.
      if (off || looking || document.hidden || cur.current.saving || cur.current.draft !== null || cur.current.opening > 0) return;
      looking = true;
      try {
        const r = await track(loading, async () => {
          const said = (await appCall({ call: "sheets_look" })) as BookInfo;
          if (said.state === "reloaded") reload(said);
          return said;
        });
        if (r.state === "off") off = true;
        else if (r.state === "ask") setOutside("ask");
        else if (r.state === "gone") {
          if (!cur.current.goneSaid) setOutside("gone");
        } else if (r.state === "same") {
          cur.current.goneSaid = false;
          setOutside((o) => (o === "gone" ? null : o));
        }
      } catch (e) {
        report("sheets_look", e);
      } finally {
        looking = false;
      }
    };
    const timer = window.setInterval(() => void look(), LOOK_MS);
    const onShow = () => void look();
    window.addEventListener("focus", onShow);
    document.addEventListener("visibilitychange", onShow);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onShow);
      document.removeEventListener("visibilitychange", onShow);
    };
    // Made once; `reload` and `cur` are read when they run.
  }, []);

  const keepMine = async () => {
    try {
      await appCall({ call: "sheets_keep_mine", args: { book: cur.current.book } });
      setOutside(null);
      setNotice({ text: "Kept your version. Saving will replace the other one.", bad: false });
    } catch (e) {
      report("sheets_keep_mine", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const takeTheirs = async () => {
    try {
      if (await load({ call: "sheets_take_theirs" })) {
        setNotice({ text: "Opened the other version. Your unsaved changes were not kept.", bad: false });
      }
    } catch (e) {
      report("sheets_take_theirs", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  // ---- the assistant -----------------------------------------------------------------

  const askAssistant = async (instruction: string) => {
    if (!(await commit())) return;
    const used = info.sheets?.[cur.current.sheet];
    const rows = Math.max(1, used?.rows ?? 1);
    const cols = Math.max(1, used?.cols ?? 1);
    setAsk({ kind: "working" });
    try {
      const r = (await appCall({
        call: "sheets_ask",
        args: { instruction, sheet: cur.current.sheet, row0: 0, rows, col0: 0, cols },
      })) as { edits?: Edit[]; refused?: string; where?: Where | null; dropped?: number; truncated?: boolean };
      if (r.refused) setAsk({ kind: "refused", message: r.refused });
      else if (Array.isArray(r.edits)) {
        setAsk({ kind: "suggestion", edits: r.edits, where: r.where ?? null, dropped: r.dropped ?? 0, truncated: r.truncated === true });
      } else setAsk({ kind: "error", message: "The assistant didn't give any changes back." });
    } catch (e) {
      report("sheets_ask", e);
      setAsk({ kind: "error", message: words(e) });
    }
  };

  /** Puts the suggested edits in as one step: all of them or none. */
  const applySuggestion = async () => {
    if (ask.kind !== "suggestion" || cur.current.opening > 0) return;
    const { sheet: sh, book } = cur.current;
    const { edits } = ask;
    try {
      await track(writing, async () => {
        const r = (await appCall({
          call: "sheets_apply",
          args: { book, sheet: sh, edits: edits.map((e) => ({ row: e.row, col: e.col, input: e.input })) },
        })) as { cells?: CellData[]; was?: CellEdit[] };
        // Another workbook is shown by now: neither these cells nor the step back are its.
        if (cur.current.book !== book) return;
        put(r.cells ?? []);
        record({
          sheet: sh,
          back: r.was ?? edits.map((e) => ({ row: e.row, col: e.col, input: e.before })),
          again: edits.map((e) => ({ row: e.row, col: e.col, input: e.input })),
        });
        markChanged();
        void refreshInfo();
        cellsChanged();
        setAsk({ kind: "idle" });
        setNotice({ text: "Applied. Press Ctrl+Z to undo it in one step.", bad: false });
      });
    } catch (e) {
      report("sheets_apply", e);
      setAsk({ kind: "error", message: words(e) });
    }
  };

  const addChart = async (kind: "bar" | "line" | "pie", title: string, values: string, labels: string): Promise<string | null> => {
    if (cur.current.opening > 0) return OPENING;
    const { sheet: sh, book } = cur.current;
    try {
      await track(writing, async () => {
        const r = (await appCall({
          call: "sheets_chart_add",
          args: { book, sheet: sh, kind, title, values, labels: labels === "" ? null : labels },
        })) as { charts?: ChartData[]; added?: number };
        // Another workbook is shown by now: the chart isn't its.
        if (cur.current.book !== book) return;
        markChanged();
        if (cur.current.sheet !== sh) return;
        chartsNow.current.asked++;
        showCharts(r.charts ?? []);
        const made = r.charts?.find((c) => c.id === r.added);
        if (!made) return;
        record({ sheet: sh, chart: made.id, back: null, again: spotOf(made) });
        // It may be out of sight, under the cells.
        setGoTo({ id: made.id, choose: false });
      });
      return null;
    } catch (e) {
      return words(e);
    }
  };

  // ---- start -------------------------------------------------------------------------

  useEffect(() => {
    void (async () => {
      try {
        // A page that started again after being hidden: the host still holds this window's workbook.
        // Nothing typed before the first workbook shows would be in it.
        const now = (await locked(() => appCall({ call: "sheets_current" }))) as BookInfo;
        const launch = app.launch as { open?: string[]; template?: OfficeTemplate | null } | null;
        if (now.open) {
          show(now);
          cur.current.dirty = now.dirty === true;
          // Not always the file the window was started for.
          setFileToken(now.token ?? null);
        } else {
          const token = launch?.open?.[0];
          if (token) await openToken(token);
          else if (launch?.template) await load({ call: "sheets_new_from_template", args: { template: launch.template } });
          else await load({ call: "sheets_new" });
        }
      } catch (e) {
        setNotice({ text: words(e), bad: true });
      }
      try {
        const r = (await appCall({ call: "sheets_recover_find" })) as { found?: boolean; message?: string };
        if (r.found) setRecover(r.message ?? "I kept your unsaved workbook.");
      } catch (e) {
        report("sheets_recover_find", e);
      }
      setStarted(true);
    })();
    // Once, at start.
  }, []);

  const takeRecovered = async () => {
    if (!(await guard())) return;
    try {
      if (await load({ call: "sheets_recover_take" })) {
        setFileToken(null);
        markChanged();
      }
      setRecover(null);
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
  };

  const dropRecovered = async () => {
    try {
      await appCall({ call: "sheets_recover_drop" });
    } catch (e) {
      report("sheets_recover_drop", e);
    }
    setRecover(null);
  };

  const asking = confirm !== null;
  useEffect(() => {
    if (asking) document.querySelector<HTMLElement>(".sheet-card .primary")?.focus();
  }, [asking]);

  useEffect(() => {
    if (started) app.setTitle(`${name}${dirty ? " (not saved)" : ""} - Sheets`.slice(0, 120));
    // `app.setTitle` is stable.
  }, [name, dirty, started]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
      const k = e.key.toLowerCase();
      if (k === "s") {
        e.preventDefault();
        void save(e.shiftKey);
      } else if (k === "o" && !e.shiftKey) {
        e.preventDefault();
        void openDialog();
      } else if (k === "n" && !e.shiftKey) {
        e.preventDefault();
        void newBook();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
    // The handlers read the latest state through refs.
  }, []);

  const onlyOffice = useOnlyOffice({
    run: (step) => appCall({ call: "sheets_edit_in_only_office", args: { step } }),
    beforeOpen: async () => {
      // The copy is made from the saved file, so save first.
      if (cur.current.dirty || !cur.current.hasFile) return save(false);
      return true;
    },
    disabled: busy,
    onNotice: (text, bad) => setNotice({ text, bad }),
    words,
  });

  // ---- drawing -------------------------------------------------------------------------

  const status = opening ? "Opening…" : dirty ? "Not saved yet" : hasFile ? "Saved" : "New workbook";
  const sheets = info.sheets ?? [];
  const typing = draft !== null || opening;

  return (
    <div class="sheets">
      <EditorBar
        label="Workbook"
        name={name}
        exports={[
          { label: word("exportExcel"), papKey: "export", run: () => void exportAs("xlsx") },
          { label: word("exportPdf"), papKey: "export.pdf", run: () => void exportAs("pdf") },
        ]}
        ask={{ on: panel === "ask", toggle: () => setPanel(panel === "ask" ? "none" : "ask") }}
        more={[
          { label: "New", run: () => void newBook() },
          { label: "Open", run: () => void openDialog() },
          ...(busy ? [] : [{ label: "Save as", run: () => void save(true) }]),
          ...onlyOffice.items,
          { label: "Close", separatorBefore: true, run: () => void closeWindow() },
        ]}
        onSave={() => void save(false)}
        off={busy}
        onLeave={() => gridRef.current?.focus()}
      >
        <BarKey label={word("undo")} papKey="undo" off={typing || undo.current.length === 0} onPress={() => void undoStep()}>
          <BarIcon name="undo" />
        </BarKey>
        <BarKey label={word("redo")} papKey="redo" off={typing || redo.current.length === 0} onPress={() => void redoStep()}>
          <BarIcon name="redo" />
        </BarKey>
        <BarLine />
        <BarPick label="Number format" value={here?.fmt ?? "general"} options={FORMATS} disabled={opening} onPick={(v) => void setFormat(v as SheetFormat)} />
        <BarLine />
        <BarKey label="Sum" off={typing} onPress={sumHere}>
          <BarIcon name="sum" />
        </BarKey>
        <BarKey
          label="Charts"
          on={panel === "charts"}
          onPress={() => {
            setPanel(panel === "charts" ? "none" : "charts");
          }}
        >
          <BarIcon name="chart" />
        </BarKey>
      </EditorBar>
      {onlyOffice.question}

      <FormulaBar
        row={sel.row}
        col={sel.col}
        value={draft ?? inputHere}
        editing={draft !== null}
        locked={opening}
        message={message}
        inputRef={barRef}
        onChange={(v) => {
          setDraft(v);
          cur.current.draft = v;
          setMessage(null);
        }}
        onCommit={() => void commitAndMove(1, 0)}
        onCancel={cancelEdit}
        onMove={(dr, dc) => void commitAndMove(dr, dc)}
      />

      {recover && (
        <div class="banner" role="status">
          <p>{recover}</p>
          <button type="button" class="primary" onClick={() => void takeRecovered()}>
            Open it
          </button>
          <button type="button" class="quiet" onClick={() => void dropRecovered()}>
            Throw it away
          </button>
        </div>
      )}
      {outside === "ask" && (
        <div class="banner bad" role="alert" data-testid="outside-ask">
          <p>This file was changed by something else while you were editing. Which do you want to keep?</p>
          <button type="button" class="primary" onClick={() => void keepMine()}>
            Keep mine
          </button>
          <button type="button" class="quiet" onClick={() => void takeTheirs()}>
            Use the other version
          </button>
        </div>
      )}
      {outside === "gone" && (
        <div class="banner" role="status" data-testid="outside-gone">
          <p>This file isn't there any more. What you see stays here until you save it again.</p>
          <button
            type="button"
            class="quiet"
            onClick={() => {
              cur.current.goneSaid = true;
              setOutside(null);
            }}
          >
            OK
          </button>
        </div>
      )}
      {notice && notice.bad && (
        <div class="banner bad" role="alert">
          <p>{notice.text}</p>
          <button type="button" class="quiet" onClick={() => setNotice(null)}>
            OK
          </button>
        </div>
      )}

      <div class="body">
        <Grid
          totalRows={totalRows}
          totalCols={totalCols}
          lastCol={Math.min(totalCols - 1, Math.max(sheetInfo?.cols ?? 0, 26) - 1)}
          cells={cells.current}
          version={version}
          row={sel.row}
          col={sel.col}
          draft={draft}
          gridRef={gridRef}
          onSelect={(r, c) => void select(r, c)}
          onType={startTyping}
          onEdit={startEdit}
          onView={onView}
          onUndo={() => void undoStep()}
          onRedo={() => void redoStep()}
          over={(view) => (
            <ChartLayer
              charts={charts ?? []}
              view={view}
              locked={opening}
              goTo={goTo}
              totalRows={totalRows}
              totalCols={totalCols}
              gridRef={gridRef}
              onPlace={placeChart}
              onRemove={removeChart}
              onChoose={() => void commit()}
              onUndo={() => void undoStep()}
              onRedo={() => void redoStep()}
              onLeave={() => gridRef.current?.focus()}
            />
          )}
        />
        {panel === "ask" && (
          <AskPanel
            result={ask}
            onAsk={(i) => void askAssistant(i)}
            onApply={() => void applySuggestion()}
            onDismiss={() => setAsk({ kind: "idle" })}
            onClose={() => {
              setPanel("none");
              gridRef.current?.focus();
            }}
          />
        )}
        {panel === "charts" && (
          <Charts
            charts={charts ?? []}
            onAdd={addChart}
            onShow={(id) => setGoTo({ id, choose: true })}
            onClose={() => {
              setPanel("none");
              gridRef.current?.focus();
            }}
          />
        )}
      </div>

      {sheets.length > 1 && (
        <div class="tabs" role="tablist" aria-label="Sheets">
          {sheets.map((s, i) => (
            <button key={i} type="button" role="tab" class="quiet" aria-selected={i === sheet ? "true" : "false"} onClick={() => void switchSheet(i)}>
              {s.name}
            </button>
          ))}
        </div>
      )}

      <div class="edfoot">
        <div class="edfoot-status" role="status" aria-live="polite">
          <span class="state">{status}</span>
          {draftAt && dirty && <span>Autosaved at {draftAt}</span>}
          {autosaveOff && <span class="autosave-off">{autosaveOff}</span>}
          {notice && !notice.bad && <span>{notice.text}</span>}
        </div>
      </div>

      {confirm && (
        <div class="sheet-backdrop">
          <div
            class="sheet-card"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="unsaved-title"
            aria-describedby="unsaved-body"
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                confirm("cancel");
              } else if (e.key === "Tab") {
                const buttons = Array.from((e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>("button"));
                const at = buttons.indexOf(document.activeElement as HTMLElement);
                const next = e.shiftKey ? (at <= 0 ? buttons.length - 1 : at - 1) : at === buttons.length - 1 ? 0 : at + 1;
                e.preventDefault();
                buttons[next]?.focus();
              }
            }}
          >
            <h2 id="unsaved-title">Save your changes?</h2>
            <p id="unsaved-body">{`"${name}" has changes that aren't saved yet.`}</p>
            <div class="actions">
              <button type="button" class="quiet" onClick={() => confirm("cancel")}>
                Cancel
              </button>
              <button type="button" class="quiet" onClick={() => confirm("discard")}>
                Don't save
              </button>
              <button type="button" class="primary" onClick={() => confirm("save")}>
                Save
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

startApp((app) => <Sheets app={app} />, { look: "light" });
