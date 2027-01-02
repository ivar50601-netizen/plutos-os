// Docs (board: "Docs: write and rewrite with AI"). A ProseMirror editor whose
// schema maps one-to-one onto Pikko's document format (schema.ts), the toolbar
// the three editors share (office/EditorBar.tsx) with Docs' own tools in it
// (Toolbar.tsx), and an assistant panel (AskPanel.tsx).
//
// The page holds the text and nothing else. Files are host tokens: the open
// dialog, Save As and the launch arguments hand the page a token or a name,
// never a path. A document body comes from the host as a script at
// `pikko://app/docs/body/<token>` (the page may not fetch). Saving sends the
// document up in chunks of at most 48 KB (upload.ts); the host checks it and
// writes the file. Every 5 seconds, when something changed, the same chunks
// go to this window's draft slot, so a crash loses at most 5 seconds; a
// document too large for the draft journal says "Autosave is off for this
// large document." instead of being cut. Word and other Office files are not
// imported: the host answers with the OnlyOffice hand-off, and the page shows
// its words. Everything the host or the assistant says is shown as text.
import { closeHistory } from "prosemirror-history";
import { Fragment, Slice } from "prosemirror-model";
import { EditorState } from "prosemirror-state";
import { EditorView } from "prosemirror-view";
import "prosemirror-view/style/prosemirror.css";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import type { Where } from "../../gen/Where";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { registerUndoVerb, registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import type { OfficeTemplate } from "../../gen/apps/OfficeTemplate";
import { type AppApi, startApp } from "@plutos/app";
import { focusWhenHere } from "@plutos/app/frame/keyboard";
import { EditorBar, focusBar } from "../office/EditorBar";
import { useOnlyOffice } from "../office/OnlyOffice";
import { documentsChanged, done, failed, Loads, refused, startPap, useSettle } from "@plutos/app/frame/pap";
import { word } from "../office/words";
import { AskPanel, type AskResult, type MakeState, type Range, type Source } from "./AskPanel";
import { plugins } from "./commands";
import "./docs.css";
import { DocVerbs, STYLES, type Style } from "./pap";
import { type Document, fromInternal, knownAssets, schema, toInternal } from "./schema";
import { docMore, DocStrip, DocTools } from "./Toolbar";
import { byteLength, CHOOSE_FIRST, MAX_DRAFT_BYTES, uploadText } from "./upload";

/** How often a changed document is kept in the draft slot. */
export const AUTOSAVE_MS = 5000;
/** The most selected text a rewrite may be asked for, in bytes (the host's limit). */
export const MAX_SELECTION_BYTES = 20 * 1024;

export const AUTOSAVE_OFF = "Autosave is off for this large document.";
/** The host's words for a picture whose document was replaced. */
const NOT_ITS_PICTURE = "Another document is open here now, so the picture wasn't added.";
const LOST_TO_RELOAD = "Something else changed this file, so its new version is open. What you typed just now wasn't kept.";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function report(what: string, e: unknown): void {
  console.log(`docs: ${what} failed: ${words(e)}`);
}

interface OpenReply {
  /** Names the document the host now holds; every call that writes one says which it is for. */
  doc?: number;
  /** The file this window's own text is in, for a page that started again. */
  token?: string;
  body_url?: string;
  name?: string;
  saved?: boolean;
  handoff?: string;
  message?: string;
  /** Said once on opening: a Word file's read-only reason, or what stays in it untouched. */
  notice?: string;
  /** `docs_look`'s answer: `off` (agent mode is off), `same`, `reloaded` (this is then an open's reply), `ask` or `gone`. */
  state?: "off" | "same" | "reloaded" | "ask" | "gone" | "kept";
}

/** How often a visible window compares its file with the disk. */
export const LOOK_MS = 2000;
/** What a save says (its start) when the file changed from outside and was not answered. */
export const CHANGED_OUTSIDE = "changed_outside";

declare global {
  interface Window {
    __pikkoDocsBody?: unknown;
  }
}

/** Reads a body the host serves as a script (the page's policy forbids fetch). */
function loadBody(url: string): Promise<Document> {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    const done = () => {
      script.remove();
      delete window.__pikkoDocsBody;
    };
    script.onload = () => {
      const body = window.__pikkoDocsBody as Document | undefined;
      done();
      if (body && Array.isArray(body.blocks)) resolve(body);
      else reject(new Error("That document couldn't be read."));
    };
    script.onerror = () => {
      done();
      reject(new Error("That document isn't available any more."));
    };
    script.src = url;
    document.head.appendChild(script);
  });
}

type Choice = "save" | "discard" | "cancel";

const two = (n: number): string => String(n).padStart(2, "0");
const clock = (d: Date): string => `${two(d.getHours())}:${two(d.getMinutes())}`;

function Docs({ app }: { app: AppApi }) {
  const host = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  /** Drawn again with every editor transaction: the tools show what is at the cursor. */
  const [, setRev] = useState(0);
  const [name, setName] = useState("Untitled");
  const [dirty, setDirty] = useState(false);
  const [hasFile, setHasFile] = useState(false);
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null);
  const [panel, setPanel] = useState(false);
  const [ask, setAsk] = useState<AskResult>({ kind: "idle" });
  const [make, setMake] = useState<MakeState>({ kind: "idle" });
  const [sources, setSources] = useState<Source[]>([]);
  const [recover, setRecover] = useState<string | null>(null);
  /** The kept text is this window's own, which it started again with and couldn't show. */
  const [ownKept, setOwnKept] = useState(false);
  const [confirm, setConfirm] = useState<((c: Choice) => void) | null>(null);
  const [autosaveOff, setAutosaveOff] = useState(false);
  const [draftAt, setDraftAt] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Saving, exporting or a file operation: busy for the agent too.
  useSettle(busy);
  const [started, setStarted] = useState(false);
  /** The file changed from outside while this window holds unsaved edits (`ask`), or is gone. */
  const [outside, setOutside] = useState<"ask" | "gone" | null>(null);
  /** Why no document is shown: the one the host opened couldn't be. */
  const [none, setNone] = useState<string | null>(null);
  /** Another document is being opened: the one still shown can't be changed. */
  const [opening, setOpening] = useState(false);

  // What handlers must see now, not as of the render that made them.
  // `doc` names the document shown, `held` the last one the host said it holds,
  // `opening` counts the documents being opened, and `leaving` is the text the
  // person said not to save.
  const cur = useRef({ doc: 0, held: 0, opening: 0, leaving: null as unknown, focus: false, none: false, dirty: false, changed: false, hasFile: false, saving: false, drafting: false, name: "Untitled", goneSaid: false, shown: 0 });
  /** The token of the file shown, when it was opened by one (the agent's
   * snapshot names it); a new or saved-as document has none. */
  const fileToken = useRef<string | null>(null);
  const setFileToken = (t: string | null) => {
    if (fileToken.current === t) return;
    fileToken.current = t;
    documentsChanged();
  };
  const verbs = useRef(new DocVerbs(() => (cur.current.none ? null : viewRef.current))).current;

  // ---- the editor -------------------------------------------------------------

  const markChanged = () => {
    cur.current.dirty = true;
    cur.current.changed = true;
    setDirty(true);
    setDraftAt(null);
  };

  const showEditorState = (state: EditorState) => viewRef.current?.updateState(state);

  const freshState = (doc: ReturnType<typeof fromInternal>): EditorState => {
    // The editor always has a line to type in, even for a document with no blocks.
    const withLine = doc.childCount > 0 ? doc : schema.nodes.doc!.create(doc.attrs, [schema.nodes.paragraph!.create()]);
    return EditorState.create({ doc: withLine, plugins: plugins(focusBar) });
  };

  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const view = new EditorView(el, {
      state: freshState(schema.nodes.doc!.create(null, [schema.nodes.paragraph!.create()])),
      attributes: { role: "textbox", "aria-multiline": "true", "aria-label": "Document", spellcheck: "false" },
      dispatchTransaction(tr) {
        // Another document is taking this one's place: a change would go with it.
        if (tr.docChanged && cur.current.opening > 0) return;
        const next = view.state.apply(tr);
        view.updateState(next);
        verbs.mapped(tr);
        if (tr.docChanged) markChanged();
        setRev((r) => r + 1);
      },
    });
    viewRef.current = view;
    setRev((r) => r + 1);
    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // The editor is made once.
  }, []);

  /** The files being opened here; the agent's verbs wait for them. */
  const loads = useRef(new Loads(() => cur.current.shown)).current;
  /** Asks the host for another document with `body` and shows it (see `show`). */
  const load = (body: Parameters<typeof appCall>[0]): Promise<boolean> =>
    loads.run(() => locked(async () => show((await appCall(body)) as OpenReply)));

  /** Runs `open` with the document shown locked: it goes once another is open,
   * so what was typed meanwhile would be lost. It can be changed again if it stays. */
  const locked = async <T,>(open: () => Promise<T>): Promise<T> => {
    const { shown } = cur.current;
    const count = (n: number) => {
      cur.current.opening += n;
      setOpening(cur.current.opening > 0);
      viewRef.current?.setProps({ editable: () => cur.current.opening === 0 });
    };
    count(1);
    try {
      return await open();
    } finally {
      count(-1);
      if (cur.current.shown === shown) stay();
      if (cur.current.focus && cur.current.opening === 0) {
        cur.current.focus = false;
        focusWhenHere(viewRef.current);
      }
    }
  };

  /** Shows a document the host opened or made; false when it was a hand-off or could not be read. */
  const show = async (r: OpenReply): Promise<boolean> => {
    if (r.handoff) {
      setNotice({ text: r.message ?? "Docs can't open that kind of file.", bad: false });
      return false;
    }
    if (!r.body_url) return false;
    // What is still on screen is not the host's any more.
    const doc = r.doc ?? 0;
    cur.current.held = Math.max(cur.current.held, doc);
    try {
      const body = await loadBody(r.body_url);
      // One opened after it is on its way, or shown already.
      if (doc < cur.current.held) return false;
      for (const b of body.blocks) if (b.type === "image") knownAssets.add(b.asset);
      showEditorState(freshState(fromInternal(body)));
      verbs.reset();
      cur.current.shown++;
      cur.current.doc = doc;
      cur.current.none = false;
      setNone(null);
      cur.current.dirty = false;
      cur.current.changed = false;
      cur.current.hasFile = r.saved === true;
      cur.current.name = r.name ?? "Untitled";
      setDirty(false);
      setHasFile(r.saved === true);
      setName(cur.current.name);
      // A page that started again: not always the file its window was started for.
      if (r.token) setFileToken(r.token);
      setAutosaveOff(false);
      setDraftAt(null);
      setNotice(r.notice ? { text: r.notice, bad: false } : null);
      setOutside(null);
      setAsk({ kind: "idle" });
      cur.current.focus = true;
      return true;
    } catch (e) {
      report("show", e);
      if (doc >= cur.current.held) showNone(words(e));
      return false;
    }
  };

  /** The host holds a document that can't be shown. The last one goes from the
   * screen too: its window's file is another's now, so it could never be saved. */
  const showNone = (why: string) => {
    showEditorState(freshState(schema.nodes.doc!.create(null, [schema.nodes.paragraph!.create()])));
    verbs.reset();
    Object.assign(cur.current, { doc: 0, none: true, shown: cur.current.shown + 1, dirty: false, changed: false, hasFile: false, name: "No document" });
    setNone(why);
    setFileToken(null);
    setDirty(false);
    setHasFile(false);
    setName(cur.current.name);
    setAutosaveOff(false);
    setDraftAt(null);
    setNotice(null);
    setOutside(null);
    setAsk({ kind: "idle" });
  };

  // ---- unsaved changes ----------------------------------------------------------

  const askUnsaved = () => new Promise<Choice>((resolve) => setConfirm(() => resolve));

  /** True when it is fine to leave this document: nothing unsaved, or saved, or
   * discarded on purpose (and not changed since). */
  const guard = async (): Promise<boolean> => {
    if (!cur.current.dirty || (cur.current.leaving !== null && cur.current.leaving === viewRef.current?.state.doc)) return true;
    const choice = await askUnsaved();
    setConfirm(null);
    if (choice === "cancel") return false;
    // Changed again while it was saved: asked again.
    if (choice === "save") return (await save(false)) && guard();
    cur.current.leaving = viewRef.current?.state.doc ?? null;
    cur.current.changed = false;
    try {
      await appCall({ call: "docs_draft_clear", args: { doc: cur.current.doc } });
    } catch (e) {
      report("docs_draft_clear", e);
    }
    return guard();
  };

  /** The document isn't left after all: its unsaved text is kept again, and asked about. */
  const stay = () => {
    cur.current.leaving = null;
    if (cur.current.dirty) cur.current.changed = true;
  };

  // ---- save, open, new ----------------------------------------------------------

  /** Saves the document; `asNew` always asks where. Resolves true when it is on disk. */
  const save = async (asNew: boolean): Promise<boolean> => {
    const view = viewRef.current;
    if (!view || cur.current.saving || cur.current.none) return false;
    cur.current.saving = true;
    setBusy(true);
    try {
      if (asNew || !cur.current.hasFile) {
        const r = (await appCall({ call: "docs_save_as", args: { doc: cur.current.doc } })) as { cancelled?: boolean };
        if (r.cancelled) return false;
        // Another file now, whose token this page was never given.
        setFileToken(null);
      }
      const sent = view.state.doc;
      const { shown, doc } = cur.current;
      const text = JSON.stringify(toInternal(sent));
      const r = (await uploadText(doc, text, (upload) => appCall({ call: "docs_save_end", args: { doc, upload } }))) as { name: string };
      // Another document is shown by now: the name and file are the last one's.
      if (cur.current.shown !== shown) return true;
      cur.current.hasFile = true;
      cur.current.name = r.name.replace(/\.pikkodoc$/i, "");
      setHasFile(true);
      setName(cur.current.name);
      // Typed while the save ran: still unsaved.
      if (view.state.doc === sent) {
        cur.current.dirty = false;
        cur.current.changed = false;
        setDirty(false);
      }
      setNotice({ text: "Saved.", bad: false });
      return true;
    } catch (e) {
      report("save", e);
      // The host no longer knows its file: the next save asks where.
      if (words(e) === CHOOSE_FIRST) {
        cur.current.hasFile = false;
        setHasFile(false);
      }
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
      if (await load({ call: "docs_open", args: { token } })) setFileToken(token);
    } catch (e) {
      report("docs_open", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const openDialog = async () => {
    if (!(await guard())) return;
    try {
      const r = (await appCall({ call: "docs_pick_open" })) as { token?: string; cancelled?: boolean };
      // Typed while the dialog was open: asked about too.
      if (r.token && (await guard())) await openToken(r.token);
      else stay();
    } catch (e) {
      stay();
      setNotice({ text: words(e), bad: true });
    }
  };

  const newDoc = async () => {
    if (!(await guard())) return;
    try {
      if (await load({ call: "docs_new" })) setFileToken(null);
    } catch (e) {
      report("docs_new", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const closeWindow = async () => {
    if (await guard()) app.close();
  };

  const exportAs = async (format: "docx" | "pdf") => {
    const { doc } = cur.current;
    // The copy is made from the saved file, so save first.
    if (cur.current.dirty || !cur.current.hasFile) {
      if (!(await save(false))) return;
    }
    setBusy(true);
    try {
      const r = (await appCall({ call: "docs_export", args: { doc, format } })) as { name: string };
      setNotice({ text: `Made ${r.name} next to your document.`, bad: false });
    } catch (e) {
      report("docs_export", e);
      setNotice({ text: words(e), bad: true });
    } finally {
      setBusy(false);
    }
  };

  /** `doc.export_pdf`: as Export PDF, but never asks where to save (an
   * unsaved new document is refused) and says how it went. */
  const exportPdf = async (): Promise<VerbResult> => {
    // Without its token Plutos can't keep a copy of the file to undo with.
    if (!cur.current.hasFile || fileToken.current === null) {
      return refused("I can only export a document that was opened from a file, so it can be undone. Export it with the Export PDF button.");
    }
    const { doc } = cur.current;
    if (cur.current.dirty && !(await save(false))) return failed("The document couldn't be saved, so it wasn't exported.");
    setBusy(true);
    try {
      const r = (await appCall({ call: "docs_export", args: { doc, format: "pdf" } })) as { name: string };
      setNotice({ text: `Made ${r.name} next to your document.`, bad: false });
      return done();
    } catch (e) {
      report("docs_export", e);
      setNotice({ text: words(e), bad: true });
      return failed(words(e));
    } finally {
      setBusy(false);
    }
  };
  const latest = useRef({ exportPdf });
  latest.current = { exportPdf };

  // ---- the agent's verbs (PAP) ------------------------------------------------------
  useEffect(() => {
    startPap(() => (fileToken.current ? [fileToken.current] : []));
    const off = [
      registerVerb(
        { id: "doc.export_pdf", label: word("verbDocExportPdf"), params: [], risk: "change", undo: "files" },
        () => loads.verb(() => latest.current.exportPdf()),
      ),
      registerVerb(
        { id: "doc.insert_text", label: word("verbDocInsertText"), params: [{ name: "text", kind: "string" }], risk: "change", undo: "app" },
        (p) => loads.verb(() => verbs.insertText(p.text as string)),
      ),
      registerVerb(
        {
          id: "doc.set_style",
          label: word("verbDocSetStyle"),
          params: [{ name: "style", kind: "one_of", choices: [...STYLES] }],
          risk: "change",
          undo: "app",
        },
        (p) => loads.verb(() => verbs.setStyle(p.style as Style)),
      ),
      registerUndoVerb("doc", word("verbUndo"), (token) => loads.verb(() => verbs.undo(token))),
    ];
    return () => off.forEach((f) => f());
    // Once: the verbs read the latest state through refs.
  }, []);

  const addImage = async () => {
    const view = viewRef.current;
    if (!view) return;
    const { doc } = cur.current;
    try {
      const r = (await appCall({ call: "docs_add_image", args: { doc } })) as { asset?: string; cancelled?: boolean };
      if (!r.asset) return;
      if (cur.current.doc !== doc || cur.current.opening > 0) {
        setNotice({ text: NOT_ITS_PICTURE, bad: true });
        return;
      }
      knownAssets.add(r.asset);
      const image = schema.nodes.image!.create({ asset: r.asset, alt: "", widthPct: 100 });
      view.dispatch(view.state.tr.replaceSelectionWith(image).scrollIntoView());
      view.focus();
    } catch (e) {
      report("docs_add_image", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  // ---- autosave -----------------------------------------------------------------

  useEffect(() => {
    const timer = window.setInterval(() => {
      const view = viewRef.current;
      const c = cur.current;
      if (!view || !c.changed || c.drafting || c.saving) return;
      const text = JSON.stringify(toInternal(view.state.doc));
      if (byteLength(text) > MAX_DRAFT_BYTES) {
        setAutosaveOff(true);
        return;
      }
      setAutosaveOff(false);
      c.changed = false;
      c.drafting = true;
      const { doc } = c;
      uploadText(doc, text, (upload) => appCall({ call: "docs_draft_end", args: { doc, upload } }))
        .then(() => {
          if (c.doc === doc) setDraftAt(clock(new Date()));
        })
        .catch((e: unknown) => {
          report("docs_draft_end", e);
          // Another document is shown by now: nothing in it was changed.
          if (c.doc !== doc) return;
          c.changed = true;
          if (words(e) === AUTOSAVE_OFF) setAutosaveOff(true);
        })
        .finally(() => {
          c.drafting = false;
        });
    }, AUTOSAVE_MS);
    return () => window.clearInterval(timer);
  }, []);

  // ---- the file changing underneath this window ------------------------------------
  // On every focus and every 2 seconds while visible the host compares the file with what this
  // window last read or saved. Nothing unsaved: it reloads, with a quiet note. Unsaved edits:
  // the person chooses. With agent mode off the host says `off` and this stops asking.

  useEffect(() => {
    let off = false;
    let looking = false;
    const look = async () => {
      if (off || looking || document.hidden || cur.current.saving) return;
      looking = true;
      try {
        const r = await loads.run(async () => {
          const said = (await appCall({ call: "docs_look", args: { unsaved: cur.current.dirty } })) as OpenReply;
          if (said.state === "reloaded") {
            // Typed in the moment it took: the file's newer version is open by now.
            const late = cur.current.dirty;
            await locked(() => show(said));
            if (late) setNotice({ text: LOST_TO_RELOAD, bad: true });
          }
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
        report("docs_look", e);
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
    // The editor is made once; `show` and `cur` are read when they run.
  }, []);

  const keepMine = async () => {
    try {
      await appCall({ call: "docs_keep_mine", args: { doc: cur.current.doc } });
      setOutside(null);
      setNotice({ text: "Kept your version. Saving will replace the other one.", bad: false });
    } catch (e) {
      report("docs_keep_mine", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const takeTheirs = async () => {
    try {
      await load({ call: "docs_take_theirs" });
      setNotice({ text: "Opened the other version. Your unsaved changes were not kept.", bad: false });
    } catch (e) {
      report("docs_take_theirs", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  // ---- the assistant -------------------------------------------------------------

  const selectedText = (): { range: Range; text: string } | null => {
    const view = viewRef.current;
    if (!view) return null;
    const { from, to, empty } = view.state.selection;
    if (empty) return null;
    const text = view.state.doc.textBetween(from, to, "\n");
    return text.trim() === "" ? null : { range: { from, to, text }, text };
  };

  const askAssistant = async (instruction: string) => {
    const sel = selectedText();
    if (!sel) {
      setAsk({ kind: "error", message: "Select some text in the document first." });
      return;
    }
    if (byteLength(sel.text) > MAX_SELECTION_BYTES) {
      setAsk({ kind: "error", message: "Select up to about 20 KB of text to change." });
      return;
    }
    setAsk({ kind: "working" });
    try {
      const r = (await appCall({ call: "docs_ask", args: { instruction, selection: sel.text } })) as {
        text?: string;
        refused?: string;
        where?: Where | null;
      };
      if (r.refused) setAsk({ kind: "refused", message: r.refused });
      else if (typeof r.text === "string") setAsk({ kind: "suggestion", text: r.text, where: r.where ?? null, range: sel.range });
      else setAsk({ kind: "error", message: "The assistant didn't give any text back." });
    } catch (e) {
      report("docs_ask", e);
      setAsk({ kind: "error", message: words(e) });
    }
  };

  /** Puts the suggestion in place of the text it was made for: one step in the undo history. */
  const useSuggestion = () => {
    const view = viewRef.current;
    if (!view || ask.kind !== "suggestion" || cur.current.opening > 0) return;
    const { range, text } = ask;
    const doc = view.state.doc;
    if (range.to > doc.content.size || doc.textBetween(range.from, range.to, "\n") !== range.text) {
      setAsk({ kind: "error", message: "The text changed since I looked at it. Select it again and ask once more." });
      return;
    }
    const $from = doc.resolve(range.from);
    const $to = doc.resolve(range.to);
    // Close the history event on each side, so the replacement is one step.
    view.dispatch(closeHistory(view.state.tr));
    const tr = view.state.tr;
    if ($from.sameParent($to) && $from.parent.inlineContent) {
      const flat = text.replace(/\s*\n+\s*/g, " ").trim();
      if (flat !== "") tr.replaceWith(range.from, range.to, schema.text(flat, $from.marks()));
      else tr.delete(range.from, range.to);
    } else {
      const lines = text.split(/\n+/).filter((l) => l.trim() !== "");
      const paragraphs = lines.map((l) => schema.nodes.paragraph!.create(null, schema.text(l)));
      tr.replaceRange(range.from, range.to, new Slice(Fragment.from(paragraphs), 0, 0));
    }
    view.dispatch(closeHistory(tr.scrollIntoView()));
    setAsk({ kind: "idle" });
    view.focus();
  };

  const pickSource = async () => {
    try {
      const r = (await appCall({ call: "docs_pick_source" })) as { token?: string; name?: string };
      if (r.token && r.name && !sources.some((s) => s.token === r.token)) {
        setSources((s) => [...s, { token: r.token ?? "", name: r.name ?? "" }]);
      }
    } catch (e) {
      setMake({ kind: "error", message: words(e) });
    }
  };

  /** Opens the document the assistant made, once unsaved changes are dealt with. */
  const openMade = async (token: string, where: Where | null) => {
    if (!(await guard())) {
      setMake({ kind: "idle" });
      setNotice({ text: "Your new document is saved in your Documents folder.", bad: false });
      return;
    }
    await openToken(token);
    setMake({ kind: "idle" });
    setNotice({ text: where === "cloud" ? "Made in the cloud." : where === "device" ? "Made on this device." : "Made.", bad: false });
  };

  const makeFromPrompt = async (prompt: string) => {
    setMake({ kind: "working" });
    try {
      const r = (await appCall({
        call: "docs_make_from_prompt",
        args: { prompt, sources: sources.map((s) => s.token) },
      })) as { state: string; token?: string; message?: string; where?: Where | null };
      if (r.state === "done" && r.token) await openMade(r.token, r.where ?? null);
      else setMake({ kind: "waiting", message: r.message ?? "Waiting for your OK in the dock" });
    } catch (e) {
      report("docs_make_from_prompt", e);
      setMake({ kind: "error", message: words(e) });
    }
  };

  useEffect(
    () =>
      onHostEvent((e) => {
        const ev = e as { event?: string; data?: { ok?: boolean; token?: string; message?: string; where?: Where | null } };
        if (ev.event !== "made" || !ev.data) return;
        if (ev.data.ok && ev.data.token) void openMade(ev.data.token, ev.data.where ?? null);
        else setMake({ kind: "error", message: ev.data.message ?? "Something went wrong, so nothing was made." });
      }),
    // `openMade` reads the latest state through refs and setters.
    [],
  );

  // ---- start ---------------------------------------------------------------------

  useEffect(() => {
    void (async () => {
      try {
        // Nothing typed before the first document shows would be in it, and a
        // verb waits for it.
        await loads.run(() => locked(async () => {
          // A page that started again after being hidden: this window's own
          // unsaved text is still kept, so put it back instead of starting over.
          let own = false;
          try {
            own = ((await appCall({ call: "docs_recover_find" })) as { own?: boolean }).own === true;
            if (own && (await load({ call: "docs_recover_take" }))) markChanged();
          } catch (e) {
            report("docs_resume", e);
            if (own) showNone(words(e));
          }
          // Nothing takes the place of text that is kept but couldn't be shown.
          if (!own) {
            const launch = app.launch as { open?: string[]; template?: OfficeTemplate | null } | null;
            const token = launch?.open?.[0];
            if (token) await openToken(token);
            else if (launch?.template) await load({ call: "docs_new_from_template", args: { template: launch.template } });
            else await load({ call: "docs_new" });
          }
        }));
      } catch (e) {
        setNotice({ text: words(e), bad: true });
      }
      try {
        const r = (await appCall({ call: "docs_recover_find" })) as { found?: boolean; own?: boolean; message?: string };
        const own = r.own === true && cur.current.none;
        setOwnKept(own);
        if (r.found || own) setRecover(r.message ?? "I kept your unsaved text.");
      } catch (e) {
        report("docs_recover_find", e);
      }
      setStarted(true);
    })();
    // Once, at start.
  }, []);

  const takeRecovered = async () => {
    if (!(await guard())) return;
    try {
      let lost = 0;
      let named = false;
      const shown = await loads.run(() =>
        locked(async () => {
          const r = (await appCall({ call: "docs_recover_take" })) as OpenReply & { pictures_lost?: number };
          lost = r.pictures_lost ?? 0;
          named = r.token !== undefined;
          return show(r);
        }),
      );
      if (shown) {
        // Opened as a new, unsaved document, unless it is the window's own.
        if (!named) setFileToken(null);
        markChanged();
        if (lost) setNotice({ text: "Some pictures couldn't be kept; a line of text stands in for each.", bad: false });
      }
      if (shown || !ownKept) setRecover(null);
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
  };

  const dropRecovered = async () => {
    try {
      await appCall({ call: "docs_recover_drop" });
    } catch (e) {
      report("docs_recover_drop", e);
    }
    setRecover(null);
  };

  // The question takes the keyboard when it opens.
  const asking = confirm !== null;
  useEffect(() => {
    if (asking) document.querySelector<HTMLElement>(".sheet .primary")?.focus();
  }, [asking]);

  // ---- title and shortcuts -----------------------------------------------------------

  // A title says whether anything is unsaved, and Office lets go of the kept text
  // of a tab that closes after one. While that text is on offer the tab has none.
  const offered = none !== null && ownKept && recover !== null;
  useEffect(() => {
    if (started && !offered) app.setTitle(`${name}${dirty ? " (not saved)" : ""} - Docs`.slice(0, 120));
    // `app.setTitle` is stable.
  }, [name, dirty, started, offered]);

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
        void newDoc();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
    // The handlers read the latest state through refs.
  }, []);

  // ---- the bar --------------------------------------------------------------------------
  /** A link's address is being asked for, in the row under the bar. */
  const [linking, setLinking] = useState(false);
  const onlyOffice = useOnlyOffice({
    run: (step) => appCall({ call: "docs_edit_in_only_office", args: { step } }),
    beforeOpen: async () => {
      // The copy is made from the saved file, so save first.
      if (cur.current.dirty || !cur.current.hasFile) return save(false);
      return true;
    },
    disabled: busy || none !== null,
    onNotice: (text, bad) => setNotice({ text, bad }),
    words,
  });

  // ---- drawing --------------------------------------------------------------------------

  const state = viewRef.current?.state;
  const selected = state && !state.selection.empty ? state.doc.textBetween(state.selection.from, state.selection.to, "\n").length : 0;
  const off = busy || none !== null;
  const view = none === null ? viewRef.current : null;
  const shownDoc = view?.state.doc;
  const count = useMemo(() => shownDoc?.textBetween(0, shownDoc.content.size, " ", " ").match(/\S+/g)?.length ?? 0, [shownDoc]);
  const status = opening ? "Opening…" : none !== null ? "No document is open" : dirty ? "Not saved yet" : hasFile ? "Saved" : "New document";

  return (
    <div class="docs">
      <EditorBar
        label="Document"
        name={name}
        exports={[
          { label: word("exportWord"), papKey: "export", run: () => void exportAs("docx") },
          { label: word("exportPdf"), papKey: "export.pdf", run: () => void exportAs("pdf") },
        ]}
        ask={{ on: panel, toggle: () => setPanel(!panel) }}
        more={[
          { label: "New", run: () => void newDoc() },
          { label: "Open", run: () => void openDialog() },
          ...(off ? [] : [{ label: "Save as", run: () => void save(true) }]),
          ...onlyOffice.items,
          ...(view ? docMore(view, () => setLinking(true)) : []),
          { label: "Close", separatorBefore: true, run: () => void closeWindow() },
        ]}
        onSave={() => void save(false)}
        off={off}
        onLeave={() => viewRef.current?.focus()}
      >
        {view && <DocTools view={view} onAddImage={() => void addImage()} />}
      </EditorBar>
      {onlyOffice.question}
      {view && <DocStrip view={view} linking={linking} onLinked={() => setLinking(false)} onProblem={(text) => setNotice({ text, bad: true })} />}

      {recover && (!ownKept || none !== null) && (
        <div class="banner" role="status">
          <p>{recover}</p>
          <button type="button" class="primary" onClick={() => void takeRecovered()}>
            Open it
          </button>
          {!ownKept && (
            <button type="button" class="quiet" onClick={() => void dropRecovered()}>
              Throw it away
            </button>
          )}
        </div>
      )}
      {outside === "ask" && none === null && (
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
      {outside === "gone" && none === null && (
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
        <div class="scroll">
          {none !== null && (
            <p class="none" role="alert">
              {none} Open a document, or make a new one.
            </p>
          )}
          <div class="paper" hidden={none !== null}>
            <div ref={host} />
          </div>
        </div>
        {panel && (
          <AskPanel
            selected={selected}
            result={ask}
            make={make}
            sources={sources}
            onAsk={(i) => void askAssistant(i)}
            onUse={useSuggestion}
            onDismiss={() => setAsk({ kind: "idle" })}
            onPick={() => void pickSource()}
            onUnpick={(t) => setSources((s) => s.filter((x) => x.token !== t))}
            onMake={(p) => void makeFromPrompt(p)}
            onClose={() => {
              setPanel(false);
              viewRef.current?.focus();
            }}
          />
        )}
      </div>

      <div class="edfoot">
        <div class="edfoot-status" role="status" aria-live="polite">
          <span class="state">{status}</span>
          {draftAt && dirty && <span>Autosaved at {draftAt}</span>}
          {autosaveOff && <span class="autosave-off">{AUTOSAVE_OFF}</span>}
          {notice && !notice.bad && none === null && <span>{notice.text}</span>}
        </div>
        {/* Not in the status: a screen reader would say it at every word. */}
        {view && <span class="word-count">{count === 1 ? "1 word" : `${count.toLocaleString("en")} words`}</span>}
      </div>

      {confirm && (
        <div class="sheet-backdrop">
          <div
            class="sheet"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="unsaved-title"
            aria-describedby="unsaved-body"
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                confirm("cancel");
              } else if (e.key === "Tab") {
                // Keep the keyboard inside the question.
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

startApp((app) => <Docs app={app} />, { look: "light" });
