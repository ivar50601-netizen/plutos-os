// The Files app (board: PvFiles, a white window): places, devices and the Bin on the left;
// breadcrumbs, a search (it filters the folder shown; Enter looks further in)
// and a grid or list in the middle, with New folder, the sorting and the
// folders that gather files from everywhere under "More"; a preview pane; and "Ask Files" with agentd's answer drawn as the dock draws
// it. The page holds tokens only: every path stays in the host, and every name
// the host or a folder gives is drawn as a text node, never as markup.
//
// Nothing here decides what is allowed. A drop, a paste, a rename and a delete
// are requests; the host checks each one and says in words why it refused.
// Delete forever exists only in the Bin, and for what Delete left where it was
// because its drive has no Bin (#478, only when the person pressed Delete, never
// for the agent's files.move_to_bin). It always asks first.
//
// The agent reads Files by its keys (PAP): each row carries its file token in
// its key (`files.item.<token>`), and the verbs take those tokens, never a
// path: files.open, files.new_folder (in the folder shown), files.move_to_bin
// and files.rename, each on one row shown now. Their undo is Plutos's file
// snapshot (the folder shown is the page's document), not a token. Cards
// (the assistant's own approvals, Delete forever, Empty Bin) are see-only: the
// agent may read them, never answer them. So are Connect to a server and
// Eject/Disconnect: joining or leaving a network server is the student's to do.
//
// A zip's files come out when a person double-clicks it, presses Enter, or asks
// with a button or the menu (zip.tsx). Opened by another program or the agent,
// it is only shown. Compress, in the side panel and the menu, makes a zip of
// what is chosen; the new one is chosen then, with its name open for changing.
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AgentCard } from "../../gen/AgentCard";
import type { AppAgentReply } from "../../gen/apps/AppAgentReply";
import type { BinEmptyAsk } from "../../gen/apps/BinEmptyAsk";
import type { BinListReply } from "../../gen/apps/BinListReply";
import type { Crumb } from "../../gen/apps/Crumb";
import type { DriveView } from "../../gen/apps/DriveView";
import type { Entry } from "../../gen/apps/Entry";
import type { FileResultView } from "../../gen/apps/FileResultView";
import type { FilesDone } from "../../gen/apps/FilesDone";
import type { JobEnd } from "../../gen/apps/JobEnd";
import type { Listing } from "../../gen/apps/Listing";
import type { MovedItem } from "../../gen/apps/MovedItem";
import type { OpenReply } from "../../gen/apps/OpenReply";
import type { PasteMode } from "../../gen/apps/PasteMode";
import type { Place } from "../../gen/apps/Place";
import type { PlaceKind } from "../../gen/apps/PlaceKind";
import type { Preview } from "../../gen/apps/Preview";
import type { SearchStop } from "../../gen/apps/SearchStop";
import type { SmartFolder } from "../../gen/apps/SmartFolder";
import type { TrashDone } from "../../gen/apps/TrashDone";
import type { Where } from "../../gen/Where";
import { appCall, onAppMenu } from "@plutos/app/appbridge";
import { registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import { Button } from "@plutos/app/components/Button";
import { LogoMark } from "@plutos/app/components/Logo";
import { Card } from "@plutos/app/components/Card";
import type { MenuItem } from "@plutos/app/components/Menu";
import { type AppApi, startApp } from "@plutos/app";
import { documentsChanged, failed, refused, startPap, useSettle } from "@plutos/app/frame/pap";
import { LineIcon } from "../../lib/LineIcon";
import { MoreMenu } from "../../lib/MoreMenu";
import { exact, near } from "../../lib/when";
import { fmtSize, words } from "./words";
import { ZipLines, ZipPanel, type Zips } from "./zip";
import "./files.css";

/** The one type a drag carries: a marker, never a path or a name. */
export const DRAG_MARK = "application/x-pikko-drag";
/** How long a status line stays. */
export const STATUS_MS = 10_000;

const LINK_OUTSIDE_WORDS = "That link leads outside your files.";
/** The most things one zip is asked for: as many as one message to the host
 * holds (`MAX_COMPRESS_ITEMS` in app-bridge). */
const MOST_TO_COMPRESS = 1_800;
const NOT_HERE = "That isn't one of the items shown here now. Use a files.item key from this window.";

/** Why `name` can't name a file or folder, or null when it can (the host
 * checks again, and finds a free name for a new folder). */
export function nameProblem(name: string): string | null {
  if (name.trim() === "") return "A name needs some letters.";
  if (name.includes("/")) return "A name can't have / in it.";
  if (name === "." || name === "..") return "That name can't be used.";
  if (/[\u0000-\u001f\u007f]/.test(name)) return "A name can't have control characters in it.";
  if (new TextEncoder().encode(name).length > 255) return "That name is too long.";
  return null;
}

function report(what: string, e: unknown): void {
  console.log(`files: ${what} failed: ${words(e)}`);
}

// ---- small helpers ---------------------------------------------------------

const countWords = (n: number): string => (n === 1 ? "1 item" : `${n.toLocaleString("en")} items`);

const KIND_WORDS: Record<Entry["kind"], string> = {
  folder: "Folder",
  pdf: "PDF",
  document: "Document",
  spreadsheet: "Spreadsheet",
  presentation: "Presentation",
  image: "Image",
  archive: "Archive",
  audio: "Audio",
  video: "Video",
  text: "Text",
  other: "File",
};

/** A row the list draws: a folder entry, or an item in the Bin. */
interface Row extends Entry {
  /** A second line (the Bin: where it was, and when it goes). */
  sub?: string;
}

/** Whether the filter leaves `r` in the list. */
const matches = (r: Entry, filter: string): boolean => r.name.toLowerCase().includes(filter.trim().toLowerCase());

type SortKey = "name" | "modified" | "size" | "kind";
const SORTS: { key: SortKey; label: string }[] = [
  { key: "name", label: "Name" },
  { key: "modified", label: "Date modified" },
  { key: "size", label: "Size" },
  { key: "kind", label: "Kind" },
];

export function sortRows(rows: Row[], key: SortKey, descending: boolean): Row[] {
  const by = (a: Row, b: Row): number => {
    switch (key) {
      case "modified":
        return a.modified - b.modified;
      case "size":
        return a.size - b.size;
      case "kind":
        return a.kind.localeCompare(b.kind);
      default:
        return 0;
    }
  };
  const byName = (a: Row, b: Row): number => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
  const dir = descending ? -1 : 1;
  return [...rows].sort((a, b) => {
    // Folders first, always.
    if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
    if (key === "name") return dir * byName(a, b);
    const d = by(a, b);
    return d !== 0 ? dir * d : byName(a, b);
  });
}

/** The folders that gather files from everywhere. Recent is a place too, so
 * the side bar has it. */
const SMART_WORDS: Record<SmartFolder, string> = {
  recent: "Recent",
  pictures: "All pictures",
  documents: "All documents",
  large_files: "Large files",
};

function Glyph({ kind }: { kind: Entry["kind"] }) {
  const folder = kind === "folder";
  return (
    <svg class={`glyph k-${kind}`} width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
      {folder ? (
        <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
      ) : (
        <path d="M6 3h8l4 4v14H6zM14 3v4h4" />
      )}
    </svg>
  );
}

/** The small picture beside a place or a drive in the side bar (board:
 * PvFiles). It only decorates: the place's name says what it is. */
const PLACE_PATHS: Record<PlaceKind | "drive", string[]> = {
  home: ["M4 11l8-7 8 7", "M6 10v10h12V10"],
  desktop: ["M4 5h16v11H4z", "M12 16v4", "M8 20h8"],
  documents: ["M6 3h8l4 4v14H6z", "M14 3v4h4"],
  downloads: ["M12 4v11", "M7 11l5 5 5-5", "M5 20h14"],
  pictures: ["M4 5h16v14H4z", "M4 16l5-5 4 4 2-2 5 5"],
  music: ["M9 17V5l10-2v12", "M9 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z", "M19 15a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z"],
  videos: ["M4 6h16v12H4z", "M10 9.5v5l4-2.5z"],
  recent: ["M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z", "M12 7v5l3 2"],
  bin: ["M5 7h14", "M9 7V4h6v3", "M7 7l1 13h8l1-13"],
  drive: ["M4 14h16v5H4z", "M6 14l2-9h8l2 9"],
};

function PlaceIcon({ kind }: { kind: PlaceKind | "drive" }) {
  return (
    <svg class="p-icon" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      {(PLACE_PATHS[kind] ?? PLACE_PATHS.documents).map((d) => (
        <path key={d} d={d} />
      ))}
    </svg>
  );
}

// ---- what the page is looking at --------------------------------------------

type View =
  | { kind: "folder"; token: string; placeId: string | null }
  | { kind: "recent"; token: string; placeId: string | null }
  | { kind: "smart"; which: SmartFolder }
  | { kind: "search"; token: string }
  | { kind: "bin" };

/** What the card under the rows says. */
type CardState =
  | { kind: "pending" }
  | { kind: "reply"; reply: AppAgentReply }
  | { kind: "empty-bin"; ask: BinEmptyAsk }
  | { kind: "forever"; tokens: string[]; message: string }
  | { kind: "error"; message: string };

interface Status {
  text: string;
  undo: boolean;
}

/** A zip another program opened. */
interface OpenedZip {
  entry: Entry;
  /** What the place its files go to is called, when Files can't show the
   * folder it is in; else null. */
  into: string | null;
}

interface Launch {
  place: string | null;
  folder: string | null;
  notice: string | null;
  zip: OpenedZip | null;
}

function launchOf(v: unknown): Launch {
  const o = (v ?? {}) as Partial<Record<keyof Launch, unknown>>;
  const s = (x: unknown): string | null => (typeof x === "string" ? x : null);
  return { place: s(o.place), folder: s(o.folder), notice: s(o.notice), zip: (o.zip ?? null) as OpenedZip | null };
}

/** What the host keeps of this window, for when Files was hidden so long that
 * its page was gone. */
interface Kept {
  token?: string;
  /** The files of the zip Files can't show were taken out. */
  zip_done?: boolean;
}

/** The question for what couldn't go to the Bin because its drive has none (#478): the only
 * place this is said. `drives`: how many drives those items are on. */
const noBinForever = (n: number, drives: number): string =>
  `${drives > 1 ? "These drives have no Bin." : "This drive has no Bin."} Delete ${n === 1 ? "1 item" : `${n} items`} for good? This can't be undone.`;
/** What the agent hears when the item it chose has no Bin: it stays, and only the person can delete it. */
const NO_BIN_FOR_AGENT = "That item's drive has no Bin, so it stayed where it is.";
const forever = (n: number): string =>
  n === 1
    ? "Delete 1 item forever? Snapshots don't cover the bin, so this can't be undone."
    : `Delete ${n} items forever? Snapshots don't cover the bin, so this can't be undone.`;

const days = (n: number | null): string => (n === null ? "" : n <= 0 ? "goes today" : n === 1 ? "goes in 1 day" : `goes in ${n} days`);

function Files({ app }: { app: AppApi }) {
  const launch = useRef(launchOf(app.launch)).current;
  const [places, setPlaces] = useState<Place[]>([]);
  const [drives, setDrives] = useState<DriveView[]>([]);
  const [binCount, setBinCount] = useState(0);
  const [view, setView] = useState<View>({ kind: "folder", token: "", placeId: "home" });
  const [crumbs, setCrumbs] = useState<Crumb[]>([]);
  const [rows, setRows] = useState<Row[]>([]);
  const [moved, setMoved] = useState<MovedItem[]>([]);
  const [next, setNext] = useState<number | null>(null);
  /** The search or smart folder shown stopped before it looked everywhere (#480). */
  const [stopped, setStopped] = useState<SearchStop | null>(null);
  const [listToken, setListToken] = useState("");
  const [loading, setLoading] = useState(true);
  const [selected, setSelected] = useState<string[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [sort, setSort] = useState<{ key: SortKey; descending: boolean }>({ key: "name", descending: false });
  const [layout, setLayout] = useState<"grid" | "list">("grid");
  const [filter, setFilter] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [showPreview, setShowPreview] = useState(true);
  /** The search field is open (it is a button until then, as drawn). */
  const [finding, setFinding] = useState(false);
  const [renaming, setRenaming] = useState<{ token: string; value: string } | null>(null);
  const [card, setCard] = useState<CardState | null>(null);
  const [busy, setBusy] = useState(false);
  // Saving, exporting or a file operation: busy for the agent too.
  useSettle(busy);
  const [status, setStatus] = useState<Status | null>(null);
  const [preview, setPreview] = useState<{ token: string; p: Preview } | null>(null);
  const [dropOn, setDropOn] = useState<string | null>(null);
  const [connecting, setConnecting] = useState<string | null>(null);
  const [ask, setAsk] = useState("");
  /** The zip another program opened, when Files can't show its folder. */
  const [outside, setOutside] = useState<OpenedZip | null>(null);

  const listRef = useRef<HTMLDivElement>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  const askRef = useRef<HTMLInputElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const renameRef = useRef<HTMLInputElement>(null);
  const connectRef = useRef<HTMLInputElement>(null);
  const connectButtonRef = useRef<HTMLButtonElement>(null);
  /** The server address box was closed with Esc: its button gets the keyboard back. */
  const connectBack = useRef(false);
  const loadSeq = useRef(0);
  const previewSeq = useRef(0);
  const statusTimer = useRef<number | undefined>(undefined);
  const answering = useRef(false);
  /** A delete for good is under way (the ref for the handlers, the state for the buttons). */
  const forgetting = useRef(false);
  const [forgettingShown, setForgettingShown] = useState(false);
  /** The card shown now, for what ends after an await. */
  const cardNow = useRef<CardState | null>(null);
  cardNow.current = card;
  const dragging = useRef<string[]>([]);
  const selectAfter = useRef<string | null>(null);
  /** A new name that is on its way, and the token of what gets it. */
  const naming = useRef<Promise<{ from: string; to: Entry } | null>>(Promise.resolve(null));
  /** What was chosen when a zip was last asked for. */
  const compressed = useRef<string | null>(null);
  const zips = useRef<Zips>(null);
  const kept = useRef<Kept>({});
  const latest = useRef({ view, rows: [] as Row[], selected, cursor, listToken, crumbs, filter, renaming: null as string | null });

  const shown: Row[] = (() => {
    const base = rows.filter((r) => (showHidden || !r.hidden) && matches(r, filter));
    return view.kind === "bin" ? base : sortRows(base, sort.key, sort.descending);
  })();
  latest.current = { view, rows: shown, selected, cursor, listToken, crumbs, filter, renaming: renaming?.token ?? null };

  const say = (text: string, undo = false) => {
    window.clearTimeout(statusTimer.current);
    setStatus({ text, undo });
    statusTimer.current = window.setTimeout(() => setStatus(null), STATUS_MS);
  };
  const fail = (e: unknown) => say(words(e));
  const renameDone = useRef(false);
  const focusList = () => listRef.current?.focus();
  const scrollTo = (token: string) =>
    window.setTimeout(() => document.getElementById(`row-${token}`)?.scrollIntoView({ block: "nearest" }), 0);
  const keep = (what: Kept) => {
    kept.current = { ...kept.current, ...what };
    app.saveState(JSON.stringify(kept.current));
  };

  /** Puts `e`, which is new in the folder shown, in the list. */
  const addRow = (e: Entry) => setRows((all) => (all.some((r) => r.token === e.token) ? all : [...all, e]));
  /** Chooses `e`, which is in the folder shown. */
  const showEntry = (e: Entry) => {
    addRow(e);
    setShowHidden((s) => s || e.hidden);
    setSelected([e.token]);
    setCursor(e.token);
    // Two results can come at once, before this is drawn.
    latest.current = { ...latest.current, selected: [e.token], cursor: e.token };
    scrollTo(e.token);
  };
  /** Opens the name of `e`, which is in the list, for changing. */
  const editName = (e: { token: string; name: string }) => {
    renameDone.current = false;
    setRenaming({ token: e.token, value: e.name });
  };

  // ---- loading ----------------------------------------------------------------

  const loadDrives = async () => {
    try {
      setDrives((await appCall({ call: "files_drives" })) as DriveView[]);
    } catch (e) {
      report("files_drives", e);
    }
  };

  const loadBin = async (show: boolean): Promise<void> => {
    const seq = ++loadSeq.current;
    try {
      const l = (await appCall({ call: "files_bin_list" })) as BinListReply;
      setBinCount(l.items.length);
      if (!show || seq !== loadSeq.current) return;
      setView({ kind: "bin" });
      setCrumbs([{ label: "Bin", token: "" }]);
      setListToken("");
      setNext(null);
      setStopped(null);
      setMoved(l.moved);
      setRows(
        l.items.map((i) => ({
          token: i.token,
          name: i.name,
          kind: "other",
          size: 0,
          modified: i.deleted_at ?? 0,
          is_dir: false,
          hidden: false,
          link_outside: false,
          items: null,
          sub: [i.original_dir, days(i.goes_in_days)].filter((x) => x !== "").join(" · "),
        })),
      );
      setSelected([]);
      setCursor(null);
      setFilter("");
      setLoading(false);
      app.setTitle("Files: Bin");
    } catch (e) {
      if (show) {
        setLoading(false);
        fail(e);
      }
    }
  };

  const apply = (l: Listing, v: View, requested: string, append: boolean) => {
    setView(v);
    setCrumbs(l.crumbs);
    const here = l.crumbs.length > 0 ? l.crumbs[l.crumbs.length - 1]!.token : requested;
    setListToken(here);
    setNext(l.next_offset);
    // `?? null`: a reply without the field is a page that looked everywhere.
    if (!append) setStopped(l.stopped ?? null);
    setMoved([]);
    // What a job or New folder added since is in one of the later parts too.
    setRows((old) => (append ? [...old, ...l.entries.filter((e) => !old.some((r) => r.token === e.token))] : l.entries));
    if (!append) {
      const want = selectAfter.current;
      selectAfter.current = null;
      const hit = want === null ? undefined : l.entries.find((e) => e.name === want);
      setSelected(hit ? [hit.token] : []);
      setCursor(hit ? hit.token : null);
      if (hit) {
        setShowHidden((s) => s || hit.hidden);
        scrollTo(hit.token);
      }
      setFilter("");
    }
    setLoading(false);
    const last = l.crumbs[l.crumbs.length - 1];
    app.setTitle(`Files: ${(last?.label ?? "Files").slice(0, 100)}`);
    if (v.kind === "folder") keep({ token: here });
  };

  /** Shows the folder `token` names (or the folder a file's token is in,
   * selecting the file by `select`). */
  const nav = async (token: string, opts: { select?: string; placeId?: string | null; keepFocus?: boolean } = {}): Promise<boolean> => {
    const seq = ++loadSeq.current;
    selectAfter.current = opts.select ?? null;
    try {
      const l = (await appCall({ call: "files_list", args: { token, offset: 0 } })) as Listing;
      if (seq !== loadSeq.current) return false;
      const placeId =
        opts.placeId !== undefined
          ? opts.placeId
          : (placesRef.current.find((p) => p.token === token)?.id ?? (l.crumbs.length === 1 && l.crumbs[0]?.label === "Home" ? "home" : null));
      apply(l, placeId === "recent" ? { kind: "recent", token, placeId } : { kind: "folder", token, placeId }, token, false);
      if (!opts.keepFocus) window.setTimeout(focusList, 0);
      return true;
    } catch (e) {
      if (seq === loadSeq.current) {
        setLoading(false);
        fail(e);
      }
      return false;
    }
  };

  const showSmart = async (which: SmartFolder) => {
    const seq = ++loadSeq.current;
    selectAfter.current = null;
    try {
      const l = (await appCall({ call: "files_smart", args: { which } })) as Listing;
      if (seq !== loadSeq.current) return;
      // The host names only Recent; the others are called what the menu calls them.
      const crumbs = l.crumbs.length > 0 ? l.crumbs : [{ label: SMART_WORDS[which], token: "" }];
      apply({ ...l, crumbs }, { kind: "smart", which }, "", false);
    } catch (e) {
      fail(e);
    }
  };

  const more = async () => {
    if (next === null) return;
    const seq = loadSeq.current;
    try {
      const l = (await appCall({ call: "files_list", args: { token: listToken, offset: next } })) as Listing;
      if (seq === loadSeq.current) apply(l, latest.current.view, listToken, true);
    } catch (e) {
      fail(e);
    }
  };

  const placesRef = useRef<Place[]>([]);
  placesRef.current = places;

  /** Draws the current place again (after a change). */
  const reload = async () => {
    const v = latest.current.view;
    if (v.kind === "bin") await loadBin(true);
    else {
      if (v.kind === "smart") await showSmart(v.which);
      else if (v.kind === "search") await nav(v.token, { keepFocus: true });
      else await nav(v.kind === "recent" ? v.token : latest.current.listToken || v.token, { placeId: v.placeId, keepFocus: true });
      void loadBin(false);
    }
  };

  // ---- start ---------------------------------------------------------------------

  useEffect(() => {
    void (async () => {
      let ps: Place[] = [];
      try {
        ps = (await appCall({ call: "files_places" })) as Place[];
      } catch (e) {
        report("files_places", e);
        setLoading(false);
        fail(e);
        return;
      }
      placesRef.current = ps;
      setPlaces(ps);
      void loadDrives();
      void loadBin(false);
      if (launch.notice && app.restored === null) say(launch.notice);
      let restored: string | null = null;
      try {
        const s = JSON.parse(app.restored ?? "null") as Partial<Record<keyof Kept, unknown>> | null;
        restored = typeof s?.token === "string" ? s.token : null;
        if (s?.zip_done === true) kept.current = { zip_done: true };
      } catch {
        restored = null;
      }
      if (launch.zip !== null && launch.zip.into !== null && !kept.current.zip_done) setOutside(launch.zip);
      const home = ps.find((p) => p.id === "home");
      const recent = ps.find((p) => p.id === "recent");
      if (restored !== null && (await nav(restored))) return;
      if (launch.place === "bin") return void (await loadBin(true));
      if (launch.place === "recent" && recent) return void (await nav(recent.token, { placeId: "recent" }));
      if (launch.folder !== null && (await nav(launch.folder))) {
        if (launch.zip !== null) showEntry(launch.zip.entry);
        return;
      }
      if (home) await nav(home.token, { placeId: "home" });
      else setLoading(false);
    })().then(() => zips.current?.load());
  }, []);

  // ---- the card ------------------------------------------------------------------

  useEffect(() => {
    if (card !== null && card.kind !== "pending") headingRef.current?.focus();
  }, [card]);

  const closeCard = () => {
    // A delete for good that is under way can't be called off: its card stays until it ends.
    if (forgetting.current) return;
    const c = card;
    if (c?.kind === "reply" && c.reply.kind === "card" && c.reply.data.kind === "needs_approval" && !answering.current) {
      // Closing is "Not now": nothing runs.
      void appCall({ call: "agent_decline", args: { id: c.reply.data.id } }).catch((e: unknown) => report("agent_decline", e));
    }
    if (c !== null) {
      setCard(null);
      setBusy(false);
      answering.current = false;
      focusList();
    }
  };

  const fromAgent = async (p: Promise<unknown>) => {
    try {
      const reply = (await p) as AppAgentReply;
      setCard({ kind: "reply", reply });
      answering.current = false;
      setBusy(false);
      void reload();
    } catch (e) {
      answering.current = false;
      setBusy(false);
      setCard({ kind: "error", message: words(e) });
    }
  };

  const submitAsk = (e: Event) => {
    e.preventDefault();
    const text = ask.trim();
    // A delete for good is under way: its card stays until it ends (what was typed stays too).
    if (text === "" || card?.kind === "pending" || forgetting.current) return;
    setAsk("");
    setCard({ kind: "pending" });
    void fromAgent(appCall({ call: "agent_ask", args: { text } }));
  };

  const approve = (id: string) => {
    if (answering.current) return;
    answering.current = true;
    setBusy(true);
    void fromAgent(appCall({ call: "agent_approve", args: { id } }));
  };
  const notNow = (id: string) => {
    if (answering.current) return;
    answering.current = true;
    setBusy(true);
    void appCall({ call: "agent_decline", args: { id } }).then(
      () => {
        answering.current = false;
        setBusy(false);
        setCard(null);
        focusList();
      },
      (e: unknown) => {
        answering.current = false;
        setBusy(false);
        setCard({ kind: "error", message: words(e) });
      },
    );
  };
  const undoChange = (changeId: string) => {
    if (answering.current) return;
    answering.current = true;
    setBusy(true);
    void fromAgent(appCall({ call: "agent_undo", args: { change_id: changeId } }));
  };

  // ---- actions on the list -------------------------------------------------------------

  const byToken = (t: string): Row | undefined => latest.current.rows.find((r) => r.token === t) ?? rows.find((r) => r.token === t);
  const chosen = (): Row[] => latest.current.selected.map(byToken).filter((r): r is Row => r !== undefined);
  /** The folder the list is showing, when it is one (paste and new folder go there). */
  const here = (): string | null => {
    const v = latest.current.view;
    return v.kind === "folder" ? latest.current.listToken || v.token : null;
  };

  const done = (d: FilesDone) => {
    say(d.message, d.undoable);
    void reload();
  };
  /** After files_trash: its message says nothing of what has no Bin, and may be empty. */
  const trashed = (d: TrashDone) => {
    if (d.message !== "") say(d.message, d.undoable);
    void reload();
  };

  const openRow = async (r: Row) => {
    if (latest.current.view.kind === "bin") return;
    if (r.link_outside) {
      say(LINK_OUTSIDE_WORDS);
      return;
    }
    if (r.is_dir) {
      void nav(r.token);
      return;
    }
    try {
      const o = (await appCall({ call: "files_open", args: { token: r.token } })) as OpenReply;
      if (o.kind === "folder") void nav(r.token);
      else if (o.kind === "zip") zips.current?.extract(r.token, "beside");
    } catch (e) {
      fail(e);
    }
  };

  const openResult = async (r: FileResultView) => {
    try {
      const o = (await appCall({ call: "files_open", args: { token: r.token } })) as OpenReply;
      if (o.kind === "folder") void nav(r.token);
      else if (o.kind === "zip") {
        // The assistant found it: it is looked at first.
        closeCard();
        setShowPreview(true);
        void nav(r.token, { select: r.name });
      }
    } catch (e) {
      fail(e);
    }
  };

  /** Gives what `token` names another name. It has another token then. */
  const rename = (token: string, name: string): Promise<Entry> => {
    const named = appCall({ call: "files_rename", args: { token, name } }) as Promise<Entry>;
    const onItsWay = named.then(
      (to) => {
        zips.current?.renamed(token, to);
        return { from: token, to };
      },
      () => null,
    );
    naming.current = onItsWay;
    // The list has it then. Something else may get the old name, and the old
    // token with it.
    void onItsWay.then(() => {
      if (naming.current === onItsWay) naming.current = Promise.resolve(null);
    });
    return named;
  };

  // What the lines of zip files need done (zip.tsx).
  const zipStarted = (token: string) => {
    if (token !== outside?.entry.token) return;
    setOutside(null);
    keep({ zip_done: true });
  };
  const zipEnded = (end: JobEnd, last: boolean) => {
    if (end.made === null || end.place !== here()) return;
    addRow(end.made);
    const { selected: s, filter: f, renaming: r } = latest.current;
    // Nobody has chosen anything else since they pressed Compress.
    const untouched = s.length === 0 || s.join("|") === compressed.current;
    // Not from under someone who chose something else meanwhile (or, for a
    // folder that came out, several things), or who is changing a name.
    const elsewhere = end.rename ? !untouched : s.length > 1;
    if (elsewhere || r !== null || !matches(end.made, f)) return;
    showEntry(end.made);
    if (!untouched) return;
    compressed.current = end.made.token;
    // The keyboard goes to its name from the list only, not out of a field
    // or a question, and not while more results are to come.
    const at = document.activeElement;
    const free = at === null || at === document.body || listRef.current?.contains(at) === true;
    if (end.rename && last && free) editName(end.made);
  };
  const zipOpen = async (end: JobEnd) => {
    // If its name was being changed, that is done now.
    focusList();
    const named = await naming.current;
    const made = named !== null && named.from === end.made?.token ? named.to : end.made;
    if (made === null) return;
    if (made.is_dir) return void nav(made.token);
    // A new zip is shown where it is.
    const placeId = placesRef.current.find((p) => p.token === end.place)?.id;
    if (!(await nav(made.token, { placeId }))) return;
    setShowPreview(true);
    showEntry(made);
  };
  const zipUndone = (end: JobEnd, d: FilesDone) => {
    const inside = latest.current.crumbs.some((c) => c.token === end.made?.token);
    if (inside && end.place !== null) {
      say(d.message, d.undoable);
      void nav(end.place);
    } else done(d);
  };

  /** Makes one zip of everything that is chosen, beside the first of it in the
   * list. Its line says how that goes. */
  const compress = async () => {
    const { selected: s, rows: r } = latest.current;
    // If a name was being changed, that is done now.
    focusList();
    const named = await naming.current;
    const now = (token: string) => (token === named?.from ? named.to.token : token);
    // What the filter hides is chosen too.
    const chosenNow = new Set(s);
    const inOrder = [...r.map((x) => x.token).filter((t) => chosenNow.has(t)), ...s];
    const tokens = [...new Set(inOrder)].map(now);
    if (tokens.length > MOST_TO_COMPRESS) {
      say(`Choose at most ${MOST_TO_COMPRESS.toLocaleString("en")} things, or compress the folder they are in.`);
      return;
    }
    compressed.current = s.map(now).join("|");
    try {
      await appCall({ call: "files_compress", args: { tokens } });
    } catch (e) {
      fail(e);
    }
  };

  const goUp = () => {
    const c = latest.current.crumbs;
    const v = latest.current.view;
    if (v.kind !== "folder" || c.length < 2) return;
    void nav(c[c.length - 2]!.token);
  };

  const clipboard = async (mode: PasteMode) => {
    const items = latest.current.selected;
    if (items.length === 0 || latest.current.view.kind === "bin") return;
    try {
      await appCall({ call: "files_clipboard_set", args: { items, mode } });
      say(mode === "copy" ? `Copied ${items.length === 1 ? "1 item" : `${items.length} items`}.` : `Cut ${items.length === 1 ? "1 item" : `${items.length} items`}.`);
    } catch (e) {
      fail(e);
    }
  };

  const paste = async () => {
    const dest = here();
    if (dest === null) return;
    try {
      done((await appCall({ call: "files_paste", args: { dest } })) as FilesDone);
    } catch (e) {
      fail(e);
    }
  };

  const undo = async () => {
    try {
      done((await appCall({ call: "files_undo" })) as FilesDone);
    } catch (e) {
      fail(e);
    }
  };

  const trash = async () => {
    // A delete for good is under way: no other question takes its card's place.
    if (forgetting.current) return;
    // Only what is on screen: what the filter hides stays where it is, though it is still chosen.
    const { selected: s, rows: r } = latest.current;
    const tokens = s.filter((t) => r.some((x) => x.token === t));
    if (tokens.length === 0) return;
    if (latest.current.view.kind === "bin") {
      setCard({ kind: "forever", tokens, message: forever(tokens.length) });
      return;
    }
    try {
      const d = (await appCall({ call: "files_trash", args: { tokens } })) as TrashDone;
      trashed(d);
      // What has no Bin stays where it is until the person says to delete it for good.
      if (d.no_bin.length > 0) setCard({ kind: "forever", tokens: d.no_bin, message: noBinForever(d.no_bin.length, d.no_bin_drives) });
    } catch (e) {
      fail(e);
    }
  };

  /** Delete forever, from the card `from` (the Bin's, or the one for a drive with no Bin). While
   * it runs, Keep and Escape do nothing; when it ends it closes that card only, never one
   * opened since. */
  const deleteForever = async (from: CardState, tokens: string[]) => {
    if (answering.current || forgetting.current) return;
    answering.current = true;
    forgetting.current = true;
    setForgettingShown(true);
    setBusy(true);
    let ended: CardState | null = null;
    try {
      const d = (await appCall({ call: "files_delete_forever", args: { tokens } })) as FilesDone;
      done(d);
    } catch (e) {
      ended = { kind: "error", message: words(e) };
    }
    forgetting.current = false;
    setForgettingShown(false);
    answering.current = false;
    setBusy(false);
    if (cardNow.current === from) {
      setCard(ended);
      if (ended === null) focusList();
    } else if (ended !== null) {
      say(ended.message);
    }
  };

  const restore = async () => {
    const rs = chosen();
    if (rs.length === 0) return;
    let last: FilesDone | null = null;
    let put = 0;
    let refused = 0;
    let why = "";
    for (const r of rs) {
      try {
        last = (await appCall({ call: "files_bin_restore", args: { token: r.token } })) as FilesDone;
        put += 1;
      } catch (e) {
        if (refused === 0) why = words(e);
        refused += 1;
        fail(e);
      }
    }
    // Some put back and some not: the message says what is still in the Bin, and why.
    if (last && refused > 0) say(`Put back ${countWords(put)}. ${countWords(refused)} ${refused === 1 ? "is" : "are"} still in the Bin: ${why}`);
    else if (last) say(last.message);
    void loadBin(true);
  };

  const emptyBin = async () => {
    if (forgetting.current) return;
    try {
      const a = (await appCall({ call: "files_bin_empty_request" })) as BinEmptyAsk;
      setCard({ kind: "empty-bin", ask: a });
    } catch (e) {
      fail(e);
    }
  };

  const confirmEmpty = async () => {
    if (answering.current) return;
    answering.current = true;
    setBusy(true);
    try {
      const d = (await appCall({ call: "files_bin_empty_confirm" })) as FilesDone;
      setCard(null);
      say(d.message);
      void loadBin(true);
      focusList();
    } catch (e) {
      setCard({ kind: "error", message: words(e) });
    }
    answering.current = false;
    setBusy(false);
  };

  const putBack = (changeId: string) => {
    if (forgetting.current) return;
    setCard({ kind: "pending" });
    void fromAgent(appCall({ call: "agent_undo", args: { change_id: changeId } }));
  };

  const newFolder = async () => {
    const parent = here();
    if (parent === null) return;
    try {
      const e = (await appCall({ call: "files_new_folder", args: { parent, name: "New folder" } })) as Entry;
      setRows((r) => [...r, { ...e, items: 0 }]);
      setSelected([e.token]);
      setCursor(e.token);
      editName(e);
    } catch (e) {
      fail(e);
    }
  };

  const startRename = () => {
    const r = chosen();
    if (r.length !== 1 || latest.current.view.kind === "bin") return;
    editName(r[0]!);
  };

  const finishRename = async (commit: boolean) => {
    if (renameDone.current) return;
    renameDone.current = true;
    const r = renaming;
    setRenaming(null);
    focusList();
    if (!commit || r === null) return;
    const old = byToken(r.token);
    if (old === undefined || r.value === old.name || r.value.trim() === "") return;
    try {
      const e = await rename(r.token, r.value);
      setRows((all) => all.map((x) => (x.token === r.token ? { ...e, items: x.items } : x)));
      setSelected([e.token]);
      setCursor(e.token);
    } catch (err) {
      fail(err);
    }
  };

  useEffect(() => {
    const el = renameRef.current;
    if (!el || renaming === null) return;
    el.focus();
    const dot = renaming.value.lastIndexOf(".");
    el.setSelectionRange(0, dot > 0 ? dot : renaming.value.length);
  }, [renaming?.token]);

  const runSearch = async () => {
    const text = filter.trim();
    const token = here();
    if (text === "" || token === null) return;
    const seq = ++loadSeq.current;
    try {
      const l = (await appCall({ call: "files_search", args: { token, text } })) as Listing;
      if (seq !== loadSeq.current) return;
      setView({ kind: "search", token });
      setRows(l.entries);
      setNext(null);
      setStopped(l.stopped ?? null);
      setSelected([]);
      setCursor(null);
      setCrumbs([{ label: `Results for "${text.slice(0, 40)}"`, token }]);
      setFilter("");
    } catch (e) {
      fail(e);
    }
  };

  // The field takes the keyboard when it opens, and is a button again once it
  // is empty and the keyboard is elsewhere.
  useLayoutEffect(() => {
    if (finding) filterRef.current?.focus();
  }, [finding]);
  useEffect(() => {
    if (filter === "" && document.activeElement !== filterRef.current) setFinding(false);
  }, [filter]);

  // ---- selection and keys -----------------------------------------------------------------

  /** Where a choice made with Shift starts: the last thing chosen without it. */
  const anchor = useRef<string | null>(null);
  /** The anchor's place in `list`, or the cursor's when the anchor is no longer chosen. */
  const rangeStart = (list: Row[]): number => {
    const { selected: s, cursor: c } = latest.current;
    const a = anchor.current;
    const at = a !== null && s.includes(a) ? list.findIndex((x) => x.token === a) : -1;
    if (at >= 0) return at;
    anchor.current = c;
    return list.findIndex((x) => x.token === c);
  };

  const choose = (r: Row, how: "one" | "toggle" | "range") => {
    const list = latest.current.rows;
    if (how === "toggle") {
      setSelected((s) => (s.includes(r.token) ? s.filter((t) => t !== r.token) : [...s, r.token]));
      anchor.current = r.token;
    } else if (how === "range" && latest.current.cursor !== null) {
      const a = rangeStart(list);
      const b = list.findIndex((x) => x.token === r.token);
      if (a >= 0 && b >= 0) {
        setSelected(list.slice(Math.min(a, b), Math.max(a, b) + 1).map((x) => x.token));
        setCursor(r.token);
        return;
      }
      setSelected([r.token]);
      anchor.current = r.token;
    } else {
      setSelected([r.token]);
      anchor.current = r.token;
    }
    setCursor(r.token);
  };

  const columns = (): number => {
    if (layout === "list") return 1;
    const items = listRef.current?.querySelectorAll<HTMLElement>('[role="option"]');
    if (!items || items.length < 2) return 1;
    const top = items[0]!.offsetTop;
    let n = 0;
    for (const it of items) {
      if (it.offsetTop !== top) break;
      n += 1;
    }
    return Math.max(1, n);
  };

  const move = (delta: number, extend: boolean) => {
    const list = latest.current.rows;
    if (list.length === 0) return;
    const at = list.findIndex((r) => r.token === latest.current.cursor);
    const to = at < 0 ? (delta > 0 ? 0 : list.length - 1) : Math.min(list.length - 1, Math.max(0, at + delta));
    const r = list[to]!;
    // With Shift, the choice runs from the anchor to the new place, so it grows and shrinks.
    const from = extend && at >= 0 ? rangeStart(list) : -1;
    if (from >= 0) {
      setSelected(list.slice(Math.min(from, to), Math.max(from, to) + 1).map((x) => x.token));
      setCursor(r.token);
    } else {
      setSelected([r.token]);
      setCursor(r.token);
      anchor.current = r.token;
    }
    document.getElementById(`row-${r.token}`)?.scrollIntoView({ block: "nearest" });
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const t = e.target as HTMLElement;
    const typing = t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement;
    const ctrl = e.ctrlKey || e.metaKey;
    if (e.key === "Escape") {
      if (zips.current?.dismiss()) {
        e.preventDefault();
      } else if (card !== null) {
        e.preventDefault();
        closeCard();
      } else if (renaming !== null) {
        e.preventDefault();
        void finishRename(false);
      } else if (typing) {
        if (t === filterRef.current && filter !== "") setFilter("");
        else if (t === askRef.current) setAsk("");
        focusList();
      } else if (latest.current.view.kind === "search") {
        void reload();
      }
      return;
    }
    if (ctrl && e.key.toLowerCase() === "f") {
      e.preventDefault();
      if (filterRef.current) {
        filterRef.current.focus();
        filterRef.current.select();
      } else setFinding(true);
      return;
    }
    if (typing) return;
    if (ctrl) {
      switch (e.key.toLowerCase()) {
        case "c":
          e.preventDefault();
          void clipboard("copy");
          break;
        case "x":
          e.preventDefault();
          void clipboard("move");
          break;
        case "v":
          e.preventDefault();
          void paste();
          break;
        case "z":
          e.preventDefault();
          void undo();
          break;
        case "a":
          e.preventDefault();
          setSelected(latest.current.rows.map((r) => r.token));
          break;
        case "h":
          e.preventDefault();
          setShowHidden((s) => !s);
          break;
      }
      return;
    }
    if (t.closest("button, [role=menu]") !== null && t !== listRef.current) return;
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        move(columns(), e.shiftKey);
        break;
      case "ArrowUp":
        e.preventDefault();
        move(-columns(), e.shiftKey);
        break;
      case "ArrowRight":
        e.preventDefault();
        move(layout === "grid" ? 1 : columns(), e.shiftKey);
        break;
      case "ArrowLeft":
        e.preventDefault();
        move(layout === "grid" ? -1 : -columns(), e.shiftKey);
        break;
      case "Home":
        e.preventDefault();
        if (latest.current.rows[0]) choose(latest.current.rows[0], "one");
        break;
      case "End": {
        e.preventDefault();
        const l = latest.current.rows;
        if (l.length > 0) choose(l[l.length - 1]!, "one");
        break;
      }
      case "Enter": {
        e.preventDefault();
        // Held down, it opens once.
        if (e.repeat) break;
        const r = chosen();
        if (r.length === 1) {
          if (latest.current.view.kind === "bin") void restore();
          else void openRow(r[0]!);
        } else if (r.length > 1 && latest.current.view.kind === "bin") void restore();
        else if (r.length === 0 && zip !== null) zips.current?.extract(zip.entry.token, "beside");
        break;
      }
      case "Backspace":
        e.preventDefault();
        goUp();
        break;
      case "F2":
        e.preventDefault();
        startRename();
        break;
      case "Delete":
        e.preventDefault();
        void trash();
        break;
    }
  };

  // The menu bar's items (New window and Close window are the host's own):
  // each does what its key, button or place does.
  const onMenu = (item: string) => {
    const inBinNow = latest.current.view.kind === "bin";
    const place = (id: string) => {
      const p = placesRef.current.find((x) => x.id === id);
      if (p) void nav(p.token, { placeId: p.id });
    };
    switch (item) {
      case "file.new_folder":
        if (!inBinNow) void newFolder();
        break;
      case "file.extract":
      case "file.extract_to":
        if (zip === null) say("Choose a zip file first.");
        else zips.current?.extract(zip.entry.token, item === "file.extract" ? "beside" : "pick");
        break;
      case "file.compress":
        if (inBinNow) say("Things in the Bin can't be compressed.");
        else if (latest.current.selected.length === 0) say("Choose a file or folder first.");
        else void compress();
        break;
      case "edit.cut":
        void clipboard("move");
        break;
      case "edit.copy":
        void clipboard("copy");
        break;
      case "edit.paste":
        void paste();
        break;
      case "edit.rename":
        startRename();
        break;
      case "edit.move_to_bin":
        void trash();
        break;
      case "edit.select_all":
        setSelected(latest.current.rows.map((r) => r.token));
        break;
      case "view.grid":
        setLayout("grid");
        break;
      case "view.list":
        setLayout("list");
        break;
      case "view.show_hidden":
        setShowHidden((s) => !s);
        break;
      case "view.preview":
        setShowPreview((s) => !s);
        break;
      case "go.home":
        place("home");
        break;
      case "go.recent":
        place("recent");
        break;
      case "go.bin":
        void loadBin(true);
        break;
      case "go.up":
        goUp();
        break;
    }
  };
  const menuRef = useRef(onMenu);
  menuRef.current = onMenu;
  useEffect(() => onAppMenu((item) => menuRef.current(item)), []);

  // The page owns the keyboard (Esc, Ctrl+F and the rest work from any control).
  // A key pressed right after the page changed is about what it shows now.
  const keysRef = useRef(onKeyDown);
  keysRef.current = onKeyDown;
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      keysRef.current(e);
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  });

  // ---- preview ------------------------------------------------------------------------------

  useEffect(() => {
    const only = selected.length === 1 ? byToken(selected[0]!) : undefined;
    const seq = ++previewSeq.current;
    if (!only || only.is_dir || view.kind === "bin" || only.link_outside) {
      setPreview(null);
      return;
    }
    appCall({ call: "files_preview", args: { token: only.token } }).then(
      (p) => {
        if (seq === previewSeq.current) setPreview({ token: only.token, p: p as Preview });
      },
      () => {
        if (seq === previewSeq.current) setPreview({ token: only.token, p: { kind: "none", reason: "No preview." } });
      },
    );
  }, [selected.join("|"), view.kind]);

  // ---- drag and drop ---------------------------------------------------------------------------

  const hasMark = (e: DragEvent): boolean => Array.from(e.dataTransfer?.types ?? []).includes(DRAG_MARK);

  const dragStart = (e: DragEvent, r: Row) => {
    if (latest.current.view.kind === "bin") {
      e.preventDefault();
      return;
    }
    let items = latest.current.selected;
    if (!items.includes(r.token)) {
      items = [r.token];
      setSelected(items);
      setCursor(r.token);
    }
    dragging.current = items;
    if (e.dataTransfer) {
      // Only the marker: no name, path or URL ever goes into the drag.
      e.dataTransfer.clearData();
      e.dataTransfer.setData(DRAG_MARK, "1");
      e.dataTransfer.effectAllowed = "copyMove";
    }
    void appCall({ call: "files_drag_start", args: { items, mode: "move" } }).catch(fail);
  };

  const dragEnd = () => {
    dragging.current = [];
    setDropOn(null);
    void appCall({ call: "files_drag_end" }).catch((e: unknown) => report("files_drag_end", e));
  };

  /** Props that make an element a place to drop on. */
  const target = (token: string, ok = true) => ({
    onDragOver: (e: DragEvent) => {
      if (!ok || !hasMark(e) || dragging.current.includes(token)) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = e.ctrlKey ? "copy" : "move";
      setDropOn(token);
    },
    onDragLeave: () => setDropOn((d) => (d === token ? null : d)),
    onDrop: (e: DragEvent) => {
      // A drop of anything else (a file from outside) does nothing.
      e.preventDefault();
      e.stopPropagation();
      setDropOn(null);
      if (!ok || !hasMark(e) || dragging.current.includes(token)) return;
      void appCall({ call: "files_drop", args: { dest: token, copy: e.ctrlKey } }).then(
        (d) => done(d as FilesDone),
        fail,
      );
    },
  });

  useEffect(() => {
    // Nothing dropped on the page itself may make the web view navigate.
    const stop = (e: DragEvent) => e.preventDefault();
    window.addEventListener("drop", stop);
    return () => window.removeEventListener("drop", stop);
  }, []);

  // ---- drives ---------------------------------------------------------------------------------------

  const openDrive = async (d: DriveView) => {
    if (d.mounted) {
      void nav(d.token, { placeId: null });
      return;
    }
    try {
      const m = (await appCall({ call: "files_mount", args: { token: d.token } })) as DriveView;
      void loadDrives();
      void nav(m.token, { placeId: null });
    } catch (e) {
      fail(e);
    }
  };

  const eject = async (d: DriveView) => {
    try {
      const r = (await appCall({ call: "files_eject", args: { token: d.token } })) as FilesDone;
      say(r.message);
      void loadDrives();
      const h = placesRef.current.find((p) => p.id === "home");
      if (h) void nav(h.token, { placeId: "home" });
    } catch (e) {
      fail(e);
    }
  };

  // The server address box takes the keyboard when it opens, not each time the page redraws.
  const connectOpen = connecting !== null;
  useLayoutEffect(() => {
    if (connectOpen) connectRef.current?.focus();
    else if (connectBack.current) connectButtonRef.current?.focus();
    connectBack.current = false;
  }, [connectOpen]);

  const connect = async () => {
    const address = connecting?.trim() ?? "";
    if (address === "") return;
    try {
      const m = (await appCall({ call: "files_connect", args: { address } })) as DriveView;
      setConnecting(null);
      void loadDrives();
      void nav(m.token, { placeId: null });
    } catch (e) {
      fail(e);
    }
  };

  // ---- the agent's verbs (PAP) --------------------------------------------------------------------

  /** The row `token` names among those shown now (never in the Bin). */
  const shownRow = (token: string): Row | undefined =>
    latest.current.view.kind === "bin" ? undefined : latest.current.rows.find((r) => r.token === token);

  /** `files.open`: a folder opens here, a file in its program. Of a zip the
   * side panel shows what is inside, and nothing is taken out. */
  const openVerb = async (token: string): Promise<VerbResult> => {
    const r = shownRow(token);
    if (!r) return refused(NOT_HERE);
    if (r.link_outside) return refused(LINK_OUTSIDE_WORDS);
    if (r.is_dir) return (await nav(r.token, { keepFocus: true })) ? { status: "done" } : failed("That folder couldn't be opened.");
    try {
      const o = (await appCall({ call: "files_open", args: { token: r.token } })) as OpenReply;
      if (o.kind === "zip") {
        setShowPreview(true);
        showEntry(r);
        return { status: "done", message: `Files shows what is inside ${r.name}. Nothing was extracted.` };
      }
      if (o.kind === "folder") await nav(r.token, { keepFocus: true });
      return { status: "done", message: `Opened ${r.name}.` };
    } catch (e) {
      fail(e);
      return failed(words(e));
    }
  };

  /** `files.new_folder`: a folder in the folder shown (as New folder, but
   * named at once, with no rename field left open). */
  const newFolderVerb = async (name: string): Promise<VerbResult> => {
    const parent = here();
    if (parent === null) return refused("Open a folder first: a new folder goes in the folder shown.");
    const why = nameProblem(name);
    if (why) return refused(why);
    try {
      const e = (await appCall({ call: "files_new_folder", args: { parent, name } })) as Entry;
      // Shown at once if its folder still is; else the next listing has it.
      if (here() === parent) addRow({ ...e, items: 0 });
      return { status: "done", message: `Made the folder ${e.name}.` };
    } catch (e) {
      return failed(words(e));
    }
  };

  /** `files.move_to_bin`: one item to the Bin (Undo here, and Plutos's snapshot). */
  const binVerb = async (token: string): Promise<VerbResult> => {
    const r = shownRow(token);
    if (!r) return refused(NOT_HERE);
    if (latest.current.renaming === token) return refused("That item is being renamed right now.");
    try {
      const d = (await appCall({ call: "files_trash", args: { tokens: [token] } })) as TrashDone;
      trashed(d);
      // Never the question: deleting for good is the person's to do.
      if (d.no_bin.length > 0) return failed(NO_BIN_FOR_AGENT);
      return d.count === 1 ? { status: "done", message: d.message } : failed(d.message || "That couldn't be moved to the Bin.");
    } catch (e) {
      fail(e);
      return failed(words(e));
    }
  };

  /** `files.rename`: the row then has a new token (the old one is gone). */
  const renameVerb = async (token: string, name: string): Promise<VerbResult> => {
    const r = shownRow(token);
    if (!r) return refused(NOT_HERE);
    const why = nameProblem(name);
    if (why) return refused(why);
    if (latest.current.renaming === token) return refused("That item is being renamed right now.");
    if (name === r.name) return { status: "done", message: `It is already called ${name}.` };
    try {
      const e = await rename(token, name);
      setRows((all) => all.map((x) => (x.token === token ? { ...e, items: x.items } : x)));
      setSelected((sel) => sel.map((t) => (t === token ? e.token : t)));
      setCursor((c) => (c === token ? e.token : c));
      return { status: "done", message: `Renamed to ${e.name}.` };
    } catch (err) {
      return failed(words(err));
    }
  };

  const verbs = useRef({ openVerb, newFolderVerb, binVerb, renameVerb });
  verbs.current = { openVerb, newFolderVerb, binVerb, renameVerb };

  useEffect(() => {
    // The folder shown is what the page has open: Plutos snapshots it before
    // a change the agent makes here.
    startPap(() => {
      const v = latest.current.view;
      const t = v.kind === "folder" ? latest.current.listToken || v.token : "";
      return t === "" ? [] : [t];
    });
    const file = { name: "file", kind: "file_token" } as const;
    const name = { name: "name", kind: "string" } as const;
    const off = [
      // Opening a file starts a program, so it is a change (asked first), not a read.
      registerVerb({ id: "files.open", label: "Open", params: [file], risk: "change", undo: "none" }, (p) => verbs.current.openVerb(p.file as string)),
      registerVerb({ id: "files.new_folder", label: "New folder", params: [name], risk: "change", undo: "files" }, (p) =>
        verbs.current.newFolderVerb(p.name as string),
      ),
      registerVerb({ id: "files.move_to_bin", label: "Move to the Bin", params: [file], risk: "delete", undo: "files" }, (p) =>
        verbs.current.binVerb(p.file as string),
      ),
      registerVerb({ id: "files.rename", label: "Rename", params: [file, name], risk: "change", undo: "files" }, (p) =>
        verbs.current.renameVerb(p.file as string, p.name as string),
      ),
    ];
    return () => off.forEach((f) => f());
    // Once: the verbs read the latest state through refs.
  }, []);

  // Another folder shown: the host gets it with a fresh snapshot.
  const shownFolder = view.kind === "folder" ? listToken || view.token : "";
  useEffect(() => documentsChanged(), [shownFolder]);

  // ---- drawing -----------------------------------------------------------------------------------------

  const inBin = view.kind === "bin";
  const canPaste = here() !== null;
  const dropPlaces = places.filter((p) => p.id !== "recent" && p.id !== "bin");
  const current = view.kind === "folder" || view.kind === "recent" ? view.placeId : null;
  const selectedRows = selected.map(byToken).filter((r): r is Row => r !== undefined);
  const only = selectedRows.length === 1 ? selectedRows[0]! : null;
  const seen = only !== null && preview?.token === only.token ? preview.p : null;
  /** The zip the side panel is about: the one that is chosen, or with nothing
   * chosen the one another program opened. */
  const zip: OpenedZip | null =
    only !== null ? (seen?.kind === "zip" ? { entry: only, into: null } : null) : selectedRows.length === 0 && !inBin && showPreview ? outside : null;

  /** In the side panel. A zip that is chosen has its own buttons there. */
  const compressButton = !inBin && (
    <div class="z-do" data-pap-key="files.compress" data-pap-see-only="">
      <Button
        onClick={(e) => {
          // The second click of a double-click is no second press.
          if (e.detail < 2) void compress();
        }}
      >
        Compress
      </Button>
    </div>
  );

  const renderCard = () => {
    if (card === null) return null;
    const close = (
      <Button onClick={closeCard}>Close</Button>
    );
    switch (card.kind) {
      case "pending":
        return (
          <Card kind="working" heading="Thinking…" headingRef={headingRef}>
            <span class="pulse" aria-hidden="true">
              <LogoMark size={20} thinking />
            </span>
          </Card>
        );
      case "error":
        return (
          <Card kind="error" heading={card.message} headingRef={headingRef} actions={close} />
        );
      case "empty-bin":
        return (
          <Card
            kind="empty-bin"
            place="device"
            heading={card.ask.message}
            headingRef={headingRef}
            actions={
              <>
                {card.ask.count > 0 && (
                  <Button primary busy={busy} onClick={() => void confirmEmpty()}>
                    {card.ask.confirm}
                  </Button>
                )}
                <Button onClick={closeCard}>{card.ask.cancel}</Button>
              </>
            }
          />
        );
      case "forever":
        return (
          <Card
            kind="forever"
            place="device"
            heading={card.message}
            headingRef={headingRef}
            actions={
              <>
                <Button primary busy={busy} onClick={() => void deleteForever(card, card.tokens)}>
                  {forgettingShown ? "Deleting…" : "Delete forever"}
                </Button>
                <Button busy={forgettingShown} onClick={closeCard}>
                  {card.tokens.length === 1 ? "Keep it" : "Keep them"}
                </Button>
              </>
            }
          />
        );
      case "reply":
        return card.reply.kind === "files" ? (
          <Card
            kind="files"
            place={card.reply.data.place}
            heading={card.reply.data.message}
            headingRef={headingRef}
            actions={close}
          >
            {card.reply.data.results.length > 0 && (
              <ul class="results" aria-label="Results">
                {card.reply.data.results.map((r) => (
                  <li key={r.token}>
                    <button
                      type="button"
                      class="result"
                      onClick={() => void nav(r.token, { select: r.name })}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          void openResult(r);
                        }
                      }}
                    >
                      <span class="r-name" title={r.name}>{r.name}</span>
                      <span class="r-folder" title={r.folder}>{r.folder}</span>
                      <span class="r-size">{r.size === null ? "" : fmtSize(r.size)}</span>
                      <span class="r-date">{r.modified === null ? "" : near(r.modified)}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {card.reply.data.hidden > 0 && (
              <p class="hidden-note" data-part="hidden">
                {card.reply.data.hidden === 1
                  ? "1 result is outside your files and is hidden."
                  : `${card.reply.data.hidden} results are outside your files and are hidden.`}
              </p>
            )}
          </Card>
        ) : (
          agentCard(card.reply.data)
        );
    }
  };

  const agentCard = (c: AgentCard) => {
    const frame = (kind: string, heading: string, place: Where | null, body: ComponentChildren, actions: ComponentChildren) => (
      <Card kind={kind} place={place} heading={heading} headingRef={headingRef} actions={actions}>
        {body}
      </Card>
    );
    const close = <Button onClick={closeCard}>Close</Button>;
    switch (c.kind) {
      case "working":
        return (
          <Card kind="working" place={c.place} heading={c.place === "cloud" ? "Working in the cloud…" : c.place === "device" ? "Working on this device…" : "Thinking…"} headingRef={headingRef}>
            <span class="pulse" aria-hidden="true">
              <LogoMark size={20} thinking />
            </span>
          </Card>
        );
      case "done":
        return frame(
          "done",
          c.message,
          c.place,
          null,
          <>
            {c.change_id !== null && (
              <Button busy={busy} onClick={() => undoChange(c.change_id!)}>
                Undo
              </Button>
            )}
            {close}
          </>,
        );
      case "needs_approval":
        return frame(
          "needs_approval",
          c.summary,
          c.place,
          <>
            {c.details.length > 0 && (
              <ul class="details" aria-label="What it will do" tabIndex={0}>
                {c.details.map((d, i) => (
                  <li key={i} dir="auto">
                    {d}
                  </li>
                ))}
              </ul>
            )}
            {c.not_run.length > 0 && (
              <div class="not-run">
                <p class="label">Not run yet</p>
                <ul aria-label="Not run yet" tabIndex={0}>
                  {c.not_run.map((d, i) => (
                    <li key={i} dir="auto">
                      {d}
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </>,
          <>
            <Button primary busy={busy} onClick={() => approve(c.id)}>
              {c.approve_label}
            </Button>
            <Button busy={busy} onClick={() => notNow(c.id)}>
              Not now
            </Button>
          </>,
        );
      case "refused":
        return frame("refused", c.message, null, null, close);
      case "error":
        return frame("error", c.message, null, null, close);
      case "assistant_off":
        return frame("assistant_off", c.safe_mode ? `Plutos's assistant is off in safe mode: ${c.safe_mode}` : "Plutos's assistant is off.", null, null, close);
      case "assistant_too_old":
        return frame("assistant_too_old", "Update Plutos's assistant to use this.", null, null, close);
    }
  };

  // What kind each file is has a column only while the list is sorted by it
  // (as drawn, it has none); a row's name for a screen reader always says it.
  const kinds = layout === "list" && !inBin && sort.key === "kind";

  const renderRow = (r: Row) => {
    const isSel = selected.includes(r.token);
    const editing = renaming?.token === r.token;
    const label = [r.name, r.is_dir ? "folder" : KIND_WORDS[r.kind], r.link_outside ? "link leads outside your files" : ""].filter((x) => x !== "").join(", ");
    const dropProps = r.is_dir && !r.link_outside && !inBin ? target(r.token) : {};
    return (
      <div
        key={r.token}
        id={`row-${r.token}`}
        data-pap-key={inBin ? `files.bin_item.${r.token}` : `files.item.${r.token}`}
        role="option"
        aria-selected={isSel ? "true" : "false"}
        aria-label={editing ? undefined : label}
        class={`item${isSel ? " sel" : ""}${r.token === cursor ? " cur" : ""}${dropOn === r.token ? " drop" : ""}${r.hidden ? " dim" : ""}`}
        draggable={!inBin && !editing}
        onClick={(e) => choose(r, e.shiftKey ? "range" : e.ctrlKey || e.metaKey ? "toggle" : "one")}
        onDblClick={(e) => {
          // Four quick clicks open it once.
          if (e.detail < 3) void openRow(r);
        }}
        onDragStart={(e) => dragStart(e, r)}
        onDragEnd={dragEnd}
        {...dropProps}
      >
        <Glyph kind={r.kind} />
        {editing && renaming ? (
          <input
            class="rename"
            ref={renameRef}
            aria-label="New name"
            value={renaming.value}
            onInput={(e) => setRenaming({ token: r.token, value: (e.target as HTMLInputElement).value })}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") {
                e.preventDefault();
                void finishRename(true);
              } else if (e.key === "Escape") {
                e.preventDefault();
                void finishRename(false);
              }
            }}
            onBlur={() => void finishRename(true)}
          />
        ) : (
          <span class="name" title={r.name}>
            {r.name}
          </span>
        )}
        {r.link_outside && (
          <span class="mark" title={LINK_OUTSIDE_WORDS} role="img" aria-label="Link leads outside your files">
            ↗
          </span>
        )}
        {r.sub !== undefined ? <span class="sub">{r.sub}</span> : null}
        {layout === "list" && !inBin ? (
          <span class="col size">{!r.is_dir ? fmtSize(r.size) : r.items === null ? "" : countWords(r.items)}</span>
        ) : null}
        {kinds ? <span class="col kind">{r.is_dir ? "Folder" : KIND_WORDS[r.kind]}</span> : null}
        {layout === "list" && r.modified > 0 ? <span class="col date" title={exact(r.modified)}>{near(r.modified, r.is_dir)}</span> : null}
      </div>
    );
  };

  const moreItems: MenuItem[] = [
    ...(canPaste ? [{ label: "New folder", papKey: "files.new_folder", onSelect: () => void newFolder() }] : []),
    // The Bin keeps its own order, and is no place to look for files.
    ...(inBin
      ? []
      : [
          ...SORTS.map((s) => ({
            label: sort.key === s.key ? `${s.label} ✓` : s.label,
            group: "Sort by",
            papKey: `files.sort.${s.key}`,
            onSelect: () => setSort((o) => ({ key: s.key, descending: o.key === s.key ? o.descending : false })),
          })),
          {
            label: sort.descending ? "Largest or newest first ✓" : "Smallest or oldest first ✓",
            group: "Sort by",
            papKey: "files.sort.order",
            onSelect: () => setSort((o) => ({ ...o, descending: !o.descending })),
          },
          ...(["pictures", "documents", "large_files"] as const).map((which) => ({
            label: view.kind === "smart" && view.which === which ? `${SMART_WORDS[which]} ✓` : SMART_WORDS[which],
            group: "From everywhere",
            papKey: `files.smart.${which}`,
            onSelect: () => void showSmart(which),
          })),
        ]),
    {
      label: showHidden ? "Hide hidden files" : "Show hidden files",
      papKey: "files.hidden",
      separatorBefore: true,
      onSelect: () => setShowHidden((s) => !s),
    },
  ];

  return (
    <main class="files" aria-label="Files">
      <nav class="side" aria-label="Places">
        <ul class="places">
          {/* Recent comes first, as drawn. */}
          {[...places.filter((p) => p.id === "recent"), ...places.filter((p) => p.id !== "recent" && p.id !== "bin")]
            .map((p) => (
              <li key={p.id}>
                <button
                  type="button"
                  class={`place${dropOn === p.token ? " drop" : ""}`}
                  data-pap-key={`files.place.${p.id}`}
                  aria-current={current === p.id && !inBin ? "true" : undefined}
                  onClick={() => void nav(p.token, { placeId: p.id })}
                  {...(dropPlaces.includes(p) ? target(p.token) : {})}
                >
                  <PlaceIcon kind={p.kind} />
                  <span class="place-name">{p.label}</span>
                </button>
              </li>
            ))}
        </ul>
        <h2 class="side-head">Devices</h2>
        <ul class="places" aria-label="Devices">
          {drives.map((d) => (
            <li key={d.token} class="drive">
              <button
                type="button"
                class={`place${dropOn === d.token ? " drop" : ""}`}
                data-pap-key={`files.drive.${d.token}`}
                title={d.label}
                onClick={() => void openDrive(d)}
                {...(d.mounted ? target(d.token) : {})}
              >
                <PlaceIcon kind="drive" />
                <span class="place-name">{d.label}</span>
              </button>
              {(d.removable || d.network) && d.mounted && (
                <button
                  type="button"
                  class="eject"
                  data-pap-key={`files.eject.${d.token}`}
                  data-pap-see-only=""
                  aria-label={d.network ? `Disconnect ${d.label}` : `Eject ${d.label}`} onClick={() => void eject(d)}>
                  ⏏
                </button>
              )}
            </li>
          ))}
          {drives.length === 0 && <li class="none">No drives</li>}
        </ul>
        {connecting === null ? (
          <button
            ref={connectButtonRef}
            type="button"
            class="place quiet-place"
            data-pap-key="files.connect"
            data-pap-see-only=""
            onClick={() => setConnecting("")}
          >
            Connect to a server…
          </button>
        ) : (
          <form
            class="connect"
            data-pap-key="files.connect_form"
            data-pap-see-only=""
            onSubmit={(e) => {
              e.preventDefault();
              void connect();
            }}
          >
            <input
              aria-label="Server address"
              placeholder="smb://server/share"
              value={connecting}
              onInput={(e) => setConnecting((e.target as HTMLInputElement).value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.stopPropagation();
                  connectBack.current = true;
                  setConnecting(null);
                }
              }}
              ref={connectRef}
            />
            <button type="submit" class="btn">
              Connect
            </button>
          </form>
        )}
        <div class="bin-slot">
          <button
            type="button"
            class="place"
            aria-current={inBin ? "true" : undefined}
            aria-label={`Bin, ${binCount === 1 ? "1 item" : `${binCount} items`}`}
            data-pap-key="files.bin"
            onClick={() => void loadBin(true)}
          >
            <PlaceIcon kind="bin" />
            <span class="place-name">Bin</span>
            <span class="count" aria-hidden="true">{binCount}</span>
          </button>
        </div>
      </nav>

      <section class="main">
        <header class="toolbar">
          <nav class="crumbs" aria-label="Where you are">
            {crumbs.map((c, i) => {
              const last = i === crumbs.length - 1;
              const dropProps = !last && view.kind === "folder" ? target(c.token) : {};
              return (
                <span key={`${i}-${c.token}`} class="crumb-wrap">
                  {i > 0 && <span class="sep" aria-hidden="true">›</span>}
                  <button
                    type="button"
                    class={`crumb${dropOn === c.token ? " drop" : ""}`}
                    data-pap-key={`files.crumb.${i}`}
                    aria-current={last ? "page" : undefined}
                    title={c.label}
                    onClick={() => !last && view.kind === "folder" && void nav(c.token)}
                    {...dropProps}
                  >
                    {c.label}
                  </button>
                </span>
              );
            })}
          </nav>
          {inBin && (
            <>
              <button type="button" class="tool" data-pap-key="files.restore" disabled={selected.length === 0} onClick={() => void restore()}>
                Put back
              </button>
              <button type="button" class="tool" data-pap-key="files.empty_bin" onClick={() => void emptyBin()}>
                Empty Bin
              </button>
            </>
          )}
          {finding ? (
            <input
              ref={filterRef}
              class="filter"
              type="search"
              aria-label="Filter this folder"
              data-pap-key="files.filter"
              placeholder="Filter"
              value={filter}
              onInput={(e) => setFilter((e.target as HTMLInputElement).value)}
              onBlur={() => {
                if (filter === "") setFinding(false);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void runSearch();
                }
              }}
            />
          ) : (
            <button type="button" class="icon-tool" data-pap-key="files.find" aria-label="Search this folder" title="Search this folder" onClick={() => setFinding(true)}>
              <LineIcon name="search" />
            </button>
          )}
          <div class="toggle" role="group" aria-label="Layout">
            {(["grid", "list"] as const).map((l) => (
              <button
                key={l}
                type="button"
                class="icon-tool"
                data-pap-key={`files.layout.${l}`}
                aria-label={l === "grid" ? "Grid" : "List"}
                title={l === "grid" ? "Grid" : "List"}
                aria-pressed={layout === l ? "true" : "false"}
                onClick={() => setLayout(l)}
              >
                <LineIcon name={l} />
              </button>
            ))}
          </div>
          <MoreMenu id="files-more" label="More" papKey="files.menu" items={moreItems} />
        </header>

        <div class={showPreview ? "body" : "body no-preview"}>
          <div class="listwrap">
            {stopped !== null && (
              // "Nothing found." alone would say the file isn't there; the search only didn't get to it.
              <p class="stopped" role="status">
                {loading || filter !== "" || shown.length > 0
                  ? "The search stopped early, so some files may be missing."
                  : rows.length > 0
                    ? "Only hidden files were found, and the search stopped early, so some files may be missing."
                    : "Nothing found, but the search stopped early, so some files may be missing."}
              </p>
            )}
            <div
              ref={listRef}
              class={`list ${layout === "grid" ? "grid" : "rows"}${kinds ? " kinds" : ""}`}
              data-pap-key="files.list"
              role="listbox"
              aria-label={inBin ? "Bin" : "Files"}
              aria-multiselectable="true"
              aria-activedescendant={cursor !== null ? `row-${cursor}` : undefined}
              tabIndex={0}
              onClick={(e) => {
                if (e.target === e.currentTarget) setSelected([]);
              }}
            >
              {shown.map(renderRow)}
              {!loading && shown.length === 0 && (stopped === null || filter !== "") && (
                <p class="empty">
                  {filter !== "" ? "Nothing here matches the filter." : inBin ? "The Bin is empty." : view.kind === "search" ? "Nothing found." : "This folder is empty."}
                </p>
              )}
              {next !== null && (
                <button type="button" class="tool more" data-pap-key="files.more" onClick={() => void more()}>
                  Show more
                </button>
              )}
            </div>
            {inBin && moved.length > 0 && (
              <section class="moved" aria-label="Moved by Plutos">
                <h2>Moved by Plutos</h2>
                <p class="soft">Undo works for 7 days.</p>
                <ul>
                  {moved.map((m) => (
                    <li key={m.change_id}>
                      <span class="m-sum" title={m.summary}>{m.summary}</span>
                      <span class="m-at">{m.at}</span>
                      <Button onClick={() => putBack(m.change_id)}>Put back</Button>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>

          {showPreview && (
          <aside class="preview" aria-label="Preview">
            {zip !== null ? (
              <>
                <h2 class="p-name" title={zip.entry.name}>{zip.entry.name}</h2>
                <ZipPanel
                  key={zip.entry.token}
                  token={zip.entry.token}
                  into={zip.into}
                  onExtract={(to) => zips.current?.extract(zip.entry.token, to)}
                />
              </>
            ) : only === null ? (
              <>
                <p class="soft">{selectedRows.length > 1 ? `${selectedRows.length} items selected` : "Select a file to see it here."}</p>
                {selectedRows.length > 1 && compressButton}
              </>
            ) : (
              <>
                <h2 class="p-name" title={only.name}>{only.name}</h2>
                {/* An archive may turn out to be a zip, which has other words. */}
                {(only.kind !== "archive" || only.link_outside || seen !== null) && (
                  <p class="soft">
                    {only.is_dir ? "Folder" : `${KIND_WORDS[only.kind]}${only.size > 0 ? ` · ${fmtSize(only.size)}` : ""}`}
                    {only.modified > 0 ? ` · ${exact(only.modified)}` : ""}
                  </p>
                )}
                {only.link_outside && <p class="soft">{LINK_OUTSIDE_WORDS}</p>}
                {seen?.kind === "text" && <pre class="p-text">{seen.head}</pre>}
                {seen?.kind === "image" && <img class="p-img" src={seen.thumb} alt="" />}
                {seen?.kind === "none" && <p class="soft">{seen.reason}</p>}
                {!only.link_outside && (only.kind !== "archive" || seen !== null) && compressButton}
              </>
            )}
          </aside>
          )}
        </div>

        <div class="over">
          {status !== null && (
            <div class="toast" role="status" aria-label="Files">
              <span>{status.text}</span>
              {status.undo && (
                <button type="button" class="tool" data-pap-key="files.undo" onClick={() => void undo()}>
                  Undo
                </button>
              )}
            </div>
          )}

          {/* The assistant's cards ask the student: the agent may read them, never answer. */}
          {card !== null && (
            <div class="cardwrap" data-pap-key="files.card" data-pap-see-only="">
              {renderCard()}
            </div>
          )}
        </div>

        <ZipLines
          zips={zips}
          onFail={fail}
          focusList={focusList}
          onStarted={zipStarted}
          onEnded={zipEnded}
          onOpen={(end) => void zipOpen(end)}
          named={() => naming.current}
          onUndone={zipUndone}
        />

        <form class="askbar" onSubmit={submitAsk}>
          <input
            ref={askRef}
            class="ask"
            aria-label="Ask Files"
            data-pap-key="files.ask"
            placeholder="Ask Files, like “find my tax papers”"
            maxLength={500}
            value={ask}
            onInput={(e) => setAsk((e.target as HTMLInputElement).value)}
          />
          <button type="submit" class="btn go">
            Ask
          </button>
        </form>
      </section>
    </main>
  );
}

startApp((app) => <Files app={app} />, { look: "light" });
