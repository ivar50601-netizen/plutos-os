// Voice recorder: what is being recorded, above what was recorded before.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { RecorderDeletedReply } from "../../gen/apps/RecorderDeletedReply";
import type { RecorderEvent } from "../../gen/apps/RecorderEvent";
import type { RecorderItem } from "../../gen/apps/RecorderItem";
import type { RecorderView } from "../../gen/apps/RecorderView";
import { followContrast } from "../../lib/a11y";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { clock, spoken, words } from "../music/types";
import { type AppApi, startApp } from "@plutos/app";
import "./recorder.css";

/** How long Undo is offered after a delete. */
const UNDO_MS = 10_000;
/** A microphone always hears something. One that doesn't for so long is muted. */
const MUTED_MS = 5_000;
const MAX_NAME = 200;

/** Whether it worked. When it didn't, the window already says why. */
type Send = (call: AppCall) => Promise<boolean>;

const rowId = (id: number): string => `recording-${id}`;
const focusOn = (id: string): void => document.getElementById(id)?.focus();
const chooseAll = (field: HTMLInputElement | null): void => {
  field?.focus();
  field?.select();
};

const goOn = (field: HTMLInputElement | null): void => {
  field?.focus();
  field?.setSelectionRange(field.value.length, field.value.length);
};

/** A new name that isn't saved yet. It is kept while the page is away. */
interface Draft {
  id: number;
  name: string;
}
function draftOf(state: string | null): Draft | null {
  try {
    const d = JSON.parse(state || "null") as Partial<Draft> | null;
    return typeof d?.id === "number" && typeof d.name === "string" ? { id: d.id, name: d.name } : null;
  } catch {
    return null;
  }
}

/** "Today, 14:05", "22 December 2026, 14:05". */
function when(made: number): string {
  const d = new Date(made * 1000);
  const today = d.toDateString() === new Date().toDateString();
  const day = today ? "Today" : d.toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric" });
  return `${day}, ${d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
}

const SAYS = {
  idle: "The microphone is off until you press Record.",
  recording: "Recording. The microphone is on.",
  paused: "Paused. The microphone is off.",
};
const MUTED = "The microphone is on, but it hears nothing. Check that it isn't muted, or choose another one.";

/** The recording that is made now. */
function Deck({ view, send, look }: { view: RecorderView; send: Send; look(): void }) {
  const { now, mics } = view;
  const [sound, setSound] = useState<{ ms: number; level: number; loudMs: number } | null>(null);
  const [doing, setDoing] = useState<string | null>(null);

  // Not after it is drawn: the first sound could be missed.
  useLayoutEffect(() => {
    if (now !== "recording") return;
    const stop = onHostEvent((e) => {
      const event = e as RecorderEvent;
      if (event.event !== "recorder_sound") return;
      const { ms, level } = event.data;
      setSound((s) => ({ ms, level, loudMs: s && level <= 1 ? s.loudMs : ms }));
    });
    return () => {
      stop();
      setSound(null);
    };
  }, [now]);

  const was = useRef(now);
  useEffect(() => {
    const stopped = now === "idle" && was.current !== "idle";
    was.current = now;
    // The button that had the keyboard may be gone.
    if (stopped) requestAnimationFrame(() => document.activeElement === document.body && focusOn("record"));
  }, [now]);

  const act = async (call: AppCall, says: string) => {
    setDoing(says);
    await send(call);
    setDoing(null);
  };
  const stop = async () => {
    await act({ call: "recorder_stop" }, "Saving…");
    focusOn("record");
  };
  const main = {
    idle: () => act({ call: "recorder_start" }, "Starting the microphone…"),
    recording: () => act({ call: "recorder_pause" }, "Pausing…"),
    paused: () => act({ call: "recorder_resume" }, "Starting the microphone…"),
  }[now];

  const level = sound?.level ?? 0;
  const muted = sound !== null && sound.ms - sound.loudMs >= MUTED_MS;
  return (
    <section class="deck" aria-label="New recording">
      <p class="figures" role="timer">
        {clock((sound?.ms ?? view.ms) / 1000)}
      </p>
      <p class="says" role="status">
        {now === "recording" ? <span class="dot" /> : null}
        {doing ?? (muted ? MUTED : SAYS[now])}
      </p>
      <div
        class="meter"
        role="meter"
        aria-label="Sound level"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={level}
        aria-valuetext={now === "recording" ? `${level}%` : "The microphone is off"}
      >
        <div style={{ transform: `scaleX(${level / 100})` }} />
      </div>
      <div class="actions">
        <Button id="record" primary={now === "idle"} busy={doing !== null} onClick={main}>
          {{ idle: "Record", recording: "Pause", paused: "Resume" }[now]}
        </Button>
        {now === "idle" ? null : (
          <Button primary busy={doing !== null} onClick={stop}>
            Stop and save
          </Button>
        )}
      </div>
      <div class="mic">
        <label for="microphone">Microphone</label>
        <select
          id="microphone"
          value={String(view.mic ?? "")}
          disabled={!mics?.length || doing !== null}
          onFocus={look}
          onPointerEnter={look}
          onChange={(e) => void send({ call: "recorder_choose_mic", args: { mic: Number(e.currentTarget.value) } })}
        >
          {mics?.length ? null : <option value="">{mics ? "None was found" : "The computer's own choice"}</option>}
          {mics?.map((m) => (
            <option key={m.id} value={String(m.id)}>
              {m.name}
            </option>
          ))}
        </select>
      </div>
    </section>
  );
}

interface RowProps {
  item: RecorderItem;
  open: boolean;
  /** Where it plays, in seconds, while it does. */
  at: number | null;
  send: Send;
  draft: string | null;
  onDraft(name: string | null): void;
  onOpen(open: boolean): void;
  onDelete(): void;
}

function Row({ item, open, at, send, draft, onDraft, onOpen, onDelete }: RowProps) {
  const [name, setName] = useState(draft);
  const cameBack = useRef(draft !== null);
  const [why, setWhy] = useState<string | null>(null);
  /** Where it goes on when it is played again. */
  const [spot, setSpot] = useState(0);
  const [drag, setDrag] = useState<number | null>(null);
  const paused = useRef(false);
  const length = item.ms === null ? null : item.ms / 1000;
  const end = Math.floor(length ?? 0);

  const type = (to: string | null) => {
    if (to === null) cameBack.current = false;
    setName(to);
    onDraft(to);
  };

  useEffect(() => {
    if (open) return;
    type(null);
    setWhy(null);
  }, [open]);

  useLayoutEffect(() => {
    if (at === null) {
      if (!paused.current) setSpot(0);
      return;
    }
    paused.current = false;
    setSpot(at);
    return onHostEvent((e) => {
      const event = e as RecorderEvent;
      if (event.event === "recorder_played") setSpot(event.data.at);
    });
  }, [at]);

  const play = (from: number) => {
    setSpot(from);
    void send({ call: "recorder_play", args: { id: item.id, at: from } });
  };
  const toggle = () => {
    if (at === null) return play(spot < end ? spot : 0);
    paused.current = true;
    void send({ call: "recorder_stop_playing" });
  };
  const named = () => {
    type(null);
    setWhy(null);
    focusOn(rowId(item.id));
  };
  const rename = (e: Event) => {
    e.preventDefault();
    appCall({ call: "recorder_rename", args: { id: item.id, name: name ?? "" } }).then(named, (err: unknown) => setWhy(words(err)));
  };
  const keys = (e: KeyboardEvent) => {
    if (name !== null) {
      if (e.key === "Escape") named();
      return;
    }
    if (e.key === "Delete" && !e.repeat) onDelete();
    if (e.key === "F2") {
      onOpen(true);
      type(item.name);
    }
  };

  const shown = drag ?? spot;
  return (
    <li class="row" onKeyDown={keys}>
      <button type="button" class="head" id={rowId(item.id)} aria-expanded={open} aria-keyshortcuts="F2 Delete" onClick={() => onOpen(!open)}>
        <span class="name" dir="auto">
          {item.name}
        </span>
        <span class="more">
          {when(item.made)}
          {length === null ? null : (
            <>
              <span aria-hidden="true"> · {clock(length)}</span>
              <span class="sr">, {spoken(length)}</span>
            </>
          )}
        </span>
      </button>
      {open && name === null ? (
        <div class="actions">
          <Button class="next" onClick={toggle}>
            {at === null ? "Play" : "Pause"}
          </Button>
          {end > 0 ? (
            <span class="seek">
              <input
                type="range"
                aria-label="Place in the recording"
                aria-valuetext={`${spoken(shown)} of ${spoken(end)}`}
                min={0}
                max={end}
                value={shown}
                onInput={(e) => setDrag(Number(e.currentTarget.value))}
                onChange={(e) => {
                  const to = Number(e.currentTarget.value);
                  setDrag(null);
                  if (at === null) setSpot(to);
                  else play(to);
                }}
              />
              <span class="more" aria-hidden="true">
                {clock(shown)}
              </span>
            </span>
          ) : null}
          <Button onClick={() => type(item.name)}>Rename</Button>
          <Button onClick={onDelete}>Delete</Button>
        </div>
      ) : null}
      {open && name !== null ? (
        <form class="actions" onSubmit={rename}>
          <input class="field" aria-label="New name" ref={cameBack.current ? goOn : chooseAll} maxLength={MAX_NAME} value={name} onInput={(e) => type(e.currentTarget.value)} />
          <Button class="next" submit>
            Save
          </Button>
          <Button onClick={named}>Cancel</Button>
          {why === null ? null : (
            <p class="error" role="alert">
              {why}
            </p>
          )}
        </form>
      ) : null}
    </li>
  );
}

function CloseQuestion({ onStop, onStay }: { onStop(): void; onStay(): void }) {
  const box = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = box.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  const stay = (e: Event) => {
    e.preventDefault();
    onStay();
  };
  return (
    <dialog class="ask" role="alertdialog" ref={box} aria-labelledby="ask-title" aria-describedby="ask-body" onCancel={stay}>
      <h2 id="ask-title">Stop recording and close?</h2>
      <p id="ask-body">What you recorded is saved. To keep recording out of sight, minimise the window instead.</p>
      <div class="actions">
        <Button primary onClick={onStop}>
          Stop and save
        </Button>
        <Button onClick={onStay}>Don't close</Button>
      </div>
    </dialog>
  );
}

function Recorder({ app }: { app: AppApi }) {
  const [view, setView] = useState<RecorderView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const draft = useRef(draftOf(app.restored));
  const [open, setOpen] = useState(draft.current?.id ?? null);
  const [deleted, setDeleted] = useState<{ name: string; undo: boolean } | null>(null);
  const [closing, setClosing] = useState(false);
  const latest = useRef<RecorderView | null>(null);
  const toast = useRef<HTMLDivElement>(null);
  const deleting = useRef(false);

  const show = (v: RecorderView) => {
    // The page of a window that was put away comes back while it plays.
    if (!latest.current && v.playing && !draft.current) setOpen(v.playing.id);
    if (v.problem && v.problem !== latest.current?.problem) setError(null);
    latest.current = v;
    setView(v);
    if (v.now === "idle") setClosing(false);
  };
  const send: Send = async (call) => {
    setError(null);
    try {
      await appCall(call);
      return true;
    } catch (e) {
      setError(words(e));
      return false;
    }
  };

  const look = () => {
    appCall({ call: "recorder_state" }).then(
      (v) => show(v as RecorderView),
      (e: unknown) => setError(words(e)),
    );
  };

  useEffect(() => {
    const stop = onHostEvent((e) => {
      const event = e as RecorderEvent | { event: "close_requested" };
      if (event.event === "recorder") show(event.data);
      if (event.event === "close_requested") {
        setClosing(true);
        // The host takes this as a sign that the page isn't stuck.
        look();
      }
    });
    look();
    // Files may have changed something in the meantime.
    window.addEventListener("focus", look);
    return () => {
      stop();
      window.removeEventListener("focus", look);
    };
  }, []);

  useEffect(() => {
    if (!deleted) return;
    const timer = window.setInterval(() => {
      if (!toast.current?.matches(":hover, :focus-within")) setDeleted(null);
    }, UNDO_MS);
    return () => window.clearInterval(timer);
  }, [deleted]);

  if (!view) {
    return (
      <main class="recorder">
        {error === null ? null : (
          <p class="error" role="alert">
            {error}
          </p>
        )}
      </main>
    );
  }

  const openRow = (id: number | null) => {
    if (view.playing && view.playing.id !== id) void send({ call: "recorder_stop_playing" });
    setOpen(id);
  };
  const keepDraft = (id: number, name: string | null) => {
    // Another row's name may be typed by now.
    if (name === null && draft.current?.id !== id) return;
    draft.current = name === null ? null : { id, name };
    app.saveState(draft.current ? JSON.stringify(draft.current) : "");
  };
  const remove = async (r: RecorderItem) => {
    if (deleting.current) return;
    deleting.current = true;
    const i = view.list.indexOf(r);
    const next = view.list[i + 1] ?? view.list[i - 1];
    setError(null);
    try {
      const { undo } = (await appCall({ call: "recorder_delete", args: { id: r.id } })) as RecorderDeletedReply;
      setDeleted({ name: r.name, undo });
      focusOn(next ? rowId(next.id) : "record");
    } catch (e) {
      setError(words(e));
    }
    deleting.current = false;
  };
  const undo = async (name: string) => {
    setDeleted(null);
    await send({ call: "recorder_undo" });
    const back = latest.current?.list.find((r) => r.name === name);
    requestAnimationFrame(() => focusOn(back ? rowId(back.id) : "record"));
  };
  const keep = async (r: RecorderItem) => {
    if (await send({ call: "recorder_keep", args: { id: r.id } })) focusOn(rowId(r.id));
  };
  const listen = (r: RecorderItem) => {
    setOpen(r.id);
    void send({ call: "recorder_play", args: { id: r.id, at: 0 } });
  };
  const stopAndClose = async () => {
    setClosing(false);
    if ((await send({ call: "recorder_stop" })) && !latest.current?.problem) app.close();
  };

  const problem = error ?? view.problem;
  const rescued = view.list.find((r) => r.rescued);
  return (
    <main class="recorder">
      <Deck view={view} send={send} look={look} />
      {problem === null ? null : (
        <p class="error" role="alert">
          {problem}
        </p>
      )}
      {rescued ? (
        <section class="rescued" aria-label="Cut short">
          <p>
            <bdi>{rescued.name}</bdi> was cut short, because the app or the computer stopped. What was recorded until then is saved
            {rescued.ms === null ? "." : `: ${spoken(rescued.ms / 1000)}.`}
          </p>
          <div class="actions">
            <Button onClick={() => listen(rescued)}>Listen</Button>
            <Button onClick={() => void keep(rescued)}>Keep</Button>
            <Button onClick={() => void remove(rescued)}>Delete</Button>
          </div>
        </section>
      ) : null}
      <section class="list" aria-labelledby="list-title">
        <h2 id="list-title">Recordings</h2>
        {view.list.length === 0 ? (
          <p class="empty">Nothing is recorded yet. You find your recordings here, and in Files, in Music under Recordings.</p>
        ) : (
          <ul>
            {view.list.map((r) => (
              <Row
                key={r.id}
                item={r}
                open={open === r.id}
                at={view.playing?.id === r.id ? view.playing.at : null}
                send={send}
                draft={draft.current?.id === r.id ? draft.current.name : null}
                onDraft={(name) => keepDraft(r.id, name)}
                onOpen={(on) => openRow(on ? r.id : null)}
                onDelete={() => void remove(r)}
              />
            ))}
          </ul>
        )}
      </section>
      {deleted ? (
        <div class="toast" role="status" aria-label="Deleted" ref={toast}>
          <p>
            <bdi>{deleted.name}</bdi> is in the Bin.
          </p>
          {deleted.undo ? (
            <Button class="next" onClick={() => void undo(deleted.name)}>
              Undo
            </Button>
          ) : null}
        </div>
      ) : null}
      {closing ? <CloseQuestion onStop={() => void stopAndClose()} onStay={() => setClosing(false)} /> : null}
    </main>
  );
}

followContrast();
startApp((app) => <Recorder app={app} />, { look: "light" });
