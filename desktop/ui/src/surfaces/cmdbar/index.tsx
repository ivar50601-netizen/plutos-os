// The command bar (board: Launcher), opened by Super+Space or the dock's All
// apps: a search field, the modes, the results in groups, a detail pane for
// the selected one, and its Actions menu.
//
// Modes:
// - All: apps, files, settings, commands and the calculator (Open, Open
//   with, Copy path, and Pin to dock while the host says a dock shows:
//   `dock_shown`; beside the conversation home there is none).
// - Clipboard: what was copied, pinned items first (Copy, Pin). Nothing a
//   password manager marks secret is ever kept.
// - Snippets: short names for text pasted often (Paste copies it; Edit,
//   Delete, New snippet in a small editor). Delete asks first, in the
//   detail pane's place: "Delete snippet? It can't be undone.", with Keep
//   it focused (Esc too) and Delete taking a click only a moment after the
//   question shows, and only a press that started on it; one delete per
//   question.
// - Windows: the app windows open (Switch to, Maximise, Minimise, Close, and on
//   Pikko's compositor a "Place" group: halves, thirds, centre, next screen).
// Asking the assistant is the dock's Ask field alone (Super, or the menu
// bar's magnifier, puts the keyboard there); this bar only searches.
//
// Keys: the field keeps the keyboard. Up and Down move the selection (it
// wraps), Enter does the selected result's first action,
// Ctrl+K opens its Actions menu (arrows, Enter; Esc closes the menu and
// gives focus back to the field), Esc anywhere else closes the editor, then
// the bar. A click outside the bar closes it too. The page tells the host
// when a menu or the editor opens and closes (`surface_menu`): the host
// closes the bar on Esc itself unless one is open, and even then if the
// page doesn't answer, so a hung page never keeps the keyboard.
//
// What is typed goes to the host only (`search_query`, the lists), never to
// the assistant. query_id 0 comes when the bar closes:
// the field empties and All mode comes back. Results are opened only by the
// tokens or ids in the latest lists. Names, folders, clipboard text,
// snippets, window titles and replies are text nodes only.
import { render } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import { startMotion } from "../../lib/motion";
import { usePresence } from "../../lib/presence";
import "./cmdbar.css";
import { call, on } from "../../lib/bridge";
import type { ClipView } from "../../gen/ClipView";
import type { ResultAction } from "../../gen/ResultAction";
import type { ResultGroup } from "../../gen/ResultGroup";
import type { ResultItem } from "../../gen/ResultItem";
import type { ResultKind } from "../../gen/ResultKind";
import type { SearchMode } from "../../gen/SearchMode";
import type { SnippetView } from "../../gen/SnippetView";
import type { WindowAction } from "../../gen/WindowAction";
import type { WindowView } from "../../gen/WindowView";
import { AppIcon, appIconKey, letterTile, TONES } from "@plutos/app/components/AppIcon";
import { Menu, type MenuItem } from "@plutos/app/components/Menu";

/** How long typing rests before the host is asked. */
const QUERY_MS = 60;
const PINNED = "Pinned to the dock.";
const COPIED = "Copied. Press Ctrl+V to paste.";
const PASSWORD_NOTE = "Don’t save from password managers";
export const DELETE_SNIPPET_ASK = "Delete snippet? It can't be undone.";
/** How long the delete question is up before Delete takes a click. */
const ARM_MS = 600;

const GROUP_TITLES: Record<ResultKind, string> = {
  apps: "Apps",
  files: "Files",
  settings: "Settings",
  commands: "Commands",
  calculator: "Calculator",
};
/** What Enter (and the menu's first entry) does, by kind. */
const OPEN_LABELS: Record<ResultKind, string> = {
  apps: "Open",
  files: "Open",
  settings: "Open",
  commands: "Run",
  calculator: "Copy answer",
};
/** What the detail pane calls a result, by kind. */
const KIND_LABELS: Record<ResultKind, string> = {
  apps: "App",
  files: "File",
  settings: "Setting",
  commands: "Command",
  calculator: "Answer",
};
/** The Actions menu's "Place" group (offered when the host says the
 * compositor can place windows). */
const PLACE_ACTIONS: [string, WindowAction][] = [
  ["Left half", "snap_left_half"],
  ["Right half", "snap_right_half"],
  ["Left third", "third_left"],
  ["Middle third", "third_middle"],
  ["Right third", "third_right"],
  ["Centre", "centre"],
  ["Next screen", "next_screen"],
];
const MODES: { mode: SearchMode; label: string }[] = [
  { mode: "all", label: "All" },
  { mode: "clipboard", label: "Clipboard" },
  { mode: "snippets", label: "Snippets" },
  { mode: "windows", label: "Windows" },
];
/** The field's name and placeholder, by mode. */
const FIELD: Record<SearchMode, { label: string; placeholder: string }> = {
  all: { label: "Search", placeholder: "Search apps, files, settings and commands" },
  clipboard: { label: "Search the clipboard", placeholder: "Search the clipboard" },
  snippets: { label: "Search snippets", placeholder: "Search snippets" },
  windows: { label: "Search windows", placeholder: "Search windows" },
};
const EMPTY: Record<SearchMode, string> = {
  all: "Type to search apps, files, settings and commands.",
  clipboard: "Nothing copied yet.",
  snippets: "No snippets yet. Make one with New snippet.",
  windows: "No windows are open.",
};
type Tone = (typeof TONES)[number] | "plain";

/** One result as the list, the pane and the footer show it, whatever the mode. */
type Row = {
  key: string;
  title: string;
  detail: string;
  glyph: string;
  tone: Tone;
  /** A built-in app's drawn icon (appIconKey), shown instead of the glyph. */
  icon?: string | null;
  /** What the detail pane calls it. */
  kind: string;
  /** The detail pane's longer text (clipboard text, a snippet). */
  body?: string;
  /** What Enter does. */
  openLabel: string;
  open(): void;
  menu(): MenuItem[];
};
type Group = { key: string; title: string; rows: Row[] };

type Editor = { id: number | null; short: string; text: string };

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** A name's tile: its first character on a colour from the name. */
const tile = letterTile;

function Tile({ row, big }: { row: Row; big?: boolean }) {
  if (row.icon) return <AppIcon class={`tile${big ? " big" : ""}`} name={row.title} icon={row.icon} />;
  return (
    <span class={`tile ${row.tone}${big ? " big" : ""}`} aria-hidden="true">
      {row.glyph}
    </span>
  );
}

/** Snippet Delete's question: Keep it has the keyboard (Enter keeps, as
 * Esc does); Delete is armed a moment after it shows, takes a pointer
 * click only when the press started on the question, and is sent once. */
function DeleteAsk({ short, onKeep, onDelete }: { short: string; onKeep(): void; onDelete(): void }) {
  const [armed, setArmed] = useState(false);
  const keepRef = useRef<HTMLButtonElement>(null);
  const sent = useRef(false);
  const pressed = useRef(false);
  useLayoutEffect(() => {
    keepRef.current?.focus();
    const t = window.setTimeout(() => setArmed(true), ARM_MS);
    return () => window.clearTimeout(t);
  }, []);
  const del = (e: MouseEvent) => {
    if (!armed || sent.current) return;
    if (e.detail > 0 && !pressed.current) return;
    sent.current = true;
    onDelete();
  };
  return (
    <div
      class="pane ask-delete"
      role="alertdialog"
      aria-modal="false"
      aria-labelledby="delete-ask"
      aria-describedby="delete-what"
      onPointerDown={() => {
        pressed.current = true;
      }}
    >
      <p id="delete-ask" class="ask-text">
        {DELETE_SNIPPET_ASK}
      </p>
      <p id="delete-what" class="pane-detail" dir="auto">
        {short}
      </p>
      <div class="editor-buttons">
        <button type="button" class="secondary" ref={keepRef} onClick={onKeep}>
          Keep it
        </button>
        <button
          type="button"
          class={armed ? "primary" : "primary arming"}
          aria-disabled={armed ? undefined : "true"}
          onClick={del}
        >
          Delete
        </button>
      </div>
    </div>
  );
}

function CommandBar() {
  const [mode, setMode] = useState<SearchMode>("all");
  const [text, setText] = useState("");
  const [groups, setGroups] = useState<ResultGroup[]>([]);
  /** A dock shows (the host's `dock_shown`): only then is Pin to dock offered. */
  const [dockShown, setDockShown] = useState(false);
  const [clips, setClips] = useState<ClipView[]>([]);
  const [snippets, setSnippets] = useState<SnippetView[]>([]);
  const [windows, setWindows] = useState<WindowView[]>([]);
  // The host says the compositor can place windows (Pikko's own does; a
  // stock one does not, and then the Place actions are not offered).
  const [canPlace, setCanPlace] = useState(false);
  const [sel, setSel] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const [editor, setEditor] = useState<Editor | null>(null);
  /** The snippet Delete is asking about. */
  const [deleting, setDeleting] = useState<{ id: number; short: string } | null>(null);
  const [notice, setNotice] = useState("");
  /** The text of the latest list asked for, and the text whose answer is
   * shown: "No results." is said only for an answer to what is typed now,
   * never while the host is still searching. */
  const askedText = useRef<string | null>(null);
  const [answered, setAnswered] = useState<string | null>(null);
  const fieldRef = useRef<HTMLInputElement>(null);
  const shortRef = useRef<HTMLInputElement>(null);
  const lastId = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  /** The mode shown now, and the number of the latest list asked for. */
  const modeRef = useRef<SearchMode>("all");
  modeRef.current = mode;
  const listSeq = useRef(0);
  /** What is typed isn't answered yet: the list shown is an older search's. */
  const stale = useRef(false);
  /** Enter was pressed while it was: open the top result once it is answered. */
  const enterWaits = useRef(false);
  const [openNow, setOpenNow] = useState(0);

  const focusField = () => fieldRef.current?.focus();
  const close = () => void call({ call: "surface_close" }).catch(() => undefined);

  /** Asks the host for `m`'s list (all of it when nothing is typed). */
  const list = (m: SearchMode, value: string) => {
    askedText.current = value;
    const seq = ++listSeq.current;
    const fresh = () => seq === listSeq.current && modeRef.current === m;
    const blank = value === "";
    stale.current = true;
    /** This list is the one shown now: an Enter that waited for it opens. */
    const settled = () => {
      stale.current = false;
      if (enterWaits.current) {
        enterWaits.current = false;
        setOpenNow((n) => n + 1);
      }
    };
    const fail = (e: unknown) => {
      if (!fresh()) return;
      stale.current = false;
      enterWaits.current = false;
      setNotice(message(e));
    };
    switch (m) {
      case "clipboard":
        (blank ? call({ call: "clip_list" }) : call({ call: "search_query", args: { text: value, mode: m } }))
          .then((ok) => {
            const items = (ok as { items?: ClipView[] } | null)?.items;
            if (!fresh()) return;
            if (Array.isArray(items)) setClips(items);
            settled();
          })
          .catch(fail);
        break;
      case "snippets":
        (blank ? call({ call: "snippet_list" }) : call({ call: "search_query", args: { text: value, mode: m } }))
          .then((ok) => {
            const items = (ok as { items?: SnippetView[] } | null)?.items;
            if (!fresh()) return;
            if (Array.isArray(items)) setSnippets(items);
            settled();
          })
          .catch(fail);
        break;
      case "windows":
        (blank ? call({ call: "windows_list" }) : call({ call: "search_query", args: { text: value, mode: m } }))
          .then((ok) => {
            const reply = ok as { windows?: WindowView[]; place?: boolean } | null;
            const items = reply?.windows;
            if (!fresh()) return;
            if (Array.isArray(items)) {
              setWindows(items);
              setCanPlace(reply?.place === true);
            }
            settled();
          })
          .catch(fail);
        break;
      case "all":
        // The host sends the results as an event before this call returns;
        // one a newer search overtook fails.
        call({ call: "search_query", args: { text: value, mode: "all" } })
          .then(() => {
            if (fresh()) settled();
          })
          .catch(() => {
            if (!fresh()) return;
            stale.current = false;
            enterWaits.current = false;
          });
        break;
    }
  };

  // A list came (the host drops one a newer search overtook, and the page
  // drops a late one): it answers the latest text asked for.
  useEffect(() => setAnswered(askedText.current), [groups, clips, snippets, windows]);
  // Closed: what was asked before is not the next search's answer.
  useEffect(
    () =>
      on("results", (d) => {
        if (d.query_id === 0) askedText.current = null;
      }),
    [],
  );

  /** Asks the host for the current mode's list again (after a change). */
  const relist = () => list(modeRef.current, fieldRef.current?.value ?? "");

  useEffect(() => {
    const offs = [
      on("results", (d) => {
        if (d.query_id === 0) {
          // Closed: start empty, in All mode, next time.
          window.clearTimeout(timer.current);
          timer.current = undefined;
          stale.current = false;
          enterWaits.current = false;
          setText("");
          setNotice("");
          setMenuOpen(false);
          setEditor(null);
          setDeleting(null);
          setMode("all");
          modeRef.current = "all";
          setClips([]);
          setSnippets([]);
          setWindows([]);
          lastId.current = 0;
          focusField();
        } else if (d.query_id < lastId.current) {
          return;
        } else {
          lastId.current = d.query_id;
        }
        setGroups(d.groups);
        if (modeRef.current === "all") setSel(0);
      }),
      on("clip", (d) => {
        if (modeRef.current === "clipboard") setClips(d.items);
      }),
      on("dock_shown", (d) => setDockShown(d.on)),
      on("windows", (d) => {
        if (modeRef.current === "windows") {
          setWindows(d.windows);
          setCanPlace(d.place);
        }
      }),
    ];
    focusField();
    call({ call: "surface_ready" }).catch(() => undefined);
    return () => offs.forEach((off) => off());
  }, []);

  // ------------------------------------------------------------- rows

  const act = (token: string, action: ResultAction) => {
    setMenuOpen(false);
    setNotice("");
    focusField();
    call({ call: "search_action", args: { token, action } })
      .then(() => {
        if (action.kind === "pin_to_dock") setNotice(PINNED);
      })
      .catch((e: unknown) => setNotice(message(e)));
  };

  /** A call from a row or its menu: the menu closes, the host's words show. */
  const doing = (c: Parameters<typeof call>[0], done?: string, after?: () => void) => {
    setMenuOpen(false);
    setNotice("");
    focusField();
    call(c)
      .then(() => {
        if (done) setNotice(done);
        after?.();
      })
      .catch((e: unknown) => setNotice(message(e)));
  };

  const resultRow = (item: ResultItem, kind: ResultKind): Row => {
    const t = tile(item.title);
    const menu = (): MenuItem[] => {
      const items: MenuItem[] = [{ label: OPEN_LABELS[kind], onSelect: () => act(item.token, { kind: "open" }) }];
      for (const app of item.open_with) {
        items.push({
          label: `Open with ${app.name}`,
          onSelect: () => act(item.token, { kind: "open_with", desktop_id: app.desktop_id }),
        });
      }
      if (item.copyable) items.push({ label: "Copy path", onSelect: () => act(item.token, { kind: "copy_path" }) });
      if (item.pinnable && dockShown) items.push({ label: "Pin to dock", onSelect: () => act(item.token, { kind: "pin_to_dock" }) });
      return items;
    };
    return {
      key: item.token,
      title: item.title,
      detail: item.detail,
      glyph: kind === "calculator" ? "=" : kind === "commands" ? "›" : t.letter,
      tone: kind === "apps" ? t.tone : "plain",
      icon: kind === "apps" ? appIconKey(null, item.title) : null,
      kind: KIND_LABELS[kind],
      openLabel: OPEN_LABELS[kind],
      open: () => {
        setNotice("");
        call({ call: "search_open", args: { token: item.token } }).catch((e: unknown) => setNotice(message(e)));
      },
      menu,
    };
  };

  const clipRow = (c: ClipView): Row => {
    const copy = () => doing({ call: "clip_copy", args: { id: c.id } }, COPIED);
    const pin = (on: boolean) => doing({ call: "clip_pin", args: { id: c.id, on } });
    return {
      key: `clip-${c.id}`,
      title: c.title,
      detail: c.detail,
      glyph: c.kind === "image" ? "▣" : "¶",
      tone: "plain",
      kind: `${c.kind === "image" ? "Image" : "Text"}${c.pinned ? " · Pinned" : ""}`,
      body: c.body,
      openLabel: "Copy",
      open: copy,
      menu: () => [
        { label: "Copy", onSelect: copy },
        c.pinned ? { label: "Unpin", onSelect: () => pin(false) } : { label: "Pin", onSelect: () => pin(true) },
      ],
    };
  };

  const openEditor = (e: Editor) => {
    setMenuOpen(false);
    setNotice("");
    setDeleting(null);
    setEditor(e);
  };

  /** Delete asks first (nothing is sent until it is answered). */
  const askDelete = (s: SnippetView) => {
    setMenuOpen(false);
    setNotice("");
    setEditor(null);
    setDeleting({ id: s.id, short: s.short });
  };

  const keepSnippet = () => {
    setDeleting(null);
    focusField();
  };

  const deleteSnippet = (id: number) => {
    setDeleting(null);
    doing({ call: "snippet_delete", args: { id } }, "Snippet deleted.", relist);
  };

  const snippetRow = (s: SnippetView): Row => {
    const t = tile(s.short);
    const paste = () => doing({ call: "snippet_copy", args: { id: s.id } }, COPIED);
    return {
      key: `snippet-${s.id}`,
      title: s.short,
      detail: s.text.split("\n")[0] ?? "",
      glyph: t.letter,
      tone: t.tone,
      kind: "Snippet",
      body: s.text,
      openLabel: "Paste",
      open: paste,
      menu: () => [
        { label: "Paste", onSelect: paste },
        { label: "Edit", onSelect: () => openEditor({ id: s.id, short: s.short, text: s.text }) },
        { label: "Delete", onSelect: () => askDelete(s) },
        { label: "New snippet", onSelect: () => openEditor({ id: null, short: "", text: "" }) },
      ],
    };
  };

  const windowRow = (w: WindowView): Row => {
    const t = tile(w.app);
    const winAct = (action: WindowAction) => doing({ call: "windows_act", args: { id: w.id, action } });
    const states = [w.minimised ? "Minimised" : "", w.maximised ? "Maximised" : ""].filter((s) => s !== "");
    const menu: MenuItem[] = [{ label: "Switch to", onSelect: () => winAct("activate") }];
    if (!w.maximised) menu.push({ label: "Maximise", onSelect: () => winAct("maximise") });
    if (!w.minimised) menu.push({ label: "Minimise", onSelect: () => winAct("minimise") });
    menu.push({ label: "Close", onSelect: () => winAct("close") });
    if (canPlace) {
      for (const [label, action] of PLACE_ACTIONS) {
        menu.push({ label, group: "Place", onSelect: () => winAct(action) });
      }
    }
    return {
      key: `window-${w.id}`,
      title: w.title,
      detail: [w.app, ...states].join(" · "),
      glyph: t.letter,
      tone: t.tone,
      icon: appIconKey(null, w.app),
      kind: w.active ? "Window · In front" : "Window",
      openLabel: "Switch to",
      open: () => winAct("activate"),
      menu: () => menu,
    };
  };

  const shown: Group[] = (() => {
    switch (mode) {
      case "all":
        return groups.map((g) => ({
          key: g.kind,
          title: GROUP_TITLES[g.kind],
          rows: g.items.map((item) => resultRow(item, g.kind)),
        }));
      case "clipboard": {
        const pinned = clips.filter((c) => c.pinned).map(clipRow);
        const recent = clips.filter((c) => !c.pinned).map(clipRow);
        return [
          { key: "pinned", title: "Pinned", rows: pinned },
          { key: "recent", title: "Recent", rows: recent },
        ].filter((g) => g.rows.length > 0);
      }
      case "snippets":
        return snippets.length > 0 ? [{ key: "snippets", title: "Snippets", rows: snippets.map(snippetRow) }] : [];
      case "windows":
        return windows.length > 0 ? [{ key: "windows", title: "Windows", rows: windows.map(windowRow) }] : [];
    }
  })();
  const rows: Row[] = shown.flatMap((g) => g.rows);
  const current: Row | undefined = rows[Math.min(sel, rows.length - 1)];
  const actions = usePresence(menuOpen && current !== undefined);

  // ------------------------------------------------------------- keys

  // Ctrl+K opens (or closes) the selected result's Actions menu, and Esc
  // closes the menu if it is open, else the editor, else the bar, wherever
  // focus is (the menu's own Esc stops there). Listened to once; it reads
  // what is shown now through refs, so a key pressed right after new
  // results arrive is never lost.
  const shownRef = useRef<{ current: Row | undefined; menuOpen: boolean; editing: boolean; asking: boolean }>({
    current: undefined,
    menuOpen: false,
    editing: false,
    asking: false,
  });
  shownRef.current = { current, menuOpen, editing: editor !== null, asking: deleting !== null };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        if (shownRef.current.menuOpen) {
          setMenuOpen(false);
          focusField();
        } else if (shownRef.current.asking) {
          // Esc is Keep it.
          setDeleting(null);
          focusField();
        } else if (shownRef.current.editing) {
          setEditor(null);
          focusField();
        } else {
          close();
        }
        return;
      }
      if (
        e.ctrlKey &&
        !e.altKey &&
        !e.metaKey &&
        e.key.toLowerCase() === "k" &&
        !shownRef.current.editing &&
        !shownRef.current.asking
      ) {
        e.preventDefault();
        if (shownRef.current.menuOpen) {
          setMenuOpen(false);
          focusField();
        } else if (shownRef.current.current) {
          setMenuOpen(true);
        }
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  // The host lets Esc through to the page only while a menu (or the
  // snippet editor, or Delete's question) is open.
  const pageHasEsc = menuOpen || editor !== null || deleting !== null;
  const toldMenu = useRef(false);
  useEffect(() => {
    if (toldMenu.current === pageHasEsc) return;
    toldMenu.current = pageHasEsc;
    call({ call: "surface_menu", args: { open: pageHasEsc } }).catch(() => undefined);
  }, [pageHasEsc]);

  useLayoutEffect(() => {
    if (editor !== null) shortRef.current?.focus();
  }, [editor === null]);

  const switchMode = (m: SearchMode) => {
    window.clearTimeout(timer.current);
    timer.current = undefined;
    enterWaits.current = false;
    setMode(m);
    modeRef.current = m;
    setText("");
    setSel(0);
    setMenuOpen(false);
    setEditor(null);
    setDeleting(null);
    setNotice("");
    list(m, "");
    focusField();
  };

  const query = (value: string) => {
    setText(value);
    setNotice("");
    window.clearTimeout(timer.current);
    // Typing on after Enter means the person isn't done: nothing opens.
    enterWaits.current = false;
    stale.current = true;
    const m = mode;
    timer.current = window.setTimeout(() => {
      timer.current = undefined;
      list(m, value);
    }, QUERY_MS);
    if (m !== "all") setSel(0);
  };

  const onFieldKey = (e: KeyboardEvent) => {
    const n = rows.length;
    switch (e.key) {
      case "ArrowDown":
        if (n > 0) setSel((s) => (Math.min(s, n - 1) + 1) % n);
        break;
      case "ArrowUp":
        if (n > 0) setSel((s) => (Math.min(s, n - 1) - 1 + n) % n);
        break;
      case "Enter":
        if (stale.current) {
          // The list is an older search's: search for what is typed now,
          // and open its top result when it comes.
          enterWaits.current = true;
          if (timer.current !== undefined) {
            window.clearTimeout(timer.current);
            timer.current = undefined;
            list(modeRef.current, fieldRef.current?.value ?? text);
          }
        } else {
          current?.open();
        }
        break;
      default:
        return;
    }
    e.preventDefault();
  };

  // An Enter that waited: the new list is drawn now, so open its top row.
  useEffect(() => {
    if (openNow > 0) current?.open();
  }, [openNow]);

  const saveSnippet = (e: Editor) => {
    setNotice("");
    call({ call: "snippet_save", args: { id: e.id, short: e.short, text: e.text } })
      .then(() => {
        setEditor(null);
        setNotice("Snippet saved.");
        focusField();
        relist();
      })
      .catch((err: unknown) => setNotice(message(err)));
  };

  // ------------------------------------------------------------- view

  const optionId = (i: number) => `result-${i}`;
  let index = -1;
  const field = FIELD[mode];

  return (
    <>
      <div
        class="catcher"
        aria-hidden="true"
        onPointerDown={(e) => {
          if (e.target === e.currentTarget) close();
        }}
      />
      <div class="bar" role="dialog" aria-label="Command bar">
        <div class="search">
          <svg class="glass" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
            <circle cx="11" cy="11" r="7" />
            <path d="M20 20l-3.5-3.5" />
          </svg>
          <input
            id="q"
            ref={fieldRef}
            type="text"
            role="combobox"
            aria-label={field.label}
            aria-autocomplete="list"
            aria-expanded={rows.length > 0 ? "true" : "false"}
            aria-controls="results"
            aria-activedescendant={current ? optionId(rows.indexOf(current)) : undefined}
            autocomplete="off"
            spellcheck={false}
            placeholder={field.placeholder}
            value={text}
            onInput={(e) => query(e.currentTarget.value)}
            onKeyDown={onFieldKey}
          />
        </div>
        <div class="modes" role="group" aria-label="Modes">
          {MODES.map((m) => (
            <button
              key={m.mode}
              type="button"
              class="mode"
              aria-pressed={m.mode === mode ? "true" : "false"}
              onPointerDown={(e) => e.preventDefault()}
              onClick={() => switchMode(m.mode)}
            >
              {m.label}
            </button>
          ))}
          {mode === "clipboard" && (
            <p class="note">
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" aria-hidden="true">
                <rect x="5" y="11" width="14" height="10" rx="2" />
                <path d="M8 11V8a4 4 0 0 1 8 0v3" />
              </svg>
              <span>{PASSWORD_NOTE}</span>
            </p>
          )}
        </div>
        <div class="body">
          <div class="list" id="results" role="listbox" aria-label="Results">
              {shown.map((g) => (
                <div key={g.key} class="group" role="group" aria-labelledby={`group-${g.key}`}>
                  <div class="group-title" id={`group-${g.key}`} role="presentation">
                    {g.title}
                  </div>
                  {g.rows.map((row) => {
                    index += 1;
                    const i = index;
                    const on = current?.key === row.key;
                    return (
                      <div
                        key={row.key}
                        id={optionId(i)}
                        class="option"
                        role="option"
                        aria-selected={on ? "true" : "false"}
                        onPointerDown={(e) => e.preventDefault()}
                        onPointerMove={() => {
                          if (!on) setSel(i);
                        }}
                        onClick={() => {
                          setSel(i);
                          row.open();
                        }}
                      >
                        <Tile row={row} />
                        <span class="title" dir="auto">
                          {row.title}
                        </span>
                        <span class="detail" dir="auto">
                          {row.detail}
                        </span>
                      </div>
                    );
                  })}
                </div>
              ))}
          </div>
          {rows.length === 0 && (
            <p class="empty">{text.trim() === "" ? EMPTY[mode] : "No results."}</p>
          )}
          {/* Always on the page, so a screen reader hears "No results." when a
              search comes back empty; empty again once there are results. */}
          <p class="found" role="status">
            {rows.length === 0 && text.trim() !== "" && answered === text ? "No results." : ""}
          </p>
          {deleting !== null ? (
            <DeleteAsk
              key={deleting.id}
              short={deleting.short}
              onKeep={keepSnippet}
              onDelete={() => deleteSnippet(deleting.id)}
            />
          ) : editor !== null ? (
            <form
              class="pane editor"
              aria-label="Snippet"
              onSubmit={(e) => {
                e.preventDefault();
                saveSnippet(editor);
              }}
            >
              <label class="field-label" for="snippet-short">
                Short name
              </label>
              <input
                id="snippet-short"
                ref={shortRef}
                type="text"
                autocomplete="off"
                spellcheck={false}
                maxLength={40}
                value={editor.short}
                onInput={(e) => setEditor({ ...editor, short: e.currentTarget.value })}
              />
              <label class="field-label" for="snippet-text">
                Text
              </label>
              <textarea
                id="snippet-text"
                spellcheck={false}
                value={editor.text}
                onInput={(e) => setEditor({ ...editor, text: e.currentTarget.value })}
              />
              <div class="editor-buttons">
                <button type="submit" class="primary">
                  Save
                </button>
                <button
                  type="button"
                  class="secondary"
                  onClick={() => {
                    setEditor(null);
                    focusField();
                  }}
                >
                  Cancel
                </button>
              </div>
            </form>
          ) : (
            current && (
              <aside class="pane" aria-label="Details">
                <Tile row={current} big />
                <h2 class="pane-title" dir="auto">
                  {current.title}
                </h2>
                <p class="pane-detail" dir="auto">
                  {current.detail}
                </p>
                {current.body !== undefined && current.body !== "" && (
                  <p class="pane-body" dir="auto">
                    {current.body}
                  </p>
                )}
                <p class="pane-kind">{current.kind}</p>
              </aside>
            )
          )}
        </div>
        <div class="foot">
          <p class="notice" role="status">
            {notice}
          </p>
          {mode === "snippets" && (
            <button
              type="button"
              class="actions"
              onPointerDown={(e) => e.preventDefault()}
              onClick={() => openEditor({ id: null, short: "", text: "" })}
            >
              New snippet
            </button>
          )}
          {current && (
            <>
              <span class="hint">
                <kbd>Enter</kbd> {current.openLabel}
              </span>
              <button
                type="button"
                class="actions"
                aria-haspopup="menu"
                aria-expanded={menuOpen ? "true" : "false"}
                aria-controls={menuOpen ? "actions-menu" : undefined}
                onPointerDown={(e) => e.preventDefault()}
                onClick={() => setMenuOpen((o) => !o)}
              >
                Actions <kbd>Ctrl K</kbd>
              </button>
            </>
          )}
        </div>
        {actions.mounted && current && (
          <Menu
            key={actions.opens}
            leaving={actions.leaving}
            id="actions-menu"
            label="Actions"
            items={current.menu()}
            start="first"
            onClose={() => {
              setMenuOpen(false);
              focusField();
            }}
          />
        )}
      </div>
    </>
  );
}

// Opens and closes with the host: see lib/motion.ts.
startMotion();
const root = document.getElementById("root");
if (root) {
  render(<CommandBar />, root);
}
