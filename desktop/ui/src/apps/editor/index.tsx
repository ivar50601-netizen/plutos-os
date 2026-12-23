// The text editor: one window, one text. The host holds the file; this page never names a path.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { type AppApi, startApp } from "@plutos/app";
import { appCall, onAppMenu, onHostEvent } from "@plutos/app/appbridge";
import { Menu, type MenuItem } from "@plutos/app/components/Menu";
import { focusWhenHere } from "@plutos/app/frame/keyboard";
import type { EditorAnswer } from "../../gen/apps/EditorAnswer";
import type { EditorDisk } from "../../gen/apps/EditorDisk";
import type { EditorSaved } from "../../gen/apps/EditorSaved";
import type { EditorView } from "../../gen/apps/EditorView";
import { followContrast } from "../../lib/a11y";
import "./editor.css";
import { FindBar, type Finder, type Query } from "./find";
import { type Look, Surface } from "./surface";
import { NOT_TOLD, Sync } from "./sync";

const ZOOM_MIN = 50;
const ZOOM_MAX = 300;
const ZOOM_STEP = 10;
const NO_COPY = "I can't keep a safety copy of your unsaved text. Save it soon.";
const LOSSY = "Some characters couldn't be read and show as \u{FFFD}. I'll ask before I save over them.";
const MIXED = "The lines in this file end in different ways. Saving makes them all alike.";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

interface Kept extends Look {
  caret: number;
}

function restored(state: string | null): Kept {
  let s: Partial<Record<keyof Kept, unknown>> = {};
  try {
    s = (JSON.parse(state ?? "null") ?? {}) as typeof s;
  } catch {
    // The usual look.
  }
  const zoom = typeof s.zoom === "number" ? s.zoom : 100;
  return {
    zoom: Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, zoom)),
    wrap: s.wrap !== false,
    numbers: s.numbers !== false,
    caret: typeof s.caret === "number" ? s.caret : 0,
  };
}

interface Choice {
  label: string;
  value: string;
}

interface Question {
  title: string;
  body: string;
  /** The last one is the main one. */
  choices: Choice[];
}

interface Notice {
  key: string;
  text: string;
  bad?: boolean;
  actions?: { label: string; act(): void }[];
}

/** A character that shows as nothing is named by its number. */
const named = (ch: string): string =>
  /[\p{C}\p{Z}\p{M}]/u.test(ch) ? `The character U+${(ch.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}` : `"${ch}"`;

type Asks = Exclude<EditorSaved, { kind: "saved" } | { kind: "cancelled" }>;

function questionFor(r: Asks, name: string): Question {
  const elsewhere = { label: "Save as…", value: "copy" };
  switch (r.kind) {
    case "encoding":
      return {
        title: "Keep this file's encoding?",
        body: `This file is in ${r.encoding}, an older way to store text. Programs that expect it need it kept. UTF-8 can store every character.`,
        choices: [
          { label: "Change to UTF-8", value: "utf8" },
          { label: `Keep ${r.encoding}`, value: "keep_encoding" },
        ],
      };
    case "character":
      return {
        title: `This can't be saved as ${r.encoding}`,
        body: `${named(r.ch)} on line ${r.line} can't be stored in ${r.encoding}. UTF-8 can store every character.`,
        choices: [{ label: "Save as UTF-8", value: "utf8" }],
      };
    case "lossy":
      return {
        title: "Some characters would be lost",
        body: `Some of "${name}" couldn't be read and shows as \u{FFFD}. Saving would lose those characters for good.`,
        choices: [
          { label: "Save anyway", value: "lose_bytes" },
          { label: "Save a copy", value: "copy" },
        ],
      };
    case "changed":
      return {
        title: "This file was changed by another program",
        body: `Saving would replace what is in "${name}" now with your text.`,
        choices: [{ label: "Replace it", value: "replace" }, elsewhere],
      };
    case "gone":
      return {
        title: "This file isn't there any more",
        body: `"${name}" was moved or deleted. You can save it again in the same place.`,
        choices: [elsewhere, { label: "Save it again", value: "replace" }],
      };
    case "read_only":
      return {
        title: "You can't change this file",
        body: `"${name}" can only be read. You can save your text as another file.`,
        choices: [elsewhere],
      };
  }
}

function Sheet({ question, onAnswer }: { question: Question; onAnswer(value: string | null): void }) {
  const main = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => main.current?.focus(), [question]);
  return (
    <div class="sheet-backdrop">
      <div
        class="sheet"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="sheet-title"
        aria-describedby="sheet-body"
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onAnswer(null);
          } else if (e.key === "Tab") {
            e.preventDefault();
            const buttons = [...e.currentTarget.querySelectorAll("button")];
            const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
            buttons[(at + (e.shiftKey ? -1 : 1) + buttons.length) % buttons.length]?.focus();
          }
        }}
      >
        <h2 id="sheet-title" dir="auto">
          {question.title}
        </h2>
        <p id="sheet-body" dir="auto">
          {question.body}
        </p>
        <div class="actions">
          <button type="button" class="quiet" onClick={() => onAnswer(null)}>
            Cancel
          </button>
          {question.choices.map((c, i) => {
            const last = i === question.choices.length - 1;
            return (
              <button key={c.value} type="button" ref={last ? main : undefined} class={last ? "primary" : "quiet"} onClick={() => onAnswer(c.value)}>
                {c.label}
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}

/** What a key does; the names are the menu bar's. */
function itemFor(e: KeyboardEvent): string | null {
  const key = e.key.toLowerCase();
  if (key === "f3") return e.shiftKey ? "find.previous" : "find.next";
  if (e.altKey && !e.ctrlKey && key === "z") return "view.wrap";
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
  if (key === "s") return e.shiftKey ? "file.save_as" : "file.save";
  if (key === "g") return e.shiftKey ? "find.previous" : "find.next";
  if (key === "+" || key === "=") return "view.zoom_in";
  if (key === "-" || key === "_") return "view.zoom_out";
  const plain: Record<string, string> = {
    n: "file.new_window",
    o: "file.open",
    w: "file.close",
    f: "edit.find",
    h: "edit.replace",
    0: "view.zoom_reset",
  };
  return e.shiftKey ? null : (plain[key] ?? null);
}

interface EditorProps {
  app: AppApi;
  view: EditorView;
  /** The look and the caret, kept for the next text and the next start. */
  kept: { current: Kept };
  /** The host asked for the window to close before the text was here. */
  closing: { current: boolean };
  onView(view: EditorView): void;
}

function Editor({ app, view, kept, closing, onView }: EditorProps) {
  const first = useRef(kept.current).current;
  const [file, setFile] = useState(view.file);
  const [unsaved, setUnsaved] = useState(view.unsaved);
  const [look, setLook] = useState<Look>({ zoom: first.zoom, wrap: first.wrap, numbers: first.numbers });
  const [notices, setNotices] = useState<Notice[]>([]);
  const [question, setQuestion] = useState<Question | null>(null);
  const [saving, setSaving] = useState(false);
  const [finding, setFinding] = useState<"find" | "replace" | null>(null);
  const [menu, setMenu] = useState(false);
  const [, moved] = useState({});
  const [tools, setTools] = useState<{ surface: Surface; sync: Sync } | null>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const sheetOf = useRef<HTMLDivElement>(null);
  const gutter = useRef<HTMLDivElement>(null);
  const text = useRef<HTMLDivElement>(null);
  const ruler = useRef<HTMLDivElement>(null);
  const more = useRef<HTMLButtonElement>(null);
  const finder = useRef<Finder | null>(null);
  const answer = useRef<((value: string | null) => void) | null>(null);
  const busy = useRef(false);
  const settling = useRef<Promise<unknown>>(Promise.resolve());
  const last = useRef<Query>({ needle: "", with: "", match_case: false, whole_word: false });

  const drop = (key: string): void => setNotices((all) => all.filter((n) => n.key !== key));
  const say = (notice: Notice): void => setNotices((all) => [...all.filter((n) => n.key !== notice.key), notice]);
  const fail = (e: unknown): void => say({ key: "error", text: words(e), bad: true });

  const now = useRef({ file, unsaved, look });
  now.current.file = file;
  now.current.look = look;
  const mark = (is: boolean): void => {
    now.current.unsaved = is;
    setUnsaved(is);
  };

  useLayoutEffect(() => {
    const surface = new Surface(
      scroll.current as HTMLElement,
      sheetOf.current as HTMLElement,
      gutter.current as HTMLElement,
      text.current as HTMLElement,
      ruler.current as HTMLElement,
      view.text,
      look,
      {
        changed(change) {
          drop("refused");
          sync.push(change);
          finder.current?.changed();
        },
        moved: () => moved({}),
        refused: (why) => say({ key: "refused", text: why, bad: true }),
      },
    );
    const sync = new Sync(
      view.text.length,
      () => surface.text(),
      (is) => {
        drop("sync");
        mark(is);
      },
      () => {
        mark(true);
        say({ key: "sync", text: NOT_TOLD, bad: true });
      },
    );
    if (!view.kept) surface.select(Math.min(first.caret, view.text.length));
    setTools({ surface, sync });
    setLook(surface.look);
    focusWhenHere(surface);
    if (view.kept) {
      const back = { label: "Go back to the saved file", act: () => void settle(false, { surface, sync }) };
      say({ key: "kept", text: "I kept your unsaved text from last time.", actions: view.file.saved ? [back] : [] });
    }
    if (view.file.lossy) say({ key: "lossy", text: LOSSY });
    if (view.file.mixed) say({ key: "mixed", text: MIXED });
    return () => surface.stop();
  }, []);

  // The text can't take the keyboard until the question is off the page.
  useLayoutEffect(() => {
    if (!question) tools?.surface.focus();
  }, [question]);

  useEffect(() => {
    app.setTitle([...`${file.name}${unsaved ? " (not saved)" : ""}`].slice(0, 120).join(""));
  }, [file.name, unsaved]);

  const keep = (l: Look = now.current.look): void => {
    kept.current = { ...l, caret: tools?.surface.sel.focus ?? 0 };
    app.saveState(JSON.stringify(kept.current));
  };
  const show = (change: Partial<Look>): void => {
    if (!tools) return;
    const fine = tools.surface.setLook({ ...look, ...change });
    if (fine) drop("tall");
    else say({ key: "tall", text: "This text is too long to show any larger." });
    setLook(tools.surface.look);
    keep(tools.surface.look);
  };
  const zoom = (z: number): void => show({ zoom: Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z)) });

  const ask = async (q: Question): Promise<string | null> => {
    setQuestion(q);
    const value = await new Promise<string | null>((done) => (answer.current = done));
    answer.current = null;
    setQuestion(null);
    return value;
  };

  const conflict = (): void =>
    say({
      key: "disk",
      text: "Another program changed this file, and you have changes that aren't saved.",
      actions: [
        { label: "Use the file as it is now", act: () => void settle(false) },
        { label: "Keep my text", act: () => void settle(true) },
      ],
    });

  /** Goes on with the file as it is now, or with the text here (`mine`). */
  const settle = (mine: boolean, t = tools): Promise<"done" | "typed" | "failed"> => {
    const done = settling.current.then(() => settleNow(mine, t));
    settling.current = done;
    return done;
  };
  const settleNow = async (mine: boolean, t: typeof tools): Promise<"done" | "typed" | "failed"> => {
    if (!t || busy.current) return "failed";
    try {
      await t.sync.idle();
      const { rev } = t.surface;
      const v = (await appCall({ call: "editor_settle", args: { mine } })) as EditorView | null;
      // Typed meanwhile: the host still has the text here, and asks before it saves over the file.
      if (v && rev !== t.surface.rev) return "typed";
      for (const key of ["disk", "kept", "error"]) drop(key);
      if (!v) {
        mark(true);
        return "done";
      }
      const taken = appCall({ call: "editor_take" });
      t.surface.swap(v.text);
      t.sync.reset(v.text.length);
      setFile(v.file);
      mark(v.unsaved);
      finder.current?.changed();
      await taken.catch((e: unknown) => {
        t.sync.anew();
        throw e;
      });
      return "done";
    } catch (e) {
      fail(e);
      return "failed";
    }
  };

  const save = async (copy: boolean): Promise<boolean> => {
    if (!tools || busy.current) return false;
    busy.current = true;
    setSaving(true);
    const answers: EditorAnswer[] = [];
    try {
      await settling.current;
      for (;;) {
        await tools.sync.idle();
        tools.surface.seal();
        const r = (await appCall({ call: "editor_save", args: { copy, answers } })) as EditorSaved;
        if (r.kind === "cancelled") return false;
        if (r.kind === "saved") {
          setFile(r.file);
          mark(r.unsaved);
          setNotices((all) => all.filter((n) => n.key === "draft"));
          return true;
        }
        const value = await ask(questionFor(r, now.current.file.name));
        if (value === null) return false;
        if (value === "copy") copy = true;
        else answers.push(value as EditorAnswer);
      }
    } catch (e) {
      fail(e);
      return false;
    } finally {
      busy.current = false;
      setSaving(false);
    }
  };

  const close = async (): Promise<void> => {
    // The host hears any call as "the page is there" and waits for the answer.
    appCall({ call: "editor_check" }).catch(() => undefined);
    if (answer.current || busy.current) return;
    const value = await ask({
      title: "Save your changes?",
      body: `"${now.current.file.name}" has changes that aren't saved yet.`,
      choices: [
        { label: "Don't save", value: "discard" },
        { label: "Save", value: "save" },
      ],
    });
    if (value === "discard") appCall({ call: "editor_discard" }).catch(fail);
    else if (value === "save" && (await save(false))) app.close();
  };

  const check = async (): Promise<void> => {
    if (!tools || !now.current.file.saved || answer.current || busy.current) return;
    try {
      const disk = (await appCall({ call: "editor_check" })) as EditorDisk;
      if (disk === "same" || answer.current || busy.current) return;
      if (disk === "gone") {
        mark(true);
        say({ key: "disk", text: "This file isn't there any more. Your text stays here until you save it again." });
        return;
      }
      await tools.sync.idle();
      if (!now.current.unsaved) {
        const how = await settle(false);
        if (how === "done") say({ key: "disk", text: "Another program changed this file. This is how it is now." });
        else if (how === "typed") conflict();
        return;
      }
      conflict();
    } catch (e) {
      fail(e);
    }
  };

  const open = async (): Promise<void> => {
    try {
      await tools?.sync.idle();
      const v = (await appCall({ call: "editor_pick" })) as EditorView | null;
      if (v) onView(v);
    } catch (e) {
      fail(e);
    }
  };

  /** Undo, cut and so on, in the box with the keyboard or in the text. */
  const edit = (what: string): void => {
    const box = document.activeElement instanceof HTMLInputElement;
    if (!tools) return;
    if (!box) {
      tools.surface.focus();
      if (what === "undo") return tools.surface.undo();
      if (what === "redo") return tools.surface.redo();
      if (what === "select_all") return tools.surface.selectAll();
    }
    const done = document.execCommand(what === "select_all" ? "selectAll" : what);
    const key = { cut: "X", copy: "C", paste: "V" }[what];
    if (!done && key) say({ key: "error", text: `Press Ctrl+${key} to ${what}.` });
  };

  const find = (how: "find" | "replace"): void => {
    setFinding(how);
    finder.current?.focus();
  };

  const run = (item: string): void => {
    if (answer.current) return;
    setMenu(false);
    const what = item.startsWith("edit.") ? item.slice(5) : "";
    if (item === "file.new_window") appCall({ call: "editor_new" }).catch(fail);
    else if (item === "file.open") void open();
    else if (item === "file.save") void save(false);
    else if (item === "file.save_as") void save(true);
    else if (item === "file.close") void (tools?.sync.idle() ?? Promise.resolve()).then(() => app.close(), fail);
    else if (what === "find" || what === "replace") find(what);
    else if (["undo", "redo", "cut", "copy", "paste", "select_all"].includes(what)) edit(what);
    else if (item === "find.next" || item === "find.previous") {
      if (finder.current) finder.current.step(item === "find.next" ? 1 : -1);
      else find("find");
    } else if (item === "view.zoom_in") zoom(look.zoom + ZOOM_STEP);
    else if (item === "view.zoom_out") zoom(look.zoom - ZOOM_STEP);
    else if (item === "view.zoom_reset") zoom(100);
    else if (item === "view.wrap") show({ wrap: !look.wrap });
    else if (item === "view.numbers") show({ numbers: !look.numbers });
  };

  const latest = useRef({ run, close, check, keep });
  latest.current = { run, close, check, keep };
  useEffect(() => {
    const stops = [
      onAppMenu((item) => latest.current.run(item)),
      onHostEvent((e) => {
        const ev = e as { event?: unknown; data?: { ok?: unknown } } | null;
        if (ev?.event === "close_requested") {
          closing.current = false;
          void latest.current.close();
        } else if (ev?.event === "editor_draft" && ev.data?.ok === true) drop("draft");
        else if (ev?.event === "editor_draft") say({ key: "draft", text: NO_COPY, bad: true });
      }),
    ];
    const stopped = new AbortController();
    const { signal } = stopped;
    window.addEventListener(
      "keydown",
      (e) => {
        const item = e.isComposing ? null : itemFor(e);
        if (!item) return;
        e.preventDefault();
        latest.current.run(item);
      },
      { signal },
    );
    window.addEventListener("focus", () => void latest.current.check(), { signal });
    window.addEventListener("blur", () => latest.current.keep(), { signal });
    return () => {
      stopped.abort();
      for (const stop of stops) stop();
    };
  }, []);

  useEffect(() => {
    if (!tools || !closing.current) return;
    closing.current = false;
    void close();
  }, [tools]);

  useEffect(() => {
    if (!menu) return;
    const away = (e: PointerEvent): void => {
      if (!(e.target as Element).closest(".menu-wrap")) setMenu(false);
    };
    window.addEventListener("pointerdown", away);
    return () => window.removeEventListener("pointerdown", away);
  }, [menu]);

  const items: MenuItem[] = [
    { label: "New", hint: "Ctrl+N", keys: "Control+N", onSelect: () => run("file.new_window") },
    { label: "Save as…", hint: "Ctrl+Shift+S", keys: "Control+Shift+S", onSelect: () => run("file.save_as") },
    { label: "Find and replace", hint: "Ctrl+H", keys: "Control+H", onSelect: () => run("edit.replace") },
    {
      label: look.wrap ? "Turn word wrap off" : "Turn word wrap on",
      hint: "Alt+Z",
      keys: "Alt+Z",
      separatorBefore: true,
      onSelect: () => run("view.wrap"),
    },
    { label: look.numbers ? "Hide line numbers" : "Show line numbers", onSelect: () => run("view.numbers") },
    { label: "Zoom in", hint: "Ctrl++", keys: "Control++", separatorBefore: true, onSelect: () => run("view.zoom_in") },
    { label: "Zoom out", hint: "Ctrl+-", keys: "Control+-", onSelect: () => run("view.zoom_out") },
    { label: "Normal size", hint: "Ctrl+0", keys: "Control+0", onSelect: () => run("view.zoom_reset") },
  ];
  const at = tools?.surface.where();
  const state = saving ? "Saving…" : unsaved ? "Not saved yet" : file.saved ? "Saved" : "";
  const empty = tools?.surface.length === 0;

  return (
    <main class="editor">
      <div class="all" inert={question !== null}>
        <div class="filebar" role="toolbar" aria-label="File">
          <h1 class="doc-name" dir="auto" title={file.name}>
            {file.name}
          </h1>
          <span class="spacer" />
          <button type="button" class="quiet" aria-keyshortcuts="Control+O" title="Open (Ctrl+O)" onClick={() => run("file.open")}>
            Open
          </button>
          <button type="button" class="quiet" aria-keyshortcuts="Control+F" title="Find (Ctrl+F)" onClick={() => run("edit.find")}>
            Find
          </button>
          <button type="button" class="primary" aria-keyshortcuts="Control+S" title="Save (Ctrl+S)" onClick={() => run("file.save")}>
            Save
          </button>
          <div class="menu-wrap">
            <button
              type="button"
              class="quiet more"
              ref={more}
              aria-label="More"
              title="More"
              aria-haspopup="menu"
              aria-expanded={menu}
              aria-controls={menu ? "editor-more" : undefined}
              onClick={() => setMenu(!menu)}
            >
              <svg width="18" height="18" viewBox="0 0 18 18" fill="currentColor" aria-hidden="true">
                <circle cx="4" cy="9" r="1.5" />
                <circle cx="9" cy="9" r="1.5" />
                <circle cx="14" cy="9" r="1.5" />
              </svg>
            </button>
            {menu && (
              <Menu
                id="editor-more"
                label="More"
                items={items.map((it) => ({
                  ...it,
                  onSelect() {
                    tools?.surface.focus();
                    it.onSelect();
                  },
                }))}
                start="first"
                onClose={() => {
                  setMenu(false);
                  more.current?.focus();
                }}
              />
            )}
          </div>
        </div>
        {finding && tools && (
          <FindBar
            surface={tools.surface}
            sync={tools.sync}
            replacing={finding === "replace"}
            last={last}
            finder={finder}
            onReplacing={(on) => setFinding(on ? "replace" : "find")}
            onReplaced={() => mark(true)}
            onClose={() => {
              setFinding(null);
              tools.surface.focus();
            }}
          />
        )}
        {notices.map((n) => (
          <div key={n.key} class={n.bad ? "banner bad" : "banner"} role={n.bad ? "alert" : "status"}>
            <p>{n.text}</p>
            {n.actions?.map((a) => (
              <button
                key={a.label}
                type="button"
                class="quiet"
                onClick={() => {
                  tools?.surface.focus();
                  a.act();
                }}
              >
                {a.label}
              </button>
            ))}
            {!(n.key === "disk" && n.actions) && (
              <button
                type="button"
                class="quiet"
                onClick={() => {
                  drop(n.key);
                  tools?.surface.focus();
                }}
              >
                OK
              </button>
            )}
          </div>
        ))}
        <div class="desk">
          <div class="scroll" ref={scroll}>
            <div class="page" ref={sheetOf}>
              <div class="ruler-box" aria-hidden="true">
                <div class="ruler" ref={ruler} />
              </div>
              <div class="gutter" aria-hidden="true" ref={gutter} />
              <div
                class="text"
                ref={text}
                contentEditable="plaintext-only"
                role="textbox"
                aria-multiline="true"
                aria-label="Text"
                aria-describedby="editor-keys"
                aria-placeholder={empty ? "Type here" : undefined}
                data-empty={empty ? "" : undefined}
                spellcheck={false}
              />
            </div>
          </div>
        </div>
        <p id="editor-keys" hidden>
          Tab types a tab. To leave the text, press Escape, then Tab.
        </p>
        <footer class="footer">
          <span class="state" role="status">
            {state}
          </span>
          <span class="spacer" />
          {at && (
            <span class="where">
              Line {at.line.toLocaleString("en")}, column {at.column.toLocaleString("en")}
            </span>
          )}
          {look.zoom !== 100 && <span>{look.zoom}%</span>}
          {file.lines !== "unix" && <span>{file.lines === "windows" ? "Windows" : "Old Mac"} line ends</span>}
          <span>{file.encoding}</span>
        </footer>
      </div>
      {question && <Sheet question={question} onAnswer={(value) => answer.current?.(value)} />}
    </main>
  );
}

function Problem({ text, onOpen, onNew }: { text: string; onOpen(): void; onNew(): void }) {
  return (
    <main class="editor">
      <div class="problem">
        <p role="alert">{text}</p>
        <div class="actions">
          <button type="button" class="quiet" onClick={onNew}>
            Start a new text
          </button>
          <button type="button" class="primary" onClick={onOpen}>
            Open another file
          </button>
        </div>
      </div>
    </main>
  );
}

function App({ app }: { app: AppApi }) {
  const [shown, setShown] = useState<{ view: EditorView; n: number } | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const kept = useRef(restored(app.restored));
  const show = (view: EditorView): void => {
    if (shown) kept.current.caret = 0;
    setProblem(view.problem);
    setShown((old) => ({ view, n: (old?.n ?? 0) + 1 }));
  };
  const load = (): void => {
    appCall({ call: "editor_open" }).then(
      (r) => show(r as EditorView),
      (e: unknown) => setProblem(words(e)),
    );
  };
  const closing = useRef(false);
  useEffect(() => {
    load();
    return onHostEvent((e) => {
      if ((e as { event?: unknown } | null)?.event === "close_requested") closing.current = true;
    });
  }, []);
  const pick = (): void => {
    appCall({ call: "editor_pick" }).then(
      (r) => r && show(r as EditorView),
      (e: unknown) => setProblem(words(e)),
    );
  };

  if (problem !== null) return <Problem text={problem} onOpen={pick} onNew={() => (shown ? setProblem(null) : load())} />;
  if (!shown) return <main class="editor" aria-busy="true" />;
  return <Editor key={shown.n} app={app} view={shown.view} kept={kept} closing={closing} onView={show} />;
}

const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: unknown; data?: { high?: unknown } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});
startApp((app) => <App app={app} />, { look: "light" });
