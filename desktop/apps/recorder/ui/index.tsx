// Voice recorder: one white page. At the top the time, the level meter and
// one round button (Record; then Pause and Stop); under it the microphone;
// then the recordings, newest first, each with Play, Rename and Delete.
//
// The microphone needs the person's yes. The question is see only
// (data-pap-see-only): an assistant can read it, never answer it. The host
// keeps the answer in the portal's permission store, where Settings, Apps,
// shows it and can take it away.
//
// The host sends `recorder_level` about ten times a second while recording,
// `recorder_playing` twice a second while playing, `recorder_played` at the
// end, and `recorder_failed` when the microphone or the player stops.
import { useEffect, useRef, useState } from "preact/hooks";
import type { RecorderCall } from "./gen/RecorderCall";
import type { RecorderItem } from "./gen/RecorderItem";
import type { RecorderPlaying } from "./gen/RecorderPlaying";
import type { RecorderView } from "./gen/RecorderView";
import { call, onHostEvent } from "@plutos/app/appbridge";
import { startApp } from "@plutos/app";
import "./recorder.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** "0:07", "12:30", "1:02:03". */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** "7 seconds", "1 minute 5 seconds", for a screen reader. */
export function spoken(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const m = Math.floor(s / 60);
  const parts: string[] = [];
  if (m > 0) parts.push(`${m} minute${m === 1 ? "" : "s"}`);
  if (s % 60 > 0 || m === 0) parts.push(`${s % 60} second${s % 60 === 1 ? "" : "s"}`);
  return parts.join(" ");
}

/** "25 Dec, 09:41", in the person's own way of writing dates. */
function when(made: number): string {
  return new Date(made * 1000).toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
}

type Event =
  | { event: "recorder_level"; data: { level: number; seconds: number } }
  | { event: "recorder_playing"; data: RecorderPlaying }
  | { event: "recorder_played"; data: { name: string } }
  | { event: "recorder_failed"; data: { message: string } };

function Ask({ denied, onAnswer }: { denied: boolean; onAnswer(allow: boolean): void }) {
  return (
    <section class="ask" aria-labelledby="ask-title" data-pap-key="recorder.ask" data-pap-see-only="">
      <h2 id="ask-title">{denied ? "The microphone is off for Voice recorder" : "Let Voice recorder use the microphone?"}</h2>
      <p>
        {denied
          ? "You turned it down. You can allow it here, or in Settings, Apps."
          : "It records only while you press Record, and the menu bar shows when the microphone is on."}
      </p>
      <div class="ask-buttons">
        {denied ? null : (
          <button type="button" class="plain" onClick={() => onAnswer(false)}>
            Not now
          </button>
        )}
        <button type="button" class="go" onClick={() => onAnswer(true)}>
          {denied ? "Allow the microphone" : "Allow"}
        </button>
      </div>
    </section>
  );
}

function Line({
  item,
  playing,
  open,
  onOpen,
  run,
}: {
  item: RecorderItem;
  playing: RecorderPlaying | null;
  open: boolean;
  onOpen(): void;
  run(c: RecorderCall): Promise<void>;
}) {
  const [renaming, setRenaming] = useState(false);
  // Enter and Escape end the edit before the field goes, and its blur
  // follows: only the first counts.
  const editing = useRef(false);
  const [text, setText] = useState(item.name);
  const field = useRef<HTMLInputElement>(null);
  const mine = playing !== null && playing.name === item.name;
  const at = mine ? (playing?.seconds ?? 0) : 0;
  const length = mine && (playing?.length ?? 0) > 0 ? (playing?.length ?? 0) : item.seconds;
  const going = mine && !(playing?.paused ?? true);
  useEffect(() => {
    if (renaming) field.current?.select();
  }, [renaming]);

  const toggle = (): void => {
    if (!mine) void run({ call: "recorder_play", args: { name: item.name } });
    else void run({ call: "recorder_play_pause", args: { paused: going } });
  };
  const rename = (): void => {
    if (!editing.current) return;
    editing.current = false;
    setRenaming(false);
    if (text.trim() !== item.name) void run({ call: "recorder_rename", args: { name: item.name, to: text } });
  };
  const [confirming, setConfirming] = useState(false);

  return (
    <li class={open ? "item open" : "item"} data-name={item.name}>
      <div class="item-top">
        <button
          type="button"
          class="play"
          aria-label={going ? `Pause ${item.name}` : `Play ${item.name}`}
          onClick={toggle}
        >
          <span class={going ? "glyph pause" : "glyph tri"} aria-hidden="true" />
        </button>
        {renaming ? (
          <input
            ref={field}
            class="rename"
            aria-label={`New name for ${item.name}`}
            value={text}
            maxLength={100}
            onInput={(e) => setText(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") rename();
              if (e.key === "Escape") {
                editing.current = false;
                setText(item.name);
                setRenaming(false);
              }
            }}
            onBlur={rename}
          />
        ) : (
          <button type="button" class="name" aria-expanded={open} onClick={onOpen}>
            <span dir="auto">{item.name}</span>
            <span class="meta">
              {when(item.made)} · <span aria-hidden="true">{clock(item.seconds)}</span>
              <span class="sr">{spoken(item.seconds)}</span>
            </span>
          </button>
        )}
      </div>
      {open ? (
        <div class="item-more">
          <input
            type="range"
            class="where"
            min={0}
            max={Math.max(length, 1)}
            value={at}
            aria-label={`Position in ${item.name}`}
            aria-valuetext={`${spoken(at)} of ${spoken(length)}`}
            disabled={!mine}
            onChange={(e) => void run({ call: "recorder_seek", args: { seconds: Math.round(Number(e.currentTarget.value)) } })}
          />
          <span class="times">
            {clock(at)} / {clock(length)}
          </span>
          <button
            type="button"
            class="plain"
            onClick={() => {
              setText(item.name);
              editing.current = true;
              setRenaming(true);
            }}
          >
            Rename
          </button>
          <button type="button" class="plain danger" onClick={() => setConfirming(true)}>
            Delete
          </button>
        </div>
      ) : null}
      {open && confirming ? (
        <div class="confirm" role="group" aria-label={`Move ${item.name} to the Trash?`}>
          <span>Move it to the Trash? Files can bring it back.</span>
          <button type="button" class="plain" onClick={() => setConfirming(false)}>
            Cancel
          </button>
          <button
            type="button"
            class="plain danger"
            onClick={() => {
              setConfirming(false);
              void run({ call: "recorder_delete", args: { name: item.name } });
            }}
          >
            Move to Trash
          </button>
        </div>
      ) : null}
    </li>
  );
}

function Recorder() {
  const [view, setView] = useState<RecorderView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [level, setLevel] = useState(0);
  const [seconds, setSeconds] = useState(0);
  const [open, setOpen] = useState<string | null>(null);

  const run = async (c: RecorderCall): Promise<void> => {
    try {
      const r = await call<RecorderCall>(c);
      setError(null);
      if (r !== null && typeof r === "object") setView(r as RecorderView);
    } catch (e) {
      setError(words(e));
    }
  };

  useEffect(() => {
    void run({ call: "recorder_view" });
    return onHostEvent((raw) => {
      const e = raw as Event;
      if (e.event === "recorder_level") {
        setLevel(e.data.level);
        setSeconds(e.data.seconds);
      } else if (e.event === "recorder_playing") {
        setView((v) => (v ? { ...v, playing: e.data } : v));
      } else if (e.event === "recorder_played") {
        setView((v) => (v ? { ...v, playing: null } : v));
      } else if (e.event === "recorder_failed") {
        // Show what stopped, and refresh the rest without clearing the words.
        setError(e.data.message);
        void call<RecorderCall>({ call: "recorder_view" }).then(
          (r) => {
            if (r !== null && typeof r === "object") setView(r as RecorderView);
          },
          () => undefined,
        );
      }
    });
  }, []);

  if (view === null) {
    return (
      <main class="recorder">
        {error !== null ? (
          <p class="error" role="alert">
            {error}
          </p>
        ) : (
          <p class="waiting" role="status">
            Getting ready…
          </p>
        )}
      </main>
    );
  }

  const now = view.recording;
  const allowed = view.consent === "allowed";
  const noMic = view.microphones.length === 0;
  const shown = now ? Math.max(seconds, now.seconds) : 0;

  return (
    <main class="recorder">
      <section class="deck" aria-label="Recorder">
        <p class="time" role="timer" aria-label={now ? `Recorded ${spoken(shown)}` : "Not recording"}>
          {clock(shown)}
        </p>
        <div
          class="meter"
          role="meter"
          aria-label="Microphone level"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={now && !now.paused ? level : 0}
        >
          <span style={{ width: `${now && !now.paused ? level : 0}%` }} />
        </div>
        {now ? (
          <p class="on" role="status">
            <span class="dot" aria-hidden="true" />
            {now.paused ? "Paused" : "Recording"}
          </p>
        ) : null}
        <div class="controls">
          {now ? (
            <>
              <button type="button" class="round quiet" onClick={() => void run({ call: "recorder_pause", args: { paused: !now.paused } })}>
                {now.paused ? "Resume" : "Pause"}
              </button>
              <button
                type="button"
                class="round stop"
                onClick={() => {
                  setLevel(0);
                  setSeconds(0);
                  void run({ call: "recorder_stop" });
                }}
              >
                Stop
              </button>
            </>
          ) : (
            <button
              type="button"
              class="round record"
              aria-disabled={!allowed || noMic ? "true" : undefined}
              onClick={() => {
                if (allowed && !noMic) void run({ call: "recorder_start" });
              }}
            >
              Record
            </button>
          )}
        </div>
        {noMic ? (
          <p class="note">No microphone found.</p>
        ) : (
          <label class="mic">
            <span>Microphone</span>
            <select
              value={view.microphone ?? ""}
              disabled={now !== null}
              onChange={(e) => {
                const id = e.currentTarget.value;
                void run({ call: "recorder_microphone", args: { id: id === "" ? null : id } });
              }}
            >
              <option value="">The computer's choice</option>
              {view.microphones.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}
                </option>
              ))}
            </select>
          </label>
        )}
      </section>

      {allowed ? null : <Ask denied={view.consent === "denied"} onAnswer={(allow) => void run({ call: "recorder_allow", args: { allow } })} />}

      {error !== null ? (
        <p class="error" role="alert">
          {error}
        </p>
      ) : null}
      {view.recovered.length > 0 ? (
        <p class="note" role="status">
          Kept after Voice recorder stopped unexpectedly: {view.recovered.join(", ")}.
        </p>
      ) : null}

      <section class="list" aria-labelledby="list-title">
        <h2 id="list-title">Recordings</h2>
        {view.recordings.length === 0 ? (
          <p class="note">Your recordings will be here, in the Recordings folder.</p>
        ) : (
          <ul>
            {view.recordings.map((r) => (
              <Line
                key={r.name}
                item={r}
                playing={view.playing}
                open={open === r.name}
                onOpen={() => setOpen(open === r.name ? null : r.name)}
                run={run}
              />
            ))}
          </ul>
        )}
      </section>
    </main>
  );
}

startApp(() => <Recorder />, { look: "light" });
