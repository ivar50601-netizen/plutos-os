// Office (design: one window, tabs across the top). A Home tab, and one tab per
// open file; the tab is coloured by what the file is. Each file's own editor,
// the Docs, Sheets or Slides page, runs unchanged in a frame of its own, so a
// document being typed in never shares a page with a spreadsheet, and a frame
// that has not been shown yet costs nothing.
//
// This page decides nothing about files. The host says what a file is (by its
// name) and hands out tokens; the page opens tabs, relays each editor's calls
// to the host with the tab's number (the host holds a tab to the one editor it
// first used), answers the editors' window calls itself (title, close, saved
// state), and asks before anything unsaved is lost.
//
// For the agent (PAP), this page publishes the tab bar (each tab's close is
// keyed `tab.close`); each editor publishes its own tree and verbs from its
// frame, and the host hangs them under their tabs. A tab that closes tells
// the host its tree is gone (`pap_close`).
//
// A tab that closes for good is forgotten by the host (`office_tab_closed`),
// with what was kept for it: its number is another file's later.
import { useEffect, useRef, useState } from "preact/hooks";
import { hostCall, onHostEvent } from "@plutos/app/appbridge";
import type { AppCall } from "../../gen/apps/AppCall";
import { type AppApi, startApp } from "@plutos/app";
import { AppArt } from "@plutos/app/components/AppIcon";
import { Home, type RecentFile } from "./Home";
import * as M from "./model";
import { asPreview, type Preview } from "./picture";
import { startPap } from "@plutos/app/frame/pap";
import { word } from "./words";
import "./office.css";
import "./home.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function report(what: string, e: unknown): void {
  console.log(`office: ${what} failed: ${words(e)}`);
}

interface LaunchItem {
  token: string;
  name: string;
  kind: M.Kind | null;
}
interface Launch {
  open?: LaunchItem[];
  new?: M.Kind | null;
}

type Ask = { kind: "tab"; id: number } | { kind: "window"; unsaved: number } | null;

/** Pictures of recent files asked for at once: the first ones come first. */
const PICTURES_AT_ONCE = 3;

/** How long Save is waited for before the tab is left open (Save As may be a long dialog). */
const SAVE_WAIT_MS = 10_000;

function Office({ app }: { app: AppApi }) {
  const restored = M.fromSaved(app.restored);
  const [st, setSt] = useState<M.State>(restored);
  const stRef = useRef(st);
  const frames = useRef(new Map<number, HTMLIFrameElement>());
  const [recent, setRecent] = useState<RecentFile[] | null>(null);
  /** What each recent file looks like, by its token, as far as the host has said. */
  const [pictures, setPictures] = useState<ReadonlyMap<string, Preview>>(new Map());
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null);
  const [making, setMaking] = useState<string | null>(null);
  const [ask, setAsk] = useState<Ask>(null);
  const homeRef = useRef<HTMLDivElement>(null);

  /** Changes the state now (handlers read `stRef`, so two changes in a row both count). */
  const change = (f: (s: M.State) => M.State): M.State => {
    const next = f(stRef.current);
    stRef.current = next;
    setSt(next);
    return next;
  };

  const say = (text: string, bad = false) => setNotice({ text, bad });

  /** Opens a file, or a new one of `kind` (token null); shows the tab that has it already. */
  const openTab = (kind: M.Kind, token: string | null, title: string, template: M.TemplateId | null = null) => {
    const r = M.open(stRef.current, kind, token, title, template);
    if (r.tab === null) {
      say(`${M.MAX_OPEN} files are open. Close one to open another.`, true);
      change((s) => M.show(s, "home"));
      return;
    }
    stRef.current = r.state;
    setSt(r.state);
    setNotice(null);
  };

  const openLaunch = (l: Launch) => {
    for (const f of l.open ?? []) {
      if (f.kind) openTab(f.kind, f.token, f.name);
      else say(`Office can't open ${f.name}.`, true);
    }
    if (l.new) openTab(l.new, null, "Untitled");
  };

  // ---- start ------------------------------------------------------------------
  useEffect(() => {
    startPap();
    const l = (app.launch ?? {}) as Launch;
    // Files asked for at start-up, unless the window is coming back and has them already.
    if (app.restored === null) openLaunch(l);
    // Once, at start.
  }, []);

  // ---- what the host says -----------------------------------------------------
  useEffect(
    () =>
      onHostEvent((e) => {
        const ev = e as { event?: string; tab?: number; data?: Record<string, unknown> };
        if (typeof ev.tab === "number") {
          // An editor's own event (a document made, a menu item): to its frame.
          frames.current.get(ev.tab)?.contentWindow?.postMessage({ pikko: "event", text: JSON.stringify(ev) }, "*");
        } else if (ev.event === "contrast") {
          // High contrast changed: every editor's page follows it too.
          for (const f of frames.current.values()) f?.contentWindow?.postMessage({ pikko: "event", text: JSON.stringify(ev) }, "*");
        } else if (ev.event === "office_open") {
          openLaunch(ev.data as Launch);
          app.setTitle("Office");
        } else if (ev.event === "close_requested") {
          const unsaved = Number(ev.data?.unsaved ?? M.unsavedCount(stRef.current));
          setAsk({ kind: "window", unsaved });
        } else if (ev.event === "made") {
          const d = ev.data as { ok?: boolean; token?: string; name?: string; message?: string } | undefined;
          setMaking(null);
          if (d?.ok && d.token) openTab("doc", d.token, d.name ?? "Untitled");
          else say(d?.message ?? "Something went wrong, so nothing was made.", true);
        }
      }),
    [],
  );

  // ---- keep the host and the person told --------------------------------------
  const unsaved = M.unsavedCount(st);
  useEffect(() => {
    hostCall({ call: "office_dirty", args: { count: unsaved } }, undefined).catch((e: unknown) => report("office_dirty", e));
  }, [unsaved]);

  useEffect(() => {
    app.saveState(M.toSaved(st));
    const tab = st.tabs.find((t) => t.id === st.active);
    app.setTitle(tab ? `${tab.title}${tab.dirty ? " (not saved)" : ""} - Office` : "Office");
    // `app.saveState` and `app.setTitle` are stable.
  }, [st]);

  // Home shows what was made lately each time it is shown: the list at once, then
  // each file's picture as the host has it. A picture from before stays until then.
  const look = useRef(0);
  const readRecent = async () => {
    const run = ++look.current;
    let files: RecentFile[] = [];
    try {
      const r = await hostCall({ call: "office_recent" }, undefined);
      files = ((r as { files?: RecentFile[] } | null)?.files ?? []).filter((f) => M.KINDS.includes(f.kind));
    } catch (e) {
      report("office_recent", e);
    }
    if (run !== look.current) return;
    setRecent(files);
    const waiting = files.map((f) => f.token);
    const draw = async () => {
      for (let token = waiting.shift(); token !== undefined && run === look.current; token = waiting.shift()) {
        const t = token;
        const p = asPreview(await hostCall({ call: "office_preview", args: { token: t } }, undefined).catch(() => null));
        if (run === look.current) setPictures((all) => new Map(all).set(t, p));
      }
    };
    await Promise.all(Array.from({ length: PICTURES_AT_ONCE }, draw));
  };
  useEffect(() => {
    if (st.active === "home") void readRecent();
  }, [st.active]);

  // The keyboard goes to what shows, unless the arrow keys picked it: then it stays on
  // the tab bar. Each state they picked is kept, as a second key can come before this
  // has run for the first.
  const arrowed = useRef(new WeakSet<M.State>());
  useEffect(() => {
    if (arrowed.current.has(st)) return;
    if (st.active === "home") homeRef.current?.querySelector<HTMLElement>("h1")?.focus();
    else frames.current.get(st.active)?.contentWindow?.focus();
  }, [st.active]);

  // ---- closing ----------------------------------------------------------------
  /** Tells the host tab `t` is closed for good. Text its editor hadn't spoken
   * of yet (it has not started again) was not asked about: the host keeps it. */
  const forget = (t: M.Tab) =>
    hostCall({ call: "office_tab_closed", args: { tab: t.id, keep_draft: !t.told } }, undefined).catch((e: unknown) =>
      report("office_tab_closed", e),
    );

  /** Closes a tab with nothing unsaved, or whose changes the person gave up. */
  const closeNow = async (id: number): Promise<void> => {
    const tab = stRef.current.tabs.find((t) => t.id === id);
    if (!tab) return;
    frames.current.delete(id);
    change((s) => M.close(s, id));
    // The tab's editor goes with its frame; its tree goes from the host's.
    hostCall({ call: "pap_close" }, id).catch((e: unknown) => report("pap_close", e));
    await forget(tab);
  };

  /** "Close without saving": every tab is closed for good, then the window. */
  const closeAll = async () => {
    await Promise.all(stRef.current.tabs.map((t) => closeNow(t.id)));
    app.close();
  };

  const requestClose = (id: number) => {
    const tab = stRef.current.tabs.find((t) => t.id === id);
    if (!tab) return;
    if (tab.dirty) {
      change((s) => M.show(s, id));
      setAsk({ kind: "tab", id });
    } else closeNow(id);
  };

  /** Presses Ctrl+S in the editor, and closes the tab when it says it is saved. */
  const saveThenClose = (id: number) => {
    const doc = frames.current.get(id)?.contentDocument;
    const win = frames.current.get(id)?.contentWindow;
    if (!doc || !win) return; // nothing to save it with: it stays open
    doc.dispatchEvent(new (win as unknown as typeof globalThis).KeyboardEvent("keydown", { key: "s", ctrlKey: true, bubbles: true, cancelable: true }));
    const until = Date.now() + SAVE_WAIT_MS;
    const wait = () => {
      const t = stRef.current.tabs.find((x) => x.id === id);
      if (!t) return;
      if (!t.dirty) closeNow(id);
      else if (Date.now() < until) setTimeout(wait, 200);
    };
    setTimeout(wait, 200);
  };

  const keepWindowOpen = () => {
    // The host asked once; tell it the question is over so a later close asks again.
    hostCall({ call: "office_dirty", args: { count: M.unsavedCount(stRef.current) } }, undefined).catch((e: unknown) => report("office_dirty", e));
    const first = stRef.current.tabs.find((t) => t.dirty);
    if (first) change((s) => M.show(s, first.id));
  };

  // ---- keys ---------------------------------------------------------------------
  const tabKey = (key: string, shift: boolean): boolean => {
    const k = key.toLowerCase();
    if (k === "tab") change((s) => M.cycle(s, shift ? -1 : 1));
    else if (k === "pagedown") change((s) => M.cycle(s, 1));
    else if (k === "pageup") change((s) => M.cycle(s, -1));
    else if (k === "w") {
      const a = stRef.current.active;
      if (a !== "home") requestClose(a);
    } else return false;
    return true;
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
      if (tabKey(e.key, e.shiftKey)) e.preventDefault();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
    // `tabKey` reads the latest state through the ref.
  }, []);

  // ---- the editors' side --------------------------------------------------------
  useEffect(() => {
    const onMessage = (ev: MessageEvent) => {
      let tab: number | undefined;
      for (const [id, f] of frames.current) if (f.contentWindow === ev.source) tab = id;
      if (tab === undefined) return;
      const m = ev.data as { pikko?: string; id?: number; body?: AppCall; key?: string; shift?: boolean } | null;
      if (m?.pikko === "key" && typeof m.key === "string") {
        tabKey(m.key, m.shift === true);
        return;
      }
      if (m?.pikko !== "call" || typeof m.id !== "number" || !m.body || typeof m.body.call !== "string") return;
      const id = m.id;
      const target = ev.source as Window;
      const reply = (ok: unknown, err: string | null) => target.postMessage({ pikko: "reply", id, ok, err }, "*");
      const t = stRef.current.tabs.find((x) => x.id === tab);
      const body = m.body;
      switch (body.call) {
        case "app_ready":
          // A new file from a template tells its editor which one; the editor
          // asks the host for it (a name from a closed list, never a path).
          reply({ state: null, launch: { open: t?.token ? [t.token] : [], template: t?.template ?? null } }, null);
          break;
        case "app_set_title": {
          const p = M.parseTitle(body.args.title);
          change((s) => M.setTitle(s, tab, p.name, p.dirty));
          reply(null, null);
          break;
        }
        case "app_save_state":
          reply(null, null);
          break;
        case "app_request_close":
          // The editor has already asked about unsaved changes.
          closeNow(tab);
          reply(null, null);
          break;
        default:
          hostCall(body, tab).then(
            (ok) => reply(ok, null),
            (e: unknown) => reply(null, words(e)),
          );
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  // ---- Home's choices -----------------------------------------------------------
  const onAsk = (text: string) => {
    const kind = M.guessKind(text);
    if (kind !== "doc") {
      openTab(kind, null, "Untitled");
      say(
        kind === "sheet"
          ? "Opened a new spreadsheet. Use Ask Plutos in it to say what you want."
          : "Opened a new presentation. Plutos can't fill in slides from here yet.",
      );
      return;
    }
    setMaking("Making your document…");
    hostCall({ call: "docs_make_from_prompt", args: { prompt: text, sources: [] } }, undefined).then(
      (r) => {
        const d = r as { state?: string; token?: string; name?: string; message?: string };
        if (d.state === "done" && d.token) {
          setMaking(null);
          openTab("doc", d.token, d.name ?? "Untitled");
        } else setMaking(d.message ?? "Waiting for your OK in the dock");
      },
      (e: unknown) => {
        setMaking(null);
        say(words(e), true);
      },
    );
  };

  const onPick = () => {
    hostCall({ call: "office_pick_open" }, undefined).then(
      (r) => {
        const d = r as { cancelled?: boolean; token?: string; name?: string; kind?: M.Kind | null };
        if (d.cancelled || !d.token) return;
        if (d.kind) openTab(d.kind, d.token, d.name ?? "Untitled");
        else say(`Office can't open ${d.name ?? "that file"}.`, true);
      },
      (e: unknown) => say(words(e), true),
    );
  };

  // ---- drawing --------------------------------------------------------------------
  const onTabsKey = (e: KeyboardEvent) => {
    if (e.key === "Delete") {
      const id = Number((e.target as HTMLElement).closest<HTMLElement>("[data-tab]")?.dataset.tab);
      if (!Number.isNaN(id)) {
        e.preventDefault();
        requestClose(id);
      }
      return;
    }
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const next = change((s) => M.cycle(s, e.key === "ArrowRight" ? 1 : -1));
    arrowed.current.add(next);
    // The keyboard moves with the selection now, not at the next frame: a busy
    // computer can take seconds to draw one, and until then keys would go to the old tab.
    document.getElementById(`office-tab-${next.active}`)?.focus();
  };

  const asking = ask !== null;
  useEffect(() => {
    if (asking) document.querySelector<HTMLElement>(".office-ask .primary")?.focus();
  }, [asking]);

  const askTab = ask?.kind === "tab" ? st.tabs.find((t) => t.id === ask.id) : undefined;

  return (
    <div class="office">
      <header class="bar">
        <span class="brand">
          <span class="brand-dot" aria-hidden="true">
            <AppArt icon="org.pikkoos.Office" />
          </span>
          Office
        </span>
        <div class="tabs" role="tablist" aria-label="Open files" onKeyDown={onTabsKey}>
          <button
            type="button"
            role="tab"
            id="office-tab-home"
            class="tab"
            aria-selected={st.active === "home"}
            aria-controls="office-panel-home"
            tabIndex={st.active === "home" ? 0 : -1}
            onClick={() => change((s) => M.show(s, "home"))}
          >
            <span class="mark mark-home" aria-hidden="true" />
            <span class="label">Home</span>
          </button>
          {st.tabs.map((t) => (
            <button
              type="button"
              role="tab"
              id={`office-tab-${t.id}`}
              class="tab closable"
              data-kind={t.kind}
              data-tab={t.id}
              aria-selected={st.active === t.id}
              aria-controls={`office-panel-${t.id}`}
              aria-keyshortcuts="Delete Control+W"
              aria-label={`${t.title}${t.dirty ? " (not saved)" : ""}`}
              tabIndex={st.active === t.id ? 0 : -1}
              title={`${M.KIND_NAME[t.kind]}: ${t.title}${t.dirty ? " (not saved)" : ""}`}
              onClick={() => change((s) => M.show(s, t.id))}
              onAuxClick={(e) => {
                if (e.button === 1) requestClose(t.id);
              }}
            >
              <span class="mark" style={{ background: M.KIND_COLOUR[t.kind] }} aria-hidden="true" />
              <span class="label">{t.title}</span>
              <span class="dirty" hidden={!t.dirty}>
                <span class="sr-only"> (not saved)</span>
              </span>
              {/* Named for the agent; a tab's own name is its aria-label, and the
                  keyboard closes a tab with Delete or Ctrl+W, so this is no tab stop. */}
              <span
                class="tab-close"
                role="button"
                aria-label={word("closeTab")}
                data-pap-key="tab.close"
                data-close={t.id}
                onClick={(e) => {
                  e.stopPropagation();
                  requestClose(t.id);
                }}
              >
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <path d="M1 1l8 8M9 1l-8 8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
                </svg>
              </span>
            </button>
          ))}
        </div>
        <button type="button" class="tab-plus" aria-label="New file" onClick={() => change((s) => M.show(s, "home"))}>
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
            <path d="M12 5v14M5 12h14" />
          </svg>
        </button>
      </header>
      <main class="body">
        <div class="home-slot" hidden={st.active !== "home"} ref={homeRef}>
          <Home
            recent={recent}
            pictures={pictures}
            now={Math.floor(Date.now() / 1000)}
            notice={notice}
            making={making}
            onNew={(k) => openTab(k, null, "Untitled")}
            onTemplate={(id) => {
              const t = M.TEMPLATES.find((x) => x.id === id);
              if (t) openTab(t.kind, null, t.name, t.id);
            }}
            onOpen={(f) => {
              const p = pictures.get(f.token);
              if (p?.state === "none" && p.why === "gone") {
                say(`${f.name} was moved or deleted.`, true);
                void readRecent();
              } else openTab(f.kind, f.token, f.name);
            }}
            onPick={onPick}
            onAsk={onAsk}
          />
        </div>
        {st.tabs.map((t) =>
          t.loaded ? (
            <div
              key={t.id}
              class="panel"
              role="tabpanel"
              id={`office-panel-${t.id}`}
              aria-labelledby={`office-tab-${t.id}`}
              hidden={st.active !== t.id}
            >
              <iframe
                class="editor"
                title={`${M.KIND_NAME[t.kind]}: ${t.title}`}
                src={`../${M.EDITOR_PAGE[t.kind]}/index.html`}
                ref={(el: HTMLIFrameElement | null) => {
                  if (el) frames.current.set(t.id, el);
                }}
              />
            </div>
          ) : null,
        )}
      </main>
      {ask && (
        <div class="office-backdrop">
          <div
            class="office-ask"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="office-ask-title"
            aria-describedby="office-ask-body"
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                if (ask.kind === "window") keepWindowOpen();
                setAsk(null);
              } else if (e.key === "Tab") {
                const buttons = Array.from((e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>("button"));
                const at = buttons.indexOf(document.activeElement as HTMLElement);
                const next = e.shiftKey ? (at <= 0 ? buttons.length - 1 : at - 1) : at === buttons.length - 1 ? 0 : at + 1;
                e.preventDefault();
                buttons[next]?.focus();
              }
            }}
          >
            {ask.kind === "tab" ? (
              <>
                <h2 id="office-ask-title">Save changes to {askTab?.title ?? "this file"}?</h2>
                <p id="office-ask-body">If you don't save, your changes are lost.</p>
                <div class="office-ask-buttons">
                  <button
                    type="button"
                    class="primary"
                    onClick={() => {
                      setAsk(null);
                      saveThenClose(ask.id);
                    }}
                  >
                    Save
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setAsk(null);
                      closeNow(ask.id);
                    }}
                  >
                    Don't save
                  </button>
                  <button type="button" onClick={() => setAsk(null)}>
                    Cancel
                  </button>
                </div>
              </>
            ) : (
              <>
                <h2 id="office-ask-title">Close Office?</h2>
                <p id="office-ask-body">
                  {ask.unsaved === 1 ? "One file has changes that aren't saved." : `${ask.unsaved} files have changes that aren't saved.`}
                </p>
                <div class="office-ask-buttons">
                  <button
                    type="button"
                    class="primary"
                    onClick={() => {
                      setAsk(null);
                      keepWindowOpen();
                    }}
                  >
                    Review
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setAsk(null);
                      void closeAll();
                    }}
                  >
                    Close without saving
                  </button>
                </div>
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

startApp((app) => <Office app={app} />, { look: "light" });
