// The overview (board: Overview, design 9.2.9), a full-screen overlay opened
// by Super+Tab or the dock's Overview button, on the screen in use. Super+Tab
// and Esc close it (the host sees Esc first and closes it from anywhere).
// - "Your spaces": each space is a card of icon + title tiles (labwc has no
//   window capture, so no pixel thumbnails). Click a space, or a tile, or
//   press Enter on it: that space shows and the overview closes. A space is
//   renamed in place (its Rename button, or F2 on its name). A tile moves
//   to another space by dragging, or by the keyboard: select the tile, press
//   M, choose a space.
// - "Group my windows by app" (one `spaces_sort`, nothing else). When the
//   assistant has an on-device model the button reads "Sort my windows into
//   spaces" and says "Only window titles and app names are used, and only on
//   this device.". A note says when a sort fell back. "Undo sort" puts the
//   spaces back.
// - "Go back in time": what the assistant did today, oldest first, ending
//   with "Now". Choosing a change asks first, in these exact words, with Put
//   back and Not now; Put back sends one `agent_undo` for that change.
// Window titles, app names and summaries are outside text: text nodes only.
import { render } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import { startMotion } from "../../lib/motion";
import "./overview.css";
import { call, on } from "../../lib/bridge";
import type { AgentCard } from "../../gen/AgentCard";
import type { SpaceTile } from "../../gen/SpaceTile";
import type { SpaceWindow } from "../../gen/SpaceWindow";
import type { TimelineEntry } from "../../gen/TimelineEntry";
import { letterTile } from "@plutos/app/components/AppIcon";
import { Button } from "@plutos/app/components/Button";

export const GROUP_BY_APP = "Group my windows by app";
export const SORT_INTO_SPACES = "Sort my windows into spaces";
export const LOCAL_ONLY = "Only window titles and app names are used, and only on this device.";
const NOT_RUNNING = "Plutos's assistant isn't running.";
const TOO_OLD = "Update Plutos's assistant to undo this.";
const ON_DOCK = "Answer on the dock.";
const ONE_SPACE = "There's only one space. Group my windows by app makes more.";

/** The question, in the exact words. */
export function putBackQuestion(summary: string): string {
  return `Put back: ${summary}? Your files and apps stay as they are.`;
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** What Put back's answer (agentd's card) says. */
function undoWords(ok: unknown): string {
  const card = ok as AgentCard | null;
  switch (card?.kind) {
    case "done":
    case "refused":
    case "error":
      return card.message;
    case "assistant_off":
      return NOT_RUNNING;
    case "assistant_too_old":
      return TOO_OLD;
    case "needs_approval":
      return ON_DOCK;
    default:
      return "";
  }
}

/** The first letter of an app's name, for its icon tile: a whole letter,
 * vowel signs and all (நிலா is நி, not ந). */
function letter(app: string): string {
  const name = app.trim();
  return name ? letterTile(name).letter : "•";
}

function Overview() {
  const [spaces, setSpaces] = useState<SpaceTile[]>([]);
  const [timeline, setTimeline] = useState<TimelineEntry[]>([]);
  const [note, setNote] = useState<string | null>(null);
  const [localModel, setLocalModel] = useState(false);
  const [canUndoSort, setCanUndoSort] = useState(false);
  const [notice, setNotice] = useState("");
  const [renaming, setRenaming] = useState<number | null>(null);
  const [draft, setDraft] = useState("");
  const [moving, setMoving] = useState<SpaceWindow | null>(null);
  const [asking, setAsking] = useState<TimelineEntry | null>(null);
  const [busy, setBusy] = useState<Set<string>>(new Set());
  const [over, setOver] = useState<number | null>(null);
  const sent = useRef(new Set<string>());
  const dragging = useRef<number | null>(null);
  const titleRef = useRef<HTMLHeadingElement>(null);
  const notNowRef = useRef<HTMLButtonElement>(null);
  const firstSpaceRef = useRef<HTMLButtonElement>(null);
  const renameRef = useRef<HTMLInputElement>(null);
  /** Where the focus goes back to when a question or chooser closes. */
  const returnTo = useRef<string | null>(null);
  const committed = useRef(false);

  const close = () => void call({ call: "surface_close" }).catch(() => undefined);

  useEffect(() => {
    const offs = [
      on("overview", (d) => {
        setSpaces(d.spaces);
        setTimeline(d.timeline);
        setNote(d.note);
        setLocalModel(d.local_model);
        setCanUndoSort(d.can_undo_sort);
      }),
    ];
    // The heading has the focus as it opens, so a screen reader says what
    // opened.
    titleRef.current?.focus();
    call({ call: "surface_ready" }).catch(() => undefined);
    return () => offs.forEach((off) => off());
  }, []);

  /** Esc closes the innermost thing first (the host closes the whole
   * overview itself, from anywhere). */
  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      if (moving) closeMove();
      else if (asking) closeAsk();
      else if (renaming !== null) setRenaming(null);
      else close();
    };
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  }, [moving, asking, renaming]);

  const restoreFocus = () => {
    const sel = returnTo.current;
    returnTo.current = null;
    if (sel) window.setTimeout(() => document.querySelector<HTMLElement>(sel)?.focus(), 0);
  };
  const closeMove = () => {
    setMoving(null);
    restoreFocus();
  };
  const closeAsk = () => {
    setAsking(null);
    restoreFocus();
  };

  // The chooser's first space and the question's Not now have the keyboard
  // (the safe answer, so a stray Enter puts nothing back).
  useLayoutEffect(() => {
    if (moving) firstSpaceRef.current?.focus();
  }, [moving]);
  useLayoutEffect(() => {
    if (asking) notNowRef.current?.focus();
  }, [asking]);
  useLayoutEffect(() => {
    if (renaming !== null) {
      renameRef.current?.focus();
      renameRef.current?.select();
    }
  }, [renaming]);

  const working = (k: string, isOn: boolean) =>
    setBusy((b) => {
      const n = new Set(b);
      if (isOn) n.add(k);
      else n.delete(k);
      return n;
    });

  const go = (id: number) => {
    call({ call: "spaces_go", args: { id } }).catch((e: unknown) => setNotice(message(e)));
  };

  /** A window pressed: that window comes up (its space first, when it
   * isn't the one showing); the space's other windows stay as they are. */
  const bring = (id: number) => {
    setNotice("");
    call({ call: "windows_act", args: { id, action: "activate" } }).catch((e: unknown) => setNotice(message(e)));
  };

  const move = (window_: number, to: number) => {
    setNotice("");
    call({ call: "spaces_move", args: { window: window_, to } }).catch((e: unknown) => setNotice(message(e)));
  };

  const sort = () => {
    if (sent.current.has("sort")) return;
    sent.current.add("sort");
    working("sort", true);
    setNotice("");
    call({ call: "spaces_sort" }).then(
      () => {
        sent.current.delete("sort");
        working("sort", false);
      },
      (e: unknown) => {
        sent.current.delete("sort");
        working("sort", false);
        setNotice(message(e));
      },
    );
  };

  const undoSort = () => {
    setNotice("");
    call({ call: "spaces_undo_sort" }).catch((e: unknown) => setNotice(message(e)));
  };

  const startRename = (s: SpaceTile) => {
    committed.current = false;
    setDraft(s.name);
    setRenaming(s.id);
  };
  const finishRename = (s: SpaceTile, keep: boolean) => {
    if (committed.current) return;
    committed.current = true;
    setRenaming(null);
    const name = draft.trim();
    if (keep && name !== "" && name !== s.name) {
      call({ call: "spaces_rename", args: { id: s.id, name } }).catch((e: unknown) => setNotice(message(e)));
    }
    returnTo.current = `[data-rename="${s.id}"]`;
    restoreFocus();
  };

  const startMove = (w: SpaceWindow) => {
    if (spaces.length < 2) {
      setNotice(ONE_SPACE);
      return;
    }
    returnTo.current = `[data-window="${w.id}"]`;
    setNotice("");
    setMoving(w);
  };
  const chooseSpace = (w: SpaceWindow, to: number) => {
    setMoving(null);
    move(w.id, to);
    restoreFocus();
  };

  const ask = (t: TimelineEntry) => {
    returnTo.current = `[data-change="${t.change_id}"]`;
    setNotice("");
    setAsking(t);
  };

  const putBack = () => {
    const t = asking;
    if (!t || t.change_id === null) return;
    const k = `undo:${t.change_id}`;
    if (sent.current.has(k)) return;
    sent.current.add(k);
    working(k, true);
    call({ call: "agent_undo", args: { change_id: t.change_id } }).then(
      (ok) => {
        working(k, false);
        closeAsk();
        setNotice(undoWords(ok));
      },
      (e: unknown) => {
        working(k, false);
        sent.current.delete(k);
        closeAsk();
        setNotice(message(e));
      },
    );
  };

  const covered = moving !== null || asking !== null;
  const others = moving ? spaces.filter((s) => !s.windows.some((w) => w.id === moving.id)) : [];

  return (
    <>
      <main class="overview" aria-labelledby="overview-title" inert={covered}>
        <header class="top">
          <h1 id="overview-title" tabIndex={-1} ref={titleRef}>
            Overview
          </h1>
          <div class="sorting">
            {canUndoSort && (
              <Button onClick={undoSort}>Undo sort</Button>
            )}
            <Button primary busy={busy.has("sort")} onClick={sort}>
              {localModel ? SORT_INTO_SPACES : GROUP_BY_APP}
            </Button>
          </div>
        </header>
        {localModel && <p class="privacy">{LOCAL_ONLY}</p>}
        {note !== null && <p class="note">{note}</p>}

        <section class="spaces" aria-labelledby="spaces-title">
          <h2 id="spaces-title">Your spaces</h2>
          <ul class="grid">
            {spaces.map((s) => (
              <li
                key={s.id}
                class="space"
                data-current={s.current ? "true" : "false"}
                data-over={over === s.id ? "true" : "false"}
                onClick={(e) => {
                  if (e.target === e.currentTarget) go(s.id);
                }}
                onDragOver={(e) => {
                  if (dragging.current !== null) {
                    e.preventDefault();
                    setOver(s.id);
                  }
                }}
                onDragLeave={() => setOver((o) => (o === s.id ? null : o))}
                onDrop={(e) => {
                  e.preventDefault();
                  const id = dragging.current;
                  dragging.current = null;
                  setOver(null);
                  if (id !== null && !s.windows.some((w) => w.id === id)) move(id, s.id);
                }}
              >
                <div class="space-head">
                  {renaming === s.id ? (
                    <input
                      class="rename-field"
                      ref={renameRef}
                      aria-label="Space name"
                      maxLength={24}
                      value={draft}
                      onInput={(e) => setDraft((e.currentTarget as HTMLInputElement).value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          finishRename(s, true);
                        }
                      }}
                      onBlur={() => finishRename(s, true)}
                    />
                  ) : (
                    <>
                      <button
                        type="button"
                        class="space-go"
                        aria-label={`Go to ${s.name}`}
                        aria-current={s.current ? "true" : undefined}
                        dir="auto"
                        onClick={() => go(s.id)}
                        onKeyDown={(e) => {
                          if (e.key === "F2") {
                            e.preventDefault();
                            startRename(s);
                          }
                        }}
                      >
                        {s.name}
                      </button>
                      <button
                        type="button"
                        class="rename"
                        data-rename={s.id}
                        aria-label={`Rename ${s.name}`}
                        onClick={() => startRename(s)}
                      >
                        Rename
                      </button>
                    </>
                  )}
                </div>
                {s.windows.length === 0 ? (
                  <p class="empty">No windows here</p>
                ) : (
                  <ul class="tiles">
                    {s.windows.map((w) => (
                      <li key={w.id}>
                        <button
                          type="button"
                          class="wtile"
                          data-window={w.id}
                          draggable
                          aria-label={`${w.title}, ${w.app}. Press M to move it to another space.`}
                          onClick={() => bring(w.id)}
                          onDragStart={(e) => {
                            dragging.current = w.id;
                            if (e.dataTransfer) {
                              e.dataTransfer.effectAllowed = "move";
                              e.dataTransfer.setData("text/plain", String(w.id));
                            }
                          }}
                          onDragEnd={() => {
                            dragging.current = null;
                            setOver(null);
                          }}
                          onKeyDown={(e) => {
                            if (e.key === "m" || e.key === "M") {
                              e.preventDefault();
                              startMove(w);
                            }
                          }}
                        >
                          <span class="icon" aria-hidden="true">
                            {letter(w.app)}
                          </span>
                          <span class="wtext">
                            <span class="wtitle" dir="auto">
                              {w.title}
                            </span>
                            <span class="wapp" dir="auto">
                              {w.app}
                            </span>
                          </span>
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </li>
            ))}
          </ul>
        </section>

        <section class="time" aria-labelledby="time-title">
          <h2 id="time-title">Go back in time</h2>
          <ol class="strip">
            {timeline.map((t, i) => (
              <li key={`${i}:${t.change_id ?? t.label}`} class="stop" data-now={t.label === "Now" && i === timeline.length - 1 ? "true" : "false"}>
                <span class="when">{t.label}</span>
                {t.undoable && t.change_id !== null ? (
                  <button
                    type="button"
                    class="what"
                    data-change={t.change_id}
                    dir="auto"
                    onClick={() => ask(t)}
                  >
                    {t.summary}
                  </button>
                ) : (
                  <span class="what plain" dir="auto">
                    {t.summary}
                  </span>
                )}
              </li>
            ))}
          </ol>
        </section>

        <p class="notice" role="status">
          {notice}
        </p>
      </main>

      {moving && (
        <div
          class="veil"
          onPointerDown={(e) => {
            if (e.target === e.currentTarget) closeMove();
          }}
        >
          <div class="ask" role="dialog" aria-modal="true" aria-labelledby="move-title">
            <p id="move-title" class="ask-text" dir="auto">
              {`Move ${moving.title} to:`}
            </p>
            <ul class="choices">
              {others.map((s, i) => (
                <li key={s.id}>
                  <button
                    type="button"
                    class="btn"
                    ref={i === 0 ? firstSpaceRef : undefined}
                    dir="auto"
                    onClick={() => chooseSpace(moving, s.id)}
                  >
                    {s.name}
                  </button>
                </li>
              ))}
            </ul>
            <div class="actions">
              <Button onClick={closeMove}>Cancel</Button>
            </div>
          </div>
        </div>
      )}

      {asking && (
        <div
          class="veil"
          onPointerDown={(e) => {
            if (e.target === e.currentTarget) closeAsk();
          }}
        >
          <div class="ask" role="alertdialog" aria-modal="true" aria-labelledby="ask-text">
            <p id="ask-text" class="ask-text" dir="auto">
              {putBackQuestion(asking.summary)}
            </p>
            <div class="actions">
              <Button primary busy={asking.change_id !== null && busy.has(`undo:${asking.change_id}`)} onClick={putBack}>
                Put back
              </Button>
              <Button btnRef={notNowRef} onClick={closeAsk}>
                Not now
              </Button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

// Opens and closes with the host: see lib/motion.ts.
startMotion();
const root = document.getElementById("root");
if (root) render(<Overview />, root);
