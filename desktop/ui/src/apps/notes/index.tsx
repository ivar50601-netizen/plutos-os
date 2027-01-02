// The Notes app (board: AppNotes; white, as drawn in PvNotes): a list of
// notes with the pinned ones first, an editor, and Summarise. A note with
// checklist lines is shown as drawn: its first line a heading, then its lines
// in order, each checklist line a row with a blue tick; "Edit text" opens the
// note's own text to change, and "Done" goes back. What is done to a note (Edit
// text, Pin, Summarise, Delete) is in the "More" menu beside it. No folders, sharing or "Ask Notes" (ruling 6).
//
// The page keeps nothing. Typing sends a draft to the host (at most one every
// 300 ms); the host writes the note file after 2 s without another, says so
// with a `saved` event, and only then does the footer say "Saved on this
// device". Leaving the field, pinning, switching notes and every other action
// that would lose the draft commit it first. A click on a check box is
// `notes_toggle_item`: the host flips the line and answers with the note.
// Everything the host or a note says is shown as text, never as markup.
//
// The agent reads Notes by its keys (PAP) and calls its verbs by name:
// notes.new, notes.set_title, notes.append and notes.delete, each with an
// undo token that notes.undo takes back (pap.ts has the text rules). A token
// names a note by its id, not the note shown, so it stays good while the
// student moves between notes; before an undo writes, it checks that the
// change is still in the note's text and leaves the note alone if not.
import { useEffect, useRef, useState } from "preact/hooks";
import type { NotesEvent } from "../../gen/apps/NotesEvent";
import type { NotesListReply } from "../../gen/apps/NotesListReply";
import type { NoteRow } from "../../gen/apps/NoteRow";
import type { NotesSummary } from "../../gen/apps/NotesSummary";
import type { NoteView } from "../../gen/apps/NoteView";
import type { Recovered } from "../../gen/apps/Recovered";
import { appCall, onAppMenu, onHostEvent } from "@plutos/app/appbridge";
import { WHERE_TAG } from "@plutos/app/components/Card";
import { registerUndoVerb, registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import { type AppApi, startApp } from "@plutos/app";
import { done, failed, refused, startPap, UndoTokens } from "@plutos/app/frame/pap";
import { MoreMenu } from "../../lib/MoreMenu";
import { near } from "../../lib/when";
import { appendTo, type Change, retitle, takeBack, titleProblem } from "./pap";
import "./notes.css";

/** The most drafts the page sends: one per this many milliseconds. */
export const DRAFT_EVERY_MS = 300;
/** How long Undo is offered after a delete. */
export const UNDO_MS = 10_000;
/** The bridge takes 64 KB a call, JSON-escaped; a note typed here stays well inside. */
export const MAX_NOTE_BYTES = 30_000;

const TOO_LONG = "This note is as long as Notes can hold for now.";
const NO_NOTE = "No note is open. Open one, or make a new one first.";

const tooLong = (body: string): boolean => new TextEncoder().encode(body).length > MAX_NOTE_BYTES;

function report(what: string, e: unknown): void {
  console.log(`notes: ${what} failed: ${e instanceof Error ? e.message : String(e)}`);
}

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** The first non-blank line, trimmed, at most 80 characters (the host's rule). */
export function titleOf(body: string): string {
  const line = body
    .split("\n")
    .map((l) => l.trim())
    .find((l) => l !== "");
  return [...(line ?? "")].slice(0, 80).join("");
}

export interface Item {
  line: number;
  done: boolean;
  text: string;
}

/** One line of a note as the drawn view shows it. */
export type Line =
  | { kind: "title"; line: number; text: string }
  | { kind: "text"; line: number; text: string }
  | { kind: "item"; line: number; done: boolean; text: string };

/** A note's lines as drawn (PvNotes): the first line, when it is not a
 * checklist line, is the heading; empty lines are left out; checklist lines
 * keep their place among the others. */
export function linesOf(body: string): Line[] {
  const out: Line[] = [];
  body.split("\n").forEach((l, line) => {
    const m = /^\s*- \[( |x|X)\] (.*)$/.exec(l);
    if (m) out.push({ kind: "item", line, done: m[1] !== " ", text: (m[2] ?? "").trimEnd() });
    else if (l.trim() === "") return;
    else out.push({ kind: line === 0 ? "title" : "text", line, text: l });
  });
  return out;
}

/** The check-box lines of a note ("- [ ] text" and "- [x] text"). */
export function itemsOf(body: string): Item[] {
  const out: Item[] = [];
  body.split("\n").forEach((l, line) => {
    const m = /^\s*- \[( |x|X)\] (.*)$/.exec(l);
    if (m) out.push({ line, done: m[1] !== " ", text: (m[2] ?? "").trimEnd() });
  });
  return out;
}

const two = (n: number): string => String(n).padStart(2, "0");

/** Unix seconds as the person's clock reads them. */
function clock(at: number): string {
  const d = new Date(at * 1000);
  return `${two(d.getHours())}:${two(d.getMinutes())}`;
}

type Open = { kind: "note"; id: string } | { kind: "backup"; id: string; title: string; text: string } | null;

function Notes({ boot, app }: { boot: Boot; app: AppApi }) {
  const [rows, setRows] = useState<NoteRow[]>(boot.list.notes);
  const [recovered, setRecovered] = useState<Recovered[]>(boot.list.recovered);
  const [bannerShown, setBannerShown] = useState(boot.list.recovered.length > 0);
  const [open, setOpen] = useState<Open>(null);
  const [text, setTextState] = useState("");
  /** True while a note with checklist lines is open as its own text to change. */
  const [editing, setEditing] = useState(false);
  const [pinned, setPinned] = useState(false);
  /** Unix seconds of the last commit of the open note; null: typed since. */
  const [savedAt, setSavedAt] = useState<number | null>(null);
  const [search, setSearch] = useState("");
  const [summary, setSummary] = useState<NotesSummary | null>(null);
  const [summarising, setSummarising] = useState(false);
  // True while the one-time "send this note to the cloud?" notice is open.
  const [consent, setConsent] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [undo, setUndo] = useState<{ id: string } | null>(null);

  // What the handlers below must see now, not as of the render that made them.
  const cur = useRef({ id: null as string | null, text: "", pinned: false, dirty: false });
  const draft = useRef({ lastSent: -Infinity, timer: undefined as number | undefined, unsent: false });
  const undoTimer = useRef<number | undefined>(undefined);
  const field = useRef<HTMLTextAreaElement>(null);
  const focusField = useRef(false);
  const acts = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (focusField.current) {
      focusField.current = false;
      field.current?.focus();
    }
  });

  const setText = (t: string) => {
    cur.current.text = t;
    setTextState(t);
  };

  // ---- drafts -------------------------------------------------------------

  const sendDraft = () => {
    const d = draft.current;
    window.clearTimeout(d.timer);
    d.timer = undefined;
    d.unsent = false;
    d.lastSent = Date.now();
    const id = cur.current.id;
    if (id === null) return;
    appCall({ call: "notes_draft", args: { id, body: cur.current.text } }).catch((e: unknown) => {
      report("notes_draft", e);
      setError(words(e));
    });
  };

  const queueDraft = () => {
    const d = draft.current;
    d.unsent = true;
    const wait = d.lastSent + DRAFT_EVERY_MS - Date.now();
    if (wait <= 0) sendDraft();
    else d.timer ??= window.setTimeout(sendDraft, wait);
  };

  /** The host has the text as typed so far (before anything that needs it). */
  const flushDraft = () => {
    if (draft.current.unsent) sendDraft();
  };

  /** Commits the open note now, when something was typed. */
  const commit = async () => {
    const c = cur.current;
    if (c.id === null || !c.dirty) return;
    window.clearTimeout(draft.current.timer);
    draft.current.timer = undefined;
    draft.current.unsent = false;
    try {
      const v = (await appCall({
        call: "notes_save",
        args: { id: c.id, body: c.text, pinned: c.pinned },
      })) as NoteView;
      if (cur.current.id === v.id && cur.current.text === v.body) {
        cur.current.dirty = false;
        setSavedAt(v.updated);
      }
    } catch (e) {
      report("notes_save", e);
      setError(words(e));
    }
  };

  // ---- the list -------------------------------------------------------------

  const refresh = async (): Promise<NoteRow[]> => {
    try {
      const l = (await appCall({ call: "notes_list" })) as NotesListReply;
      setRows(l.notes);
      return l.notes;
    } catch (e) {
      report("notes_list", e);
      setError(words(e));
      return [];
    }
  };

  const show = (v: NoteView) => {
    // Another note opens as drawn; the same note (the host's answer to a tick
    // or a verb) stays as it was.
    if (cur.current.id !== v.id) setEditing(false);
    cur.current = { id: v.id, text: v.body, pinned: v.pinned, dirty: false };
    setOpen({ kind: "note", id: v.id });
    setTextState(v.body);
    setPinned(v.pinned);
    setSavedAt(v.updated);
    setSummary(null);
    setError(null);
    app.saveState(JSON.stringify({ id: v.id }));
  };

  const choose = async (id: string) => {
    flushDraft();
    await commit();
    try {
      show((await appCall({ call: "notes_get", args: { id } })) as NoteView);
    } catch (e) {
      setError(words(e));
      void refresh();
    }
  };

  const chooseBackup = async (r: Recovered) => {
    flushDraft();
    await commit();
    try {
      const v = (await appCall({ call: "notes_get", args: { id: r.id } })) as NoteView;
      cur.current = { id: null, text: "", pinned: false, dirty: false };
      setOpen({ kind: "backup", id: r.id, title: r.earlier_title, text: v.backup ?? "" });
      setSummary(null);
      setError(null);
    } catch (e) {
      setError(words(e));
    }
  };

  const clear = () => {
    cur.current = { id: null, text: "", pinned: false, dirty: false };
    setOpen(null);
    setTextState("");
    setSummary(null);
  };

  const newNote = async () => {
    flushDraft();
    await commit();
    try {
      const v = (await appCall({ call: "notes_new" })) as NoteView;
      focusField.current = true;
      show(v);
      await refresh();
    } catch (e) {
      setError(words(e));
    }
  };

  /** Moves the open note to the trash and offers Undo for a while: its id,
   * or why not. */
  const trashOpen = async (): Promise<{ id: string } | { error: string }> => {
    const id = cur.current.id;
    if (id === null) return { error: NO_NOTE };
    flushDraft();
    try {
      await appCall({ call: "notes_delete", args: { id } });
    } catch (e) {
      setError(words(e));
      return { error: words(e) };
    }
    clear();
    window.clearTimeout(undoTimer.current);
    setUndo({ id });
    undoTimer.current = window.setTimeout(() => setUndo(null), UNDO_MS);
    const left = await refresh();
    if (left[0]) await choose(left[0].id);
    return { id };
  };

  const deleteNote = async () => {
    await trashOpen();
  };

  const undoDelete = async () => {
    if (!undo) return;
    window.clearTimeout(undoTimer.current);
    const id = undo.id;
    setUndo(null);
    try {
      await appCall({ call: "notes_restore", args: { id } });
      await refresh();
      await choose(id);
    } catch (e) {
      setError(words(e));
    }
  };

  const togglePin = async () => {
    const c = cur.current;
    if (c.id === null) return;
    flushDraft();
    const next = !c.pinned;
    try {
      const v = (await appCall({ call: "notes_save", args: { id: c.id, body: c.text, pinned: next } })) as NoteView;
      c.pinned = v.pinned;
      c.dirty = false;
      setPinned(v.pinned);
      setSavedAt(v.updated);
      await refresh();
    } catch (e) {
      setError(words(e));
    }
  };

  const toggleItem = async (line: number) => {
    const id = cur.current.id;
    if (id === null) return;
    flushDraft();
    try {
      const v = (await appCall({ call: "notes_toggle_item", args: { id, line } })) as NoteView;
      if (cur.current.id !== id) return;
      cur.current.dirty = false;
      setText(v.body);
      setSavedAt(v.updated);
    } catch (e) {
      setError(words(e));
    }
  };

  const summarise = async () => {
    const id = cur.current.id;
    if (id === null || summarising) return;
    flushDraft();
    setSummarising(true);
    setSummary(null);
    try {
      const s = (await appCall({ call: "notes_summarise", args: { id } })) as NotesSummary;
      if (s.kind === "needs_consent") {
        // Nothing was sent. Ask first; the answer is saved in Settings > AI.
        if (cur.current.id === id) setConsent(true);
      } else if (cur.current.id === id) {
        setSummary(s);
      }
    } catch (e) {
      if (cur.current.id === id) setSummary({ kind: "down", message: words(e) });
    } finally {
      setSummarising(false);
    }
  };

  const answerConsent = async (choice: "allow" | "never") => {
    setConsent(false);
    try {
      await appCall({ call: "notes_cloud_choice", args: { choice } });
    } catch (e) {
      setSummary({ kind: "down", message: words(e) });
      return;
    }
    // "Never" still summarises, on this device; "Allow" sends the note.
    void summarise();
  };

  const onType = (value: string, el: HTMLTextAreaElement) => {
    if (tooLong(value)) {
      el.value = cur.current.text;
      setError(TOO_LONG);
      return;
    }
    setError(null);
    cur.current.dirty = true;
    setText(value);
    setSavedAt(null);
    queueDraft();
  };

  // ---- the agent's verbs (PAP) ---------------------------------------------------

  const [tokens] = useState(() => new UndoTokens<Change>("notes"));

  /**
   * Sets note `id`'s text to what `make` makes of it and saves it. The open
   * note is changed where the student sees it, at once, with whatever they
   * typed and haven't saved yet, so what they type next goes on top; any
   * other note is read from the host first.
   */
  const rewrite = async (id: string, make: (body: string) => string | { refused: string }): Promise<VerbResult> => {
    if (cur.current.id !== id) {
      // A note in the trash is never written into (a save would bring it back).
      const listed = await refresh();
      if (!listed.some((n) => n.id === id)) return refused("That note is in the trash or gone, so I left it.");
      try {
        const v = (await appCall({ call: "notes_get", args: { id } })) as NoteView;
        const body = make(v.body);
        if (typeof body !== "string") return refused(body.refused);
        if (tooLong(body)) return refused(TOO_LONG);
        // The student may have opened it meanwhile: then it is changed there.
        if (cur.current.id === id) return rewrite(id, make);
        await appCall({ call: "notes_save", args: { id, body, pinned: v.pinned } });
        void refresh();
        return done();
      } catch (e) {
        return failed(words(e));
      }
    }
    flushDraft();
    const c = cur.current;
    const before = c.text;
    const wasDirty = c.dirty;
    const body = make(before);
    if (typeof body !== "string") return refused(body.refused);
    if (tooLong(body)) return refused(TOO_LONG);
    c.dirty = true;
    setText(body);
    setSavedAt(null);
    try {
      const v = (await appCall({ call: "notes_save", args: { id, body, pinned: c.pinned } })) as NoteView;
      if (cur.current.id === v.id && cur.current.text === v.body) {
        cur.current.dirty = false;
        setSavedAt(v.updated);
      }
      void refresh();
      return done();
    } catch (e) {
      // Not saved: the text goes back, unless the student has typed since.
      if (cur.current.id === id && cur.current.text === body) {
        cur.current.dirty = wasDirty;
        setText(before);
      }
      return failed(words(e));
    }
  };

  /** `notes.new`: an empty note, shown (as New note, but the field takes no focus). */
  const newVerb = async (): Promise<VerbResult> => {
    flushDraft();
    await commit();
    try {
      const v = (await appCall({ call: "notes_new" })) as NoteView;
      show(v);
      await refresh();
      return done(tokens.issue({ kind: "new", id: v.id }));
    } catch (e) {
      setError(words(e));
      return failed(words(e));
    }
  };

  /** `notes.set_title` and `notes.append`: a change to the open note's text. */
  const editVerb = async (edit: (body: string, id: string) => { change: Change; body: string } | { refused: string }): Promise<VerbResult> => {
    const id = cur.current.id;
    if (id === null) return refused(NO_NOTE);
    let change: Change | null = null;
    const r = await rewrite(id, (body) => {
      const e = edit(body, id);
      if ("refused" in e) return e;
      change = e.change;
      return e.body;
    });
    return r.status === "done" && change ? done(tokens.issue(change)) : r;
  };

  const setTitleVerb = (title: string): Promise<VerbResult> => {
    const why = titleProblem(title);
    if (why) return Promise.resolve(refused(why));
    return editVerb((body, id) => {
      const { was, now } = retitle(body, title.trim());
      return { change: { kind: "head", id, was, now }, body: now + body.slice(was.length) };
    });
  };

  const appendVerb = (raw: string): Promise<VerbResult> => {
    const text = raw.replace(/\r\n?/g, "\n");
    if (text.trim() === "") return Promise.resolve(refused("There is no text to add."));
    return editVerb((body, id) => {
      const added = appendTo(body, text);
      return { change: { kind: "tail", id, added }, body: body + added };
    });
  };

  /** `notes.delete`: the open note goes to Notes' trash (Undo puts it back). */
  const deleteVerb = async (): Promise<VerbResult> => {
    if (cur.current.id === null) return refused(NO_NOTE);
    // What the student typed goes with it, so putting it back loses nothing.
    flushDraft();
    await commit();
    const r = await trashOpen();
    return "id" in r ? done(tokens.issue({ kind: "delete", id: r.id })) : r.error === NO_NOTE ? refused(NO_NOTE) : failed(r.error);
  };

  /** `notes.undo`: takes back the change `token` names, if it is still there. */
  const undoVerb = async (token: string): Promise<VerbResult> => {
    const c = tokens.take(token);
    if (!c) return refused("That change can't be undone here any more.");
    if (c.kind === "delete") {
      try {
        await appCall({ call: "notes_restore", args: { id: c.id } });
      } catch (e) {
        return refused(`I couldn't put that note back: ${words(e)}`);
      }
      setUndo((u) => (u?.id === c.id ? null : u));
      await refresh();
      if (cur.current.id === null) await choose(c.id);
      return done();
    }
    if (c.kind === "new") {
      let body: string;
      try {
        body = cur.current.id === c.id ? cur.current.text : ((await appCall({ call: "notes_get", args: { id: c.id } })) as NoteView).body;
      } catch (e) {
        return refused(words(e));
      }
      if (body.trim() !== "") return refused("That note has been written in since, so I left it.");
      try {
        await appCall({ call: "notes_delete", args: { id: c.id } });
      } catch (e) {
        tokens.keep(token, c);
        return failed(words(e));
      }
      if (cur.current.id === c.id) {
        clear();
        const left = await refresh();
        if (left[0]) await choose(left[0].id);
      } else {
        await refresh();
      }
      return done();
    }
    const r = await rewrite(c.id, (body) => takeBack(c, body) ?? { refused: "That part of the note changed since, so I left it." });
    if (r.status === "failed") tokens.keep(token, c);
    return r;
  };

  const verbs = useRef({ newVerb, setTitleVerb, appendVerb, deleteVerb, undoVerb });
  verbs.current = { newVerb, setTitleVerb, appendVerb, deleteVerb, undoVerb };

  useEffect(() => {
    startPap();
    const off = [
      registerVerb({ id: "notes.new", label: "New note", params: [], risk: "change", undo: "app" }, () => verbs.current.newVerb()),
      registerVerb(
        { id: "notes.set_title", label: "Set the note's title", params: [{ name: "title", kind: "string" }], risk: "change", undo: "app" },
        (p) => verbs.current.setTitleVerb(p.title as string),
      ),
      registerVerb(
        { id: "notes.append", label: "Add to the note", params: [{ name: "text", kind: "string" }], risk: "change", undo: "app" },
        (p) => verbs.current.appendVerb(p.text as string),
      ),
      registerVerb({ id: "notes.delete", label: "Delete note", params: [], risk: "delete", undo: "app" }, () => verbs.current.deleteVerb()),
      registerUndoVerb("notes", "Undo in Notes", (token) => verbs.current.undoVerb(token)),
    ];
    return () => off.forEach((f) => f());
    // Once: the verbs read the latest state through refs.
  }, []);

  // ---- the host's events, keys and first note ---------------------------------

  useEffect(
    () =>
      onHostEvent((e) => {
        const ev = e as NotesEvent;
        if (ev.event !== "saved") return;
        // Saved is what was sent: text typed since is not.
        if (cur.current.id === ev.data.id && !draft.current.unsent) {
          cur.current.dirty = false;
          setSavedAt(ev.data.at);
          void refresh();
        }
      }),
    [],
  );

  // The menu bar's items: the buttons' own actions, and the editor's edit
  // commands (as the keys give them) on the note's text.
  const onMenu = (item: string) => {
    const editor = (command: "undo" | "cut" | "copy" | "paste") => {
      const el = field.current;
      if (!el) {
        // The note is shown as drawn: open its text first, then the command.
        if (open?.kind === "note") setEditing(true);
        return;
      }
      el.focus();
      document.execCommand(command);
    };
    // What the buttons are drawn for: a note open for writing (not an
    // earlier version, read only).
    const writing = open?.kind === "note";
    if (item !== "file.new_note" && !writing) return;
    switch (item) {
      case "file.new_note":
        void newNote();
        break;
      case "file.delete_note":
        void deleteNote();
        break;
      case "edit.undo":
        editor("undo");
        break;
      case "edit.cut":
        editor("cut");
        break;
      case "edit.copy":
        editor("copy");
        break;
      case "edit.paste":
        editor("paste");
        break;
      case "note.pin":
        void togglePin();
        break;
      case "note.summarise":
        // The same press as the Summarise button: the only way the note's
        // text goes anywhere, and only because it was asked for.
        void summarise();
        break;
    }
  };
  const menuRef = useRef(onMenu);
  menuRef.current = onMenu;
  useEffect(() => onAppMenu((item) => menuRef.current(item)), []);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (!ev.ctrlKey || ev.altKey || ev.shiftKey) return;
      if (ev.key === "n") {
        ev.preventDefault();
        void newNote();
      } else if (ev.key === "f") {
        ev.preventDefault();
        document.getElementById("notes-search")?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    // What recovery kept is shown first; else where the person was; else the top.
    const first = boot.list.recovered[0]?.id ?? boot.restoredId ?? boot.list.notes[0]?.id;
    if (first && boot.list.notes.some((n) => n.id === first)) void choose(first);
    return () => {
      window.clearTimeout(draft.current.timer);
      window.clearTimeout(undoTimer.current);
    };
  }, []);

  // ---- drawing ------------------------------------------------------------------

  const q = search.trim().toLowerCase();
  const shown = rows
    .map((r) => (open?.kind === "note" && r.id === open.id ? { ...r, title: titleOf(text), pinned } : r))
    .filter((r) => q === "" || r.title.toLowerCase().includes(q));
  // "Edit text" puts the person in the note's text at once.
  useEffect(() => {
    if (editing) field.current?.focus();
  }, [editing]);

  const items = open?.kind === "note" ? itemsOf(text) : [];
  // As drawn: a note with checklist lines is shown as a page with ticks, not
  // as its text, until "Edit text".
  const drawn = items.length > 0 && !editing;
  const backups = recovered.filter((r) => r.has_backup);
  const kept = backups[0];

  return (
    <main class="notes">
      <aside class="rail" aria-label="Your notes">
        <div class="rail-head">
          <h1>Notes</h1>
          <button type="button" class="primary" data-pap-key="notes.new" onClick={() => void newNote()}>
            New note
          </button>
        </div>
        <input
          id="notes-search"
          class="search"
          type="search"
          aria-label="Search notes"
          data-pap-key="notes.search"
          placeholder="Search titles"
          autocomplete="off"
          value={search}
          onInput={(e) => setSearch(e.currentTarget.value)}
        />
        <ul class="list" aria-label="Notes">
          {shown.map((r) => (
            <li key={r.id}>
              <button
                type="button"
                class="row"
                data-title={r.title}
                data-pap-key={`notes.item.${r.id}`}
                aria-current={open?.kind === "note" && open.id === r.id ? "true" : undefined}
                onClick={() => void choose(r.id)}
              >
                <span class="row-title" dir="auto">
                  {r.title === "" ? "Empty note" : r.title}
                </span>
                <span class="row-meta">
                  {r.pinned ? (
                    <>
                      <span class="pin" aria-hidden="true">
                        ●
                      </span>
                      <span class="sr">Pinned</span>
                    </>
                  ) : null}
                  <span data-time>{near(r.updated)}</span>
                </span>
              </button>
            </li>
          ))}
          {q === "" &&
            backups.map((r) => (
              <li key={`b-${r.id}`}>
                <button
                  type="button"
                  class="row backup"
                  data-pap-key={`notes.backup.${r.id}`}
                  aria-current={open?.kind === "backup" && open.id === r.id ? "true" : undefined}
                  onClick={() => void chooseBackup(r)}
                >
                  <span class="row-title" dir="auto">
                    {`${r.earlier_title === "" ? "Empty note" : r.earlier_title} (before recovery)`}
                  </span>
                  <span class="row-meta">Read only</span>
                </button>
              </li>
            ))}
        </ul>
        {shown.length === 0 && q !== "" ? <p class="none">No notes match.</p> : null}
        {rows.length === 0 && q === "" ? <p class="none">No notes yet.</p> : null}
      </aside>

      <section class="editor" aria-label="Editor">
        {bannerShown && recovered.length > 0 ? (
          <div class="banner">
            <span id="rec-label" class="sr">
              Recovery
            </span>
            <p id="rec-text" role="status" aria-labelledby="rec-label rec-text">
              {kept
                ? `I kept your unsaved text. The earlier version is in ${kept.earlier_title === "" ? "Empty note" : kept.earlier_title} (before recovery).`
                : "I kept your unsaved text."}
            </p>
            <button type="button" class="quiet" data-pap-key="notes.dismiss" onClick={() => setBannerShown(false)}>
              Dismiss
            </button>
          </div>
        ) : null}

        {open === null ? (
          <p class="empty">Choose a note, or start a new one.</p>
        ) : open.kind === "backup" ? (
          <>
            <textarea
              class="body"
              aria-label="Earlier version, read only"
              readOnly
              value={open.text}
              dir="auto"
            />
            <p class="foot" data-part="footer">
              The text before the recovery. It can't be changed here.
            </p>
          </>
        ) : (
          <>
            <div class="note-page">
              <div class="acts" ref={acts}>
                {editing ? (
                  <button
                    type="button"
                    class="quiet"
                    data-pap-key="notes.edit"
                    onClick={() => {
                      flushDraft();
                      void commit();
                      setEditing(false);
                      // Done goes away: the keyboard stays beside where it was.
                      acts.current?.querySelector<HTMLElement>(".icon-tool")?.focus();
                    }}
                  >
                    Done
                  </button>
                ) : null}
                <MoreMenu
                  id="note-actions"
                  label="Note actions"
                  papKey="notes.menu"
                  busy={summarising}
                  items={[
                    ...(drawn ? [{ label: "Edit text", papKey: "notes.edit", onSelect: () => setEditing(true) }] : []),
                    { label: pinned ? "Unpin note" : "Pin note", papKey: "notes.pin", onSelect: () => void togglePin() },
                    { label: "Summarise", papKey: "notes.summarise", onSelect: () => void summarise() },
                    { label: "Delete note", papKey: "notes.delete", separatorBefore: true, onSelect: () => void deleteNote() },
                  ]}
                />
              </div>
              <div class="note">
                {consent ? (
                  // Whether a note may go to the cloud is the student's answer
                  // alone: the agent may read the question, never answer it.
                  <section
                    class="summary consent"
                    role="alertdialog"
                    aria-labelledby="consent-title"
                    aria-describedby="consent-text"
                    data-pap-key="notes.consent"
                    data-pap-see-only=""
                  >
                    <p id="consent-title">
                      <strong>Send this note to the cloud?</strong>
                    </p>
                    <p id="consent-text">
                      To summarise a note in the cloud, the text of the note is sent over the internet to OpenRouter, which passes it
                      to the AI company that runs the model (set in Settings {"›"} AI), chosen so that it does not keep or train on it.
                      Nothing is sent until you choose. You can change this any time in Settings {"›"} AI.
                    </p>
                    <div class="bar">
                      <button type="button" class="quiet" onClick={() => void answerConsent("allow")}>
                        Allow
                      </button>
                      <button type="button" class="quiet" onClick={() => void answerConsent("never")}>
                        Never send notes
                      </button>
                      <button type="button" class="quiet" onClick={() => setConsent(false)}>
                        Not now
                      </button>
                    </div>
                  </section>
                ) : null}
                {drawn ? (
                  <div class="sheet" role="region" aria-label="Note" data-pap-key="notes.sheet">
                    {linesOf(text).map((l) =>
                      l.kind === "title" ? (
                        <h2 key={l.line} class="sheet-title" dir="auto">
                          {l.text}
                        </h2>
                      ) : l.kind === "text" ? (
                        <p key={l.line} class="sheet-text" dir="auto">
                          {l.text}
                        </p>
                      ) : (
                        <label key={l.line} class={l.done ? "tick done" : "tick"}>
                          <input type="checkbox" checked={l.done} data-pap-key={`notes.check.${l.line}`} onChange={() => void toggleItem(l.line)} />
                          <span class="box" aria-hidden="true">
                            <svg viewBox="0 0 16 16" width="11" height="11" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
                              <path d="M3.5 8.5l3 3 6-7" />
                            </svg>
                          </span>
                          <span dir="auto">{l.text}</span>
                        </label>
                      ),
                    )}
                  </div>
                ) : (
                  <textarea
                    ref={field}
                    class="body"
                    aria-label="Note"
                    data-pap-key="notes.body"
                    spellcheck={false}
                    value={text}
                    dir="auto"
                    onInput={(e) => onType(e.currentTarget.value, e.currentTarget)}
                    onBlur={() => {
                      flushDraft();
                      void commit();
                    }}
                  />
                )}
              </div>
            </div>
            {summarising ? (
              <p class="foot" role="status">
                Summarising…
              </p>
            ) : null}
            {summary !== null && summary.kind !== "needs_consent" ? (
              // Named by its own words (aria-labelledby), so a screen reader and
              // the rig's AT-SPI tree read the summary, not only "Summary".
              <section class="summary" aria-labelledby="sum-label sum-tag sum-text" aria-live="polite">
                <span id="sum-label" class="sr">
                  Summary
                </span>
                {summary.kind === "done" && summary.place ? (
                  <span id="sum-tag" class={`where ${summary.place}`}>
                    {summary.place === "cloud" ? "Sent to the cloud" : WHERE_TAG[summary.place]}
                  </span>
                ) : null}
                <p id="sum-text" dir="auto">
                  {summary.message}
                </p>
              </section>
            ) : null}
            {/* Named by its own words too (a plain aria-label would hide them from the AT-SPI tree). */}
            <span id="foot-label" class="sr">
              Save state
            </span>
            <p id="foot-text" class="foot" role="status" aria-labelledby="foot-label foot-text" data-part="footer">
              {savedAt === null ? (
                "Not saved yet"
              ) : (
                <>
                  Saved on this device · <span data-time>{clock(savedAt)}</span>
                </>
              )}
            </p>
          </>
        )}
        {error !== null ? (
          <p class="error" role="alert">
            {error}
          </p>
        ) : null}
      </section>

      {undo !== null ? (
        <div class="toast" role="status" aria-label="Deleted">
          <span>Note deleted</span>
          <button type="button" class="quiet" data-pap-key="notes.undo_delete" onClick={() => void undoDelete()}>
            Undo
          </button>
        </div>
      ) : null}
    </main>
  );
}

interface Boot {
  list: NotesListReply;
  restoredId: string | null;
}

/** Waits for the list (and what start-up recovery kept), then draws Notes. */
function Start({ app }: { app: AppApi }) {
  const [boot, setBoot] = useState<Boot | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  // How many asks failed: a new one is announced again, even with the same words.
  const [failures, setFailures] = useState(0);
  const [retrying, setRetrying] = useState(false);
  useEffect(() => {
    appCall({ call: "notes_list" }).then(
      (l) => {
        let restoredId: string | null = null;
        try {
          const s = JSON.parse(app.restored ?? "null") as { id?: unknown } | null;
          restoredId = typeof s?.id === "string" ? s.id : null;
        } catch {
          restoredId = null;
        }
        setProblem(null);
        setRetrying(false);
        setBoot({ list: l as NotesListReply, restoredId });
      },
      (e: unknown) => {
        report("notes_list", e);
        setProblem(words(e));
        setFailures((n) => n + 1);
        setRetrying(false);
      },
    );
  }, [tries]);
  if (boot) return <Notes boot={boot} app={app} />;
  if (problem === null) return null;
  return (
    <div class="list-failed">
      <p key={failures} role="alert">
        Your notes can't be shown right now. {problem}
      </p>
      <button
        type="button"
        class="quiet"
        aria-disabled={retrying ? "true" : undefined}
        onClick={() => {
          if (retrying) return;
          setRetrying(true);
          setTries((n) => n + 1);
        }}
      >
        {retrying ? "Trying again…" : "Try again"}
      </button>
    </div>
  );
}

startApp((app) => <Start app={app} />, { look: "light" });
