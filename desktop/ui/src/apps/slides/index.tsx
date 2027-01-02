// Slides (board: "Slides: themes, slides from a document"). The deck is
// Pikko's own format; the page holds the editor and the show, and the host
// (pikko-office's SlidesModule) opens, validates and writes files. Files are
// host tokens, never paths. A deck goes up to be saved in chunks (the bridge
// takes 64 KB a message). Nothing leaves the device unless the person presses
// "From a document": then the host sends that one request, and a cloud one
// asks first on the dock. While presenting, the host holds notifications.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import type { Where } from "../../gen/Where";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { registerUndoVerb, registerVerb, type VerbResult } from "@plutos/app/pap/verbs";
import type { OfficeTemplate } from "../../gen/apps/OfficeTemplate";
import { type AppApi, startApp } from "@plutos/app";
import { byteLength, CHOOSE_FIRST, MAX_BODY_BYTES, MAX_DRAFT_BYTES, splitChunks } from "../docs/upload";
import { BarIcon, type BarItem, BarKey, BarLine, BarPick, EditorBar } from "../office/EditorBar";
import { useOnlyOffice } from "../office/OnlyOffice";
import { documentsChanged, done, failed, Loads, refused, startPap, UndoTokens, useSettle } from "@plutos/app/frame/pap";
import { word } from "../office/words";
import { Editor } from "./Editor";
import { Present } from "./Present";
import { Presenter } from "./Presenter";
import "./slides.css";
import { blankSlide, type Deck, type Layout, LAYOUT_LABEL, LAYOUTS, MAX_SLIDES, type Slide, THEME_LABEL, THEMES, type Theme, words } from "./types";

const MAX_UNDO = 100;
/** How often a changed deck is kept in the draft slot. */
export const AUTOSAVE_MS = 5000;
export const AUTOSAVE_OFF = "Autosave is off for this large deck.";
/** A pause this long in the typing starts another step of undo. */
const TYPING_MS = 700;
const TOO_BIG = "This deck is too big to save. The limit is 5 MB of text, so remove some slides or split it into two decks.";
/** The host's words for a picture whose deck was replaced. */
const NOT_ITS_PICTURE = "Another deck is open here now, so the picture wasn't added.";

type Notice = { text: string; bad: boolean } | null;
type Choice = "save" | "discard" | "cancel";
type Showing = null | { mode: "show" | "presenter"; index: number };

interface OpenReply {
  /** Names the deck the host now holds; every call that writes one says which it is for. */
  doc?: number;
  body_url?: string;
  name?: string;
  saved?: boolean;
  handoff?: string;
  message?: string;
}

declare global {
  interface Window {
    __pikkoSlidesBody?: unknown;
  }
}

function report(what: string, e: unknown): void {
  console.log(`slides: ${what} failed: ${words(e)}`);
}

/** Reads a body the host serves as a script (the page's policy forbids fetch). */
function loadBody(url: string): Promise<Deck> {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    const done = () => {
      script.remove();
      delete window.__pikkoSlidesBody;
    };
    script.onload = () => {
      const body = window.__pikkoSlidesBody as Deck | undefined;
      done();
      if (body && Array.isArray(body.slides) && body.slides.length > 0) resolve(body);
      else reject(new Error("That deck couldn't be read."));
    };
    script.onerror = () => {
      done();
      reject(new Error("That deck isn't available any more."));
    };
    script.src = url;
    document.head.appendChild(script);
  });
}

const two = (n: number): string => String(n).padStart(2, "0");
const clock = (d: Date): string => `${two(d.getHours())}:${two(d.getMinutes())}`;

/** Sends `text`, the deck `doc` names, up in chunks and makes the closing call `finish` with the upload's number. */
async function uploadText(doc: number, text: string, finish: (upload: number) => Promise<unknown>): Promise<unknown> {
  const total = byteLength(text);
  if (total > MAX_BODY_BYTES) throw new Error(TOO_BIG);
  const begun = (await appCall({ call: "slides_save_begin", args: { doc, total } })) as { upload: number };
  const chunks = splitChunks(text);
  for (let seq = 0; seq < chunks.length; seq++) {
    await appCall({ call: "slides_save_chunk", args: { doc, upload: begun.upload, seq, text: chunks[seq] ?? "" } });
  }
  return finish(begun.upload);
}

/** Sends the deck `doc` names up in chunks and saves it. */
async function upload(doc: number, deck: Deck): Promise<{ name?: string }> {
  return (await uploadText(doc, JSON.stringify(deck), (up) => appCall({ call: "slides_save_end", args: { doc, upload: up } }))) as { name?: string };
}

function Slides({ app }: { app: AppApi }) {
  const [deck, setDeck] = useState<Deck | null>(null);
  const [index, setIndex] = useState(0);
  const [name, setName] = useState("Untitled");
  const [dirty, setDirty] = useState(false);
  const [hasFile, setHasFile] = useState(false);
  const [notice, setNotice] = useState<Notice>(null);
  const [busy, setBusy] = useState(false);
  // Saving, exporting or a file operation: busy for the agent too.
  useSettle(busy);
  /** Another deck is on its way here: the one still shown can't be changed. */
  const [opening, setOpening] = useState(false);
  const [showing, setShowing] = useState<Showing>(null);
  const [confirm, setConfirm] = useState<((c: Choice) => void) | null>(null);
  const [make, setMake] = useState<string | null>(null);
  /** The words offering a deck an earlier run kept; null when nothing is on offer. */
  const [recover, setRecover] = useState<string | null>(null);
  const [autosaveOff, setAutosaveOff] = useState(false);
  const [draftAt, setDraftAt] = useState<string | null>(null);
  const undo = useRef<Deck[]>([]);
  const redo = useRef<Deck[]>([]);
  /** The text the last change typed in, and when: more of it is the same step. */
  const typing = useRef<{ what: string; at: number } | null>(null);
  /** Slides added for the agent, kept for `slides.undo`. */
  const tokens = useRef(new UndoTokens<Slide>("slides")).current;
  /** The token of the deck shown, when it was opened by one (the agent's
   * snapshot names it); a new or saved-as deck has none. */
  const fileToken = useRef<string | null>(null);
  const setFileToken = (t: string | null) => {
    if (fileToken.current === t) return;
    fileToken.current = t;
    documentsChanged();
  };
  // `doc` names the deck shown, `held` the last one the host said it holds,
  // `opening` counts the decks being opened, and `leaving` is the deck the
  // person said not to save.
  const cur = useRef({ doc: 0, held: 0, opening: 0, leaving: null as Deck | null, deck: null as Deck | null, index: 0, dirty: false, hasFile: false, showing: null as Showing, saving: false, shown: 0, changed: false, drafting: false });
  cur.current.deck = deck;
  cur.current.index = index;
  cur.current.dirty = dirty;
  cur.current.hasFile = hasFile;
  cur.current.showing = showing;

  /** The deck is `d` from now on (handlers see it before the next render);
   * `unsaved` says whether its file lacks it. */
  const put = (d: Deck | null, unsaved: boolean) => {
    cur.current.deck = d;
    cur.current.dirty = unsaved;
    // What is unsaved is kept in the draft slot at the next beat.
    cur.current.changed = unsaved;
    if (unsaved) setDraftAt(null);
    setDeck(d);
    setDirty(unsaved);
  };

  /** The deck isn't left after all: its unsaved changes are kept again. */
  const stay = () => {
    cur.current.leaving = null;
    if (cur.current.dirty) cur.current.changed = true;
  };

  useEffect(() => {
    app.setTitle(`${name}${dirty ? " (not saved)" : ""} - Slides`);
  }, [name, dirty]);

  const change = useCallback((next: Deck, select?: number, what?: string): boolean => {
    // Another deck is taking this one's place: a change would go with it.
    if (cur.current.opening > 0) return false;
    const before = cur.current.deck;
    const at = Date.now();
    const more = what !== undefined && typing.current?.what === what && at - typing.current.at < TYPING_MS;
    typing.current = what === undefined ? null : { what, at };
    if (before && !more) {
      undo.current.push(before);
      if (undo.current.length > MAX_UNDO) undo.current.shift();
    }
    redo.current = [];
    put(next, true);
    if (select !== undefined) setIndex(select);
    else setIndex((i) => Math.min(i, next.slides.length - 1));
    return true;
  }, []);

  const stepHistory = (from: Deck[], to: Deck[]) => {
    if (cur.current.opening > 0) return;
    const d = from.pop();
    const now = cur.current.deck;
    if (!d || !now) return;
    to.push(now);
    typing.current = null;
    put(d, true);
    // The slide it changed is the one shown.
    const at = d.slides.findIndex((s, i) => s !== now.slides[i]);
    setIndex((i) => Math.min(at < 0 ? i : at, d.slides.length - 1));
  };
  const history = (again: boolean) => (again ? stepHistory(redo.current, undo.current) : stepHistory(undo.current, redo.current));

  /** The files being opened here; the agent's verbs wait for them. */
  const loads = useRef(new Loads(() => cur.current.shown)).current;
  /** Asks the host for another deck with `body` and shows it (see `show`). */
  const load = (body: Parameters<typeof appCall>[0]): Promise<boolean> =>
    loads.run(() => locked(async () => show((await appCall(body)) as OpenReply)));

  /** Runs `open` with the deck shown locked: it goes once another is open, so
   * what was changed meanwhile would be lost. It can be changed again if it stays. */
  const locked = async <T,>(open: () => Promise<T>): Promise<T> => {
    setOpening(++cur.current.opening > 0);
    try {
      return await open();
    } finally {
      setOpening(--cur.current.opening > 0);
      stay();
    }
  };

  const show = async (r: OpenReply): Promise<boolean> => {
    if (r.handoff) {
      setNotice({ text: r.message ?? "Open that in OnlyOffice.", bad: false });
      return false;
    }
    if (!r.body_url) return false;
    // What is still on screen is not the host's any more.
    const doc = r.doc ?? 0;
    cur.current.held = Math.max(cur.current.held, doc);
    let body: Deck | null = null;
    let wrong: unknown = null;
    try {
      body = await loadBody(r.body_url);
    } catch (e) {
      wrong = e;
    }
    // One opened after it is on its way, or shown already.
    if (doc < cur.current.held) return false;
    undo.current = [];
    redo.current = [];
    typing.current = null;
    tokens.clear();
    cur.current.shown++;
    cur.current.doc = body ? doc : 0;
    put(body, false);
    if (!body) {
      // The last deck goes from the screen too: its window's file is another's
      // now, so it could never be saved.
      cur.current.hasFile = false;
      setHasFile(false);
      setName("No deck");
      setFileToken(null);
      throw wrong;
    }
    setIndex(0);
    setName(r.name ?? "Untitled");
    setHasFile(!!r.saved);
    setAutosaveOff(false);
    setDraftAt(null);
    setNotice(null);
    return true;
  };

  /** Saves the deck; Save As first when it has no file. Resolves true when it is on disk. */
  const save = async (): Promise<boolean> => {
    // One at a time: an older deck must not land on a newer one.
    if (!cur.current.deck || cur.current.saving) return false;
    cur.current.saving = true;
    setBusy(true);
    try {
      if (!cur.current.hasFile) {
        const r = (await appCall({ call: "slides_save_as", args: { doc: cur.current.doc } })) as { name?: string; cancelled?: boolean };
        if (r.cancelled) return false;
        // Another file now, whose token this page was never given.
        setFileToken(null);
      }
      // As it is now: it may have changed while the dialog was open.
      const { deck: sent, shown, doc } = cur.current;
      if (!sent) return false;
      const r = await upload(doc, sent);
      // Another deck is shown by now: the name and file are the last one's.
      if (cur.current.shown !== shown) return true;
      setName((r.name ?? name).replace(/\.pikkoslides$/, ""));
      cur.current.hasFile = true;
      setHasFile(true);
      // Changed while the save ran: still unsaved.
      if (cur.current.deck === sent) {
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
      setNotice({ text: words(e), bad: true });
      return false;
    } finally {
      cur.current.saving = false;
      setBusy(false);
    }
  };

  // The question takes the keyboard when it appears, and gives it back after.
  const questionRef = useRef<HTMLDivElement | null>(null);
  const asking = confirm !== null;
  useEffect(() => {
    if (!asking) return;
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    questionRef.current?.querySelector<HTMLElement>("button")?.focus();
    return () => {
      if (before?.isConnected) before.focus();
    };
  }, [asking]);

  /** Before anything that would replace the deck: keep, drop or cancel (not
   * asked again about a deck that wasn't changed since). */
  const guard = (): Promise<boolean> => {
    if (!cur.current.dirty || (cur.current.leaving !== null && cur.current.leaving === cur.current.deck)) return Promise.resolve(true);
    return new Promise((resolve) => {
      setConfirm(() => async (c: Choice) => {
        setConfirm(null);
        if (c === "cancel") resolve(false);
        else if (c === "discard") {
          cur.current.leaving = cur.current.deck;
          // Not kept: the person said these changes can go.
          cur.current.changed = false;
          try {
            await appCall({ call: "slides_draft_clear", args: { doc: cur.current.doc } });
          } catch (e) {
            report("slides_draft_clear", e);
          }
          resolve(true);
        }
        // Changed again while it was saved: asked again.
        else resolve((await save()) && (await guard()));
      });
    });
  };

  const openToken = async (token: string) => {
    try {
      if (await load({ call: "slides_open", args: { token } })) setFileToken(token);
    } catch (e) {
      report("slides_open", e);
      setNotice({ text: words(e), bad: true });
    }
  };

  const newDeck = async () => {
    if (!(await guard())) return;
    try {
      if (await load({ call: "slides_new" })) setFileToken(null);
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
  };

  const openDeck = async () => {
    if (!(await guard())) return;
    try {
      const r = (await appCall({ call: "slides_pick_open" })) as { token?: string; cancelled?: boolean };
      // Changed while the dialog was open: asked about too.
      if (r.token && (await guard())) await openToken(r.token);
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    } finally {
      stay();
    }
  };

  const doExport = async (format: "pptx" | "pdf") => {
    const { doc } = cur.current;
    if (!cur.current.hasFile || cur.current.dirty) {
      if (!(await save())) return;
    }
    setBusy(true);
    try {
      const r = (await appCall({ call: "slides_export", args: { doc, format } })) as { name?: string };
      setNotice({ text: `Made ${r.name ?? "a copy"} beside your deck.`, bad: false });
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    } finally {
      setBusy(false);
    }
  };

  const addPicture = async () => {
    const { doc } = cur.current;
    try {
      const r = (await appCall({ call: "slides_add_image", args: { doc } })) as { asset?: string; cancelled?: boolean };
      const d = cur.current.deck;
      if (r.asset && (cur.current.doc !== doc || cur.current.opening > 0)) {
        setNotice({ text: NOT_ITS_PICTURE, bad: true });
        return;
      }
      if (r.asset && d) {
        const slides = d.slides.map((s, i) => (i === index ? { ...s, image: r.asset ?? null } : s));
        change({ ...d, slides });
      }
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
  };

  // ---- from a document -------------------------------------------------------

  const openMade = async (token: string, place: Where | null) => {
    if (!(await guard())) {
      setMake(null);
      return;
    }
    try {
      if (await load({ call: "slides_open", args: { token } })) {
        setFileToken(token);
        setNotice({
          text: place === "cloud" ? "Made in the cloud, as you agreed." : "Made on this device. Fill in the highlighted parts.",
          bad: false,
        });
      }
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
    setMake(null);
  };

  const fromDocument = async () => {
    try {
      const picked = (await appCall({ call: "slides_pick_document" })) as { token?: string; cancelled?: boolean };
      if (!picked.token) return;
      setMake("Making your deck...");
      const r = (await appCall({ call: "slides_from_document", args: { token: picked.token } })) as {
        state: string;
        token?: string;
        message?: string;
        where?: Where | null;
      };
      if (r.state === "done" && r.token) await openMade(r.token, r.where ?? null);
      else setMake(r.message ?? "Waiting for your OK in the dock");
    } catch (e) {
      report("slides_from_document", e);
      setMake(null);
      setNotice({ text: words(e), bad: true });
    }
  };

  // ---- the agent's verbs (PAP) -----------------------------------------------

  /** `slides.add_slide`: a blank slide after the one shown, as New slide. */
  const addSlide = (): VerbResult => {
    const d = cur.current.deck;
    if (!d) return refused("The deck isn't open yet.");
    if (cur.current.showing) return refused("The deck is being presented.");
    if (d.slides.length >= MAX_SLIDES) return refused(`A deck holds at most ${MAX_SLIDES} slides.`);
    const at = Math.min(cur.current.index, d.slides.length - 1) + 1;
    const slide = blankSlide();
    const slides = [...d.slides];
    slides.splice(at, 0, slide);
    change({ ...d, slides }, at);
    return done(tokens.issue(slide));
  };

  /** `slides.undo`: takes the slide back out, while it is still the blank
   * slide that was added (an edit makes a new slide object). */
  const undoChange = (token: string): VerbResult => {
    const slide = tokens.take(token);
    if (!slide) return refused("That change can't be undone here any more.");
    const d = cur.current.deck;
    if (!d) return refused("The deck isn't open yet.");
    if (cur.current.showing) {
      tokens.keep(token, slide);
      return refused("The deck is being presented.");
    }
    const at = d.slides.indexOf(slide);
    if (at < 0 || d.slides.length <= 1) return refused("That slide changed since, so I left it.");
    const slides = d.slides.filter((s) => s !== slide);
    change({ ...d, slides }, Math.min(cur.current.index, slides.length - 1));
    return done();
  };

  /** `slides.export_pdf`: as Export PDF, but never asks where to save (an
   * unsaved new deck is refused) and says how it went. */
  const exportPdf = async (): Promise<VerbResult> => {
    // Without its token Plutos can't keep a copy of the file to undo with.
    if (!cur.current.hasFile || fileToken.current === null) {
      return refused("I can only export a deck that was opened from a file, so it can be undone. Export it with the Export PDF button.");
    }
    const { doc } = cur.current;
    if (cur.current.dirty && !(await save())) return failed("The deck couldn't be saved, so it wasn't exported.");
    setBusy(true);
    try {
      const r = (await appCall({ call: "slides_export", args: { doc, format: "pdf" } })) as { name?: string };
      setNotice({ text: `Made ${r.name ?? "a copy"} beside your deck.`, bad: false });
      return done();
    } catch (e) {
      setNotice({ text: words(e), bad: true });
      return failed(words(e));
    } finally {
      setBusy(false);
    }
  };

  const latest = useRef({ addSlide, undoChange, exportPdf });
  latest.current = { addSlide, undoChange, exportPdf };

  useEffect(() => {
    startPap(() => (fileToken.current ? [fileToken.current] : []));
    const off = [
      registerVerb({ id: "slides.add_slide", label: word("verbSlidesAddSlide"), params: [], risk: "change", undo: "app" }, () =>
        loads.verb(() => latest.current.addSlide()),
      ),
      registerVerb(
        { id: "slides.export_pdf", label: word("verbSlidesExportPdf"), params: [], risk: "change", undo: "files" },
        () => loads.verb(() => latest.current.exportPdf()),
      ),
      registerUndoVerb("slides", word("verbUndo"), (token) => loads.verb(() => latest.current.undoChange(token))),
    ];
    return () => off.forEach((f) => f());
    // Once: the verbs read the latest state through refs.
  }, []);

  // ---- presenting ------------------------------------------------------------

  const present = async (from: number) => {
    const d = cur.current.deck;
    if (!d) return;
    try {
      // The show reads the deck on screen, saved or not; the host only needs
      // to know a show has started so it can hold notifications.
      const r = (await appCall({ call: "slides_present", args: { from } })) as { mode?: "show" | "presenter" };
      setShowing({ mode: r.mode === "presenter" ? "presenter" : "show", index: from });
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
  };

  const endShow = useCallback(() => {
    setShowing(null);
    appCall({ call: "slides_end_present" }).catch((e: unknown) => report("slides_end_present", e));
  }, []);

  const goTo = useCallback((i: number) => setShowing((s) => (s ? { ...s, index: i } : s)), []);

  useEffect(
    () =>
      onHostEvent((e) => {
        const ev = e as {
          event?: string;
          data?: { ok?: boolean; token?: string; message?: string; where?: Where | null; mode?: "show" | "presenter" };
        };
        if (ev.event === "made" && ev.data) {
          if (ev.data.ok && ev.data.token) void openMade(ev.data.token, ev.data.where ?? null);
          else {
            setMake(null);
            setNotice({ text: ev.data.message ?? "Something went wrong, so nothing was made.", bad: true });
          }
        }
        // A screen was plugged in or unplugged while presenting.
        if (ev.event === "present_mode" && ev.data?.mode) {
          const mode = ev.data.mode;
          setShowing((s) => (s ? { ...s, mode } : s));
        }
      }),
    [],
  );

  // A show never outlives its page: the shell's hold on notifications ends with it.
  useEffect(() => {
    const onHide = () => {
      if (cur.current.showing) appCall({ call: "slides_end_present" }).catch(() => undefined);
    };
    window.addEventListener("pagehide", onHide);
    return () => window.removeEventListener("pagehide", onHide);
  }, []);

  // ---- start -----------------------------------------------------------------

  useEffect(() => {
    void (async () => {
      try {
        // A page that started again after its web process died or the app was
        // hidden: this window's own unsaved deck is still kept, so put it back
        // instead of starting over (which would throw it away).
        let back = false;
        let said: string | null = null;
        try {
          const own = ((await appCall({ call: "slides_recover_find" })) as { own?: boolean } | null)?.own === true;
          if (own) back = await openKept();
        } catch (e) {
          report("slides_resume", e);
          said = words(e);
        }
        if (!back) {
          const launch = app.launch as { open?: string[]; template?: OfficeTemplate | null } | null;
          const token = launch?.open?.[0];
          if (token) await openToken(token);
          else if (launch?.template) await load({ call: "slides_new_from_template", args: { template: launch.template } });
          else await load({ call: "slides_new" });
          // The deck that couldn't be put back is kept aside by the host; the person is told.
          if (said) setNotice({ text: said, bad: true });
        }
      } catch (e) {
        setNotice({ text: words(e), bad: true });
      }
      try {
        const r = (await appCall({ call: "slides_recover_find" })) as { found?: boolean; message?: string } | null;
        if (r?.found) setRecover(r.message ?? "I kept your unsaved deck.");
      } catch (e) {
        report("slides_recover_find", e);
      }
    })();
  }, []);

  // ---- autosave: a changed deck goes to the draft slot, never to its file ------------

  useEffect(() => {
    const timer = window.setInterval(() => {
      const c = cur.current;
      if (!c.deck || !c.changed || c.drafting || c.saving || c.opening > 0) return;
      const text = JSON.stringify(c.deck);
      if (byteLength(text) > MAX_DRAFT_BYTES) {
        setAutosaveOff(true);
        return;
      }
      setAutosaveOff(false);
      c.changed = false;
      c.drafting = true;
      const { doc } = c;
      uploadText(doc, text, (up) => appCall({ call: "slides_draft_end", args: { doc, upload: up } }))
        .then(() => {
          if (c.doc === doc) setDraftAt(clock(new Date()));
        })
        .catch((e: unknown) => {
          report("slides_draft_end", e);
          // Another deck is shown by now: nothing in it was changed.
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

  /** Opens the kept deck: this window's own (a page that started again), or the one an earlier run
   * kept. It is a deck that still has to be saved, and is kept again from now on. */
  const openKept = async (): Promise<boolean> => {
    let lost = 0;
    const shown = await loads.run(() =>
      locked(async () => {
        const r = (await appCall({ call: "slides_recover_take" })) as OpenReply & { pictures_lost?: number };
        lost = r.pictures_lost ?? 0;
        return show(r);
      }),
    );
    if (shown) {
      setFileToken(null);
      put(cur.current.deck, true);
      if (lost) setNotice({ text: "Some pictures couldn't be kept; a slide that had one shows none.", bad: false });
    }
    return shown;
  };

  /** Opens the deck an earlier run kept, as a new deck that is still unsaved. */
  const takeRecovered = async () => {
    if (!(await guard())) return;
    try {
      if (await openKept()) setRecover(null);
    } catch (e) {
      setNotice({ text: words(e), bad: true });
    }
  };

  const dropRecovered = async () => {
    try {
      await appCall({ call: "slides_recover_drop" });
    } catch (e) {
      report("slides_recover_drop", e);
    }
    setRecover(null);
  };

  // Ctrl+S, Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y in the editor (not while a show is
  // up, nor in the middle of a word an input method is making). They are the
  // deck's everywhere, the texts and the notes too, so steps come in order.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (cur.current.showing || e.isComposing || !(e.ctrlKey || e.metaKey)) return;
      const k = e.key.toLowerCase();
      if (k === "s") {
        e.preventDefault();
        void save();
      } else if (k === "z" || k === "y") {
        e.preventDefault();
        history(k === "y" || e.shiftKey);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const onlyOffice = useOnlyOffice({
    run: (step) => appCall({ call: "slides_edit_in_only_office", args: { step } }),
    beforeOpen: async () => {
      // The copy is made from the saved file, so save first.
      if (!cur.current.hasFile || cur.current.dirty) return save();
      return true;
    },
    disabled: busy || !deck,
    onNotice: (text, bad) => setNotice({ text, bad }),
    words,
  });

  // Nothing to show yet, or what was opened couldn't be.
  if (!deck && !notice) return <div class="slides" aria-busy="true" />;
  const files: BarItem[] = [
    { label: "New", run: () => void newDeck() },
    { label: "Open", run: () => void openDeck() },
  ];
  const exports: BarItem[] = [
    { label: word("exportPowerPoint"), papKey: "export", run: () => void doExport("pptx") },
    { label: word("exportPdf"), papKey: "export.pdf", run: () => void doExport("pdf") },
  ];
  if (!deck) {
    return (
      <div class="slides">
        <EditorBar label="Deck" name={name} exports={exports} more={files} onSave={() => undefined} off onLeave={() => undefined} />
        <div class="notice" role="alert" data-bad="true">
          {notice?.text} Open a deck, or make a new one.
        </div>
      </div>
    );
  }

  if (showing) {
    return showing.mode === "presenter" ? (
      <Presenter deck={deck} index={showing.index} go={goTo} end={endShow} />
    ) : (
      <Present deck={deck} index={showing.index} go={goTo} end={endShow} />
    );
  }

  const slide = deck.slides[index];
  const editSlide = (patch: Partial<Slide>) => change({ ...deck, slides: deck.slides.map((s, i) => (i === index ? { ...s, ...patch } : s)) });
  const status = opening ? "Opening…" : dirty ? "Not saved yet" : hasFile ? "Saved" : "New deck";

  return (
    <div class="slides">
      <EditorBar
        label="Deck"
        name={name}
        exports={exports}
        more={[
          ...files,
          ...(make === null ? [{ label: "From a document", run: () => void fromDocument() }] : []),
          ...onlyOffice.items,
          { label: "Present from here", separatorBefore: true, run: () => void present(index) },
        ]}
        onSave={() => void save()}
        off={busy}
        onLeave={() => document.querySelector<HTMLElement>(".slide-edit [data-place]")?.focus()}
      >
        <BarKey label={word("undo")} papKey="undo" off={opening || undo.current.length === 0} onPress={() => history(false)}>
          <BarIcon name="undo" />
        </BarKey>
        <BarKey label={word("redo")} papKey="redo" off={opening || redo.current.length === 0} onPress={() => history(true)}>
          <BarIcon name="redo" />
        </BarKey>
        <BarLine />
        {/* Only this layout has a place for a picture. */}
        {slide?.layout === "Picture" && (
          <BarKey label={slide.image ? "Change picture" : "Add a picture"} off={opening} onPress={() => void addPicture()}>
            <BarIcon name="picture" />
          </BarKey>
        )}
        <BarPick
          label="Layout"
          value={slide?.layout ?? "Title"}
          options={LAYOUTS.map((l) => ({ value: l, label: LAYOUT_LABEL[l] }))}
          disabled={opening || !slide}
          onPick={(v) => editSlide({ layout: v as Layout })}
        />
        <BarPick
          label="Theme"
          value={deck.theme}
          options={THEMES.map((t) => ({ value: t, label: THEME_LABEL[t] }))}
          disabled={opening}
          onPick={(v) => change({ ...deck, theme: v as Theme })}
        />
        <BarLine />
        <BarKey label="Present" words onPress={() => void present(0)}>
          <BarIcon name="play" />
          Present
        </BarKey>
      </EditorBar>
      {onlyOffice.question}
      {recover && (
        <div class="notice" role="status">
          {recover}
          <button type="button" class="slides-go" onClick={() => void takeRecovered()}>
            Open it
          </button>
          <button type="button" class="slides-key" onClick={() => void dropRecovered()}>
            Throw it away
          </button>
        </div>
      )}
      {make && (
        <div class="notice" role="status">
          {make}
        </div>
      )}
      {notice?.bad && (
        <div class="notice" role="alert" data-bad="true">
          {notice.text}
          <button type="button" class="slides-key" onClick={() => setNotice(null)}>
            OK
          </button>
        </div>
      )}
      {confirm && (
        <div
          class="notice"
          role="alertdialog"
          aria-label="Unsaved changes"
          ref={questionRef}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              confirm("cancel");
            }
          }}
        >
          This deck has changes that aren't saved.
          <button type="button" class="slides-go" onClick={() => confirm("save")}>
            Save
          </button>
          <button type="button" class="slides-key" onClick={() => confirm("discard")}>
            Don't save
          </button>
          <button type="button" class="slides-key" onClick={() => confirm("cancel")}>
            Cancel
          </button>
        </div>
      )}
      <div class="editor-holder" inert={opening}>
        <Editor deck={deck} index={index} now={() => cur.current.deck} change={change} history={history} select={setIndex} />
      </div>
      <div class="edfoot">
        <div class="edfoot-status" role="status" aria-live="polite">
          <span class="state">{status}</span>
          {draftAt && dirty && <span>Autosaved at {draftAt}</span>}
          {autosaveOff && <span class="autosave-off">{AUTOSAVE_OFF}</span>}
          {notice && !notice.bad && <span>{notice.text}</span>}
        </div>
      </div>
    </div>
  );
}

startApp((app) => <Slides app={app} />, { look: "light" });
