// The Video player's controls. The window draws the film itself, under this page.
import type { ComponentChildren } from "preact";
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { Icon } from "@plutos/app/components/Icon";
import { startApp } from "@plutos/app";
import type { AppCall } from "../../gen/apps/AppCall";
import type { VideoEvent } from "../../gen/apps/VideoEvent";
import type { VideoView } from "../../gen/apps/VideoView";
import { followContrast } from "../../lib/a11y";
import { clock } from "../music/types";
import "./video.css";

const STEP = 10_000;
const MINUTE = 60_000;
const VOLUME_STEP = 5;
const SPEEDS = [50, 75, 100, 125, 150, 175, 200];
/** How long the controls stay over a film when nothing is touched. */
const STAY_MS = 3_000;
/** A keyboard's play key: WebKitGTK gives it the first name. */
const PLAY_KEYS = ["MediaPlay", "MediaPlayPause"];
/** What a key held down does only once. */
const ONCE = [" ", "k", ...PLAY_KEYS, "m", "f", "F11", "s"];

/** "1 hour 2 minutes 5 seconds", of milliseconds. */
function spoken(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const parts: [number, string][] = [
    [Math.floor(s / 3600), "hour"],
    [Math.floor((s % 3600) / 60), "minute"],
    [s % 60, "second"],
  ];
  const some = parts.filter(([n]) => n > 0);
  return (some.length > 0 ? some : parts.slice(2)).map(([n, unit]) => `${n} ${unit}${n === 1 ? "" : "s"}`).join(" ");
}

const times = (speed: number) => `${speed / 100}×`;

const ICONS = {
  play: "M8 5.5v13l10.5-6.5z",
  pause: "M8.5 6v12M15.5 6v12",
  back: "M11.5 6l-6 6 6 6M18.5 6l-6 6 6 6",
  forward: "M5.5 6l6 6-6 6M12.5 6l6 6-6 6",
  fill: "M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5",
  shrink: "M4 9h5V4M20 9h-5V4M4 15h5v5M20 15h-5v5",
} as const;

function Sign({ name }: { name: keyof typeof ICONS }) {
  return (
    <svg
      width={20}
      height={20}
      viewBox="0 0 24 24"
      fill={name === "play" ? "currentColor" : "none"}
      stroke="currentColor"
      stroke-width={name === "pause" ? 4 : 2}
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d={ICONS[name]} />
    </svg>
  );
}

interface KeyProps {
  label: string;
  /** Its keys, as aria-keyshortcuts has them; the first one shows under the pointer. */
  keys?: string;
  main?: boolean;
  disabled?: boolean;
  onClick(): void;
  children: ComponentChildren;
}

function Key({ label, keys, main, disabled, onClick, children }: KeyProps) {
  const first = keys?.split(" ")[0]?.replace("Arrow", "");
  return (
    <button
      type="button"
      class={main ? "key main" : "key"}
      aria-label={label}
      aria-keyshortcuts={keys}
      title={first ? `${label} (${first})` : label}
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

/** What the person set and the player hasn't answered yet. */
interface Mine {
  set: Partial<VideoView>;
}

function Video() {
  const [view, setView] = useState<VideoView | null>(null);
  /** Why the host refused something. */
  const [refused, setRefused] = useState<string | null>(null);
  /** The note the person has put away. */
  const [read, setRead] = useState<string | null>(null);
  const [said, setSaid] = useState("");
  const [shown, setShown] = useState(true);

  // What a key acts on: a second one can come before the page is drawn again.
  const live = useRef<VideoView | null>(null);
  const heard = useRef<VideoView | null>(null);
  const mine = useRef(new Map<string, Mine>());
  const strip = useRef<HTMLElement>(null);
  const seekBar = useRef<HTMLInputElement>(null);
  const timer = useRef(0);
  const stay = useRef(true);
  const picking = useRef<"" | "pointer" | "keys">("");
  const choosing = useRef(false);
  const lastTrack = useRef(0);

  const update = useCallback((next: VideoView) => {
    live.current = next;
    setView(next);
  }, []);

  /** What the player says holds, but for what it hasn't answered yet. */
  const hear = useCallback(
    (next: VideoView) => {
      heard.current = next;
      if (next.status === "opening") lastTrack.current = 0;
      if (next.track !== null) lastTrack.current = next.track;
      if (["opening", "failed", "empty"].includes(next.status)) mine.current.clear();
      update(Object.assign({ ...next }, ...[...mine.current.values()].map((m) => m.set)) as VideoView);
    },
    [update],
  );

  /** Whether it was done. */
  const send = useCallback(
    (call: AppCall) =>
      appCall(call).then(
        () => true,
        (e: unknown) => {
          setRefused(e instanceof Error ? e.message : String(e));
          return false;
        },
      ),
    [],
  );

  /** Shows `set` at once; only the answer to the newest `call` of its kind ends that. */
  const ask = (call: AppCall, set: Partial<VideoView>) => {
    if (!live.current) return;
    const [now, before] = [{ set }, heard.current];
    mine.current.delete(call.call); // so that it comes last
    mine.current.set(call.call, now);
    update({ ...live.current, ...set });
    void send(call).then((done) => {
      if (mine.current.get(call.call) !== now) return;
      mine.current.delete(call.call);
      if (heard.current && (!done || heard.current !== before)) hear(heard.current);
    });
  };

  const wake = useCallback(() => {
    setShown(true);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      const keyboard = strip.current?.querySelector(":focus-visible");
      if (!stay.current && !picking.current && !keyboard) setShown(false);
    }, STAY_MS);
  }, []);

  useEffect(() => {
    const stop = onHostEvent((e) => {
      const event = e as VideoEvent | null;
      if (event?.event === "video") hear(event.data);
      if (event?.event === "video_at" && heard.current) hear({ ...heard.current, at: event.data.at });
    });
    void appCall({ call: "video_state" }).then((v) => {
      // An event that is here already knows better.
      if (!heard.current) hear(v as VideoView);
    });
    return stop;
  }, [hear]);

  const status = view?.status ?? "empty";
  const film = status !== "empty" && status !== "failed";
  const ready = film && status !== "opening";
  const playing = status === "playing";
  const words = film ? (view?.words ?? null) : null;
  const note = words && words.title !== read ? words : null;
  const resumed = ready ? (view?.resumed ?? null) : null;

  const held = !playing || note !== null || refused !== null;
  stay.current = held;
  useEffect(wake, [held, wake]);

  useEffect(() => {
    setRefused(null);
    setRead(null);
  }, [status === "opening"]);
  const before = useRef<{ from: number | null; title?: string }>({ from: null });
  useEffect(() => {
    const fresh = [
      resumed !== null && resumed !== before.current.from ? `Carrying on from ${spoken(resumed)}.` : "",
      note && note.title !== before.current.title ? `${note.title}. ${note.detail}` : "",
    ].filter(Boolean);
    before.current = { from: resumed, title: note?.title };
    if (fresh.length > 0) setSaid(fresh.join(" "));
  }, [resumed, note?.title]);

  // The subtitles go above the controls, and down when those are gone.
  useEffect(() => {
    const bar = strip.current;
    if (!bar) return;
    let told = -1;
    const tell = () => {
      const covers = shown ? Math.min(100, Math.ceil((bar.offsetHeight / window.innerHeight) * 100)) : 0;
      if (covers !== told) void send({ call: "video_controls", args: { covers } });
      told = covers;
    };
    const watch = new ResizeObserver(tell);
    watch.observe(bar);
    watch.observe(document.documentElement);
    tell();
    return () => watch.disconnect();
  }, [film, shown, send]);

  useEffect(() => {
    let [x, y] = [-1, -1];
    const moved = (e: PointerEvent) => {
      // WebKit also says so when the page changed under a pointer at rest.
      if (e.screenX === x && e.screenY === y) return;
      [x, y] = [e.screenX, e.screenY];
      if (!(e.target instanceof HTMLSelectElement)) {
        // A list opened with the pointer and left again gives the keyboard back to the film.
        if (picking.current === "pointer" && document.activeElement instanceof HTMLSelectElement) document.activeElement.blur();
        picking.current = "";
      }
      wake();
    };
    window.addEventListener("pointermove", moved);
    window.addEventListener("pointerdown", wake);
    window.addEventListener("focusin", wake);
    window.addEventListener("focusout", wake);
    return () => {
      window.removeEventListener("pointermove", moved);
      window.removeEventListener("pointerdown", wake);
      window.removeEventListener("focusin", wake);
      window.removeEventListener("focusout", wake);
    };
  }, [wake]);

  const open = () => {
    if (choosing.current) return;
    choosing.current = true;
    void send({ call: "video_open" }).then(() => {
      choosing.current = false;
    });
  };

  const toggle = () => {
    const v = live.current;
    if (!v || !ready) return;
    const on = v.status !== "playing";
    setSaid(on ? "Playing" : "Paused");
    ask({ call: "video_play", args: { on } }, { status: on ? "playing" : "paused" });
  };

  const seek = (to: number) => {
    const v = live.current;
    if (!v?.can_seek) return;
    const at = Math.round(Math.min(Math.max(to, 0), v.length ?? to));
    if (document.activeElement !== seekBar.current) setSaid(spoken(at));
    ask({ call: "video_seek", args: { at } }, { at, resumed: null });
  };
  const skip = (by: number) => seek((live.current?.at ?? 0) + by);

  const loud = (percent: number) => {
    const volume = Math.min(Math.max(percent, 0), 100);
    ask({ call: "video_volume", args: { percent: volume } }, { volume, muted: false });
  };

  const mute = () => {
    const v = live.current;
    if (!v) return;
    setSaid(v.muted ? "Sound on" : "Muted");
    ask({ call: "video_mute", args: { on: !v.muted } }, { muted: !v.muted });
  };

  const speed = (percent: number | undefined) => {
    const v = live.current;
    if (!v?.can_seek || percent === undefined) return;
    setSaid(`Speed ${times(percent)}`);
    ask({ call: "video_speed", args: { percent } }, { speed: percent });
  };

  const subtitles = (track: number | null) => {
    const labels = live.current?.subtitles ?? [];
    if (labels.length === 0) return setSaid("This video has no subtitles");
    setRefused(null);
    setSaid(track === null ? "Subtitles off" : `Subtitles: ${labels[track] ?? ""}`);
    ask({ call: "video_subtitles", args: { track } }, { track });
  };

  const fullScreen = (on: boolean) => void send({ call: "video_full_screen", args: { on } });

  const keys = (e: KeyboardEvent) => {
    wake();
    const v = live.current;
    const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    if (!v || e.altKey || e.metaKey) return;
    if (e.ctrlKey) {
      if (key !== "o") return;
      e.preventDefault();
      return open();
    }
    const target = e.target;
    const slider = target instanceof HTMLInputElement ? target.name : "";
    const itsOwn =
      (target instanceof HTMLSelectElement && !["F11", "Escape", ...PLAY_KEYS].includes(key)) ||
      (target instanceof HTMLButtonElement && key === " ") ||
      (slider === "volume" && /^(Arrow|Page|Home)/.test(key));
    if (itsOwn) return;
    const louder = (by: number) => {
      loud(v.volume + by);
      setSaid(`Volume ${live.current?.volume ?? 0}%`);
    };
    const inFilm: Record<string, () => void> = {
      " ": toggle,
      k: toggle,
      ...Object.fromEntries(PLAY_KEYS.map((k) => [k, toggle])),
      ArrowRight: () => skip(STEP),
      ArrowLeft: () => skip(-STEP),
      ArrowUp: () => (slider === "seek" ? skip(STEP) : louder(VOLUME_STEP)),
      ArrowDown: () => (slider === "seek" ? skip(-STEP) : louder(-VOLUME_STEP)),
      PageUp: () => skip(MINUTE),
      PageDown: () => skip(-MINUTE),
      Home: () => seek(0),
      m: mute,
      s: () => subtitles(v.track === null ? Math.min(lastTrack.current, v.subtitles.length - 1) : null),
      "+": () => speed(SPEEDS.find((s) => s > v.speed)),
      "=": () => speed(SPEEDS.find((s) => s > v.speed)),
      "-": () => speed(SPEEDS.findLast((s) => s < v.speed)),
    };
    const anywhere: Record<string, () => void> = {
      f: () => fullScreen(!v.full_screen),
      F11: () => fullScreen(!v.full_screen),
      ...(v.full_screen ? { Escape: () => fullScreen(false) } : {}),
    };
    const act = anywhere[key] ?? (film ? inFilm[key] : undefined);
    if (!act) return;
    e.preventDefault();
    if (!e.repeat || !ONCE.includes(key)) act();
  };
  const onKeys = useRef(keys);
  onKeys.current = keys;
  useEffect(() => {
    const listen = (e: KeyboardEvent) => onKeys.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  if (!view) return null;

  const alert = refused ? (
    <p class="note" role="alert">
      <span>{refused}</span>
      <button type="button" class="word" onClick={() => setRefused(null)}>
        OK
      </button>
    </p>
  ) : null;

  if (!film) {
    const failed = view.words;
    return (
      <main class="start">
        <div class="about">
          {failed ? (
            <>
              {view.name ? (
                <p class="file" dir="auto">
                  {view.name}
                </p>
              ) : null}
              <div role="alert">
                <h1>{failed.title}</h1>
                <p>{failed.detail}</p>
              </div>
            </>
          ) : (
            <>
              <h1>Play a video</h1>
              <p>Open one here, or double-click it in Files. If its subtitles are in a file next to it, they show too.</p>
            </>
          )}
          <div class="choices">
            {failed?.get_player ? (
              <Button primary onClick={() => void send({ call: "video_get_player" })}>
                Get VLC
              </Button>
            ) : null}
            <Button primary={!failed?.get_player} onClick={open}>
              {failed ? "Open another video…" : "Open a video…"}
            </Button>
            {view.full_screen ? <Button onClick={() => fullScreen(false)}>Leave full screen</Button> : null}
          </div>
          {alert}
        </div>
      </main>
    );
  }

  const length = view.length ?? 0;
  const at = view.at;
  const speeds = SPEEDS.includes(view.speed) ? SPEEDS : [...SPEEDS, view.speed].sort((a, b) => a - b);
  // A list that may be open keeps the controls up.
  const list = {
    onPointerDown: () => {
      picking.current = "pointer";
    },
    onKeyDown: () => {
      picking.current = "keys";
    },
    onBlur: () => {
      picking.current = "";
    },
  };
  const picked = (e: { currentTarget: HTMLSelectElement }) => {
    if (picking.current === "pointer") e.currentTarget.blur();
    picking.current = "";
    wake();
  };
  const letGo = (e: { currentTarget: HTMLElement }) => e.currentTarget.blur();

  return (
    <main class="film" data-status={status} data-shown={shown}>
      <h1 class="sr" dir="auto">
        {view.name}
      </h1>
      <div
        class="picture"
        onClick={(e) => {
          toggle();
          if (e.detail === 2) fullScreen(!view.full_screen);
        }}
      />
      {status === "opening" ? (
        <p class="opening" role="status" dir="auto">
          Opening {view.name}…
        </p>
      ) : null}
      <section
        class="strip"
        aria-label="Controls"
        ref={strip}
        onMouseDown={(e) => {
          // The keyboard stays with the film: Space after a click plays or pauses.
          if (e.target instanceof Element && e.target.closest("button")) e.preventDefault();
        }}
      >
        {alert}
        {note ? (
          <div class="note">
            <p>
              <strong>{note.title}.</strong> {note.detail}
            </p>
            {note.get_player ? (
              <button type="button" class="word" onClick={() => void send({ call: "video_get_player" })}>
                Get VLC
              </button>
            ) : null}
            <button type="button" class="word" onClick={() => setRead(note.title)}>
              OK
            </button>
          </div>
        ) : null}
        {resumed !== null ? (
          <div class="note">
            <p>Carrying on from {clock(resumed / 1000)}</p>
            <button type="button" class="word" onClick={() => seek(0)}>
              Start from the beginning
            </button>
          </div>
        ) : null}
        <div class="row">
          <span class="at">{clock(at / 1000)}</span>
          <input
            type="range"
            name="seek"
            class="seek"
            ref={seekBar}
            aria-label="Place in the video"
            aria-valuetext={length ? `${spoken(at)} of ${spoken(length)}` : spoken(at)}
            min={0}
            max={Math.max(length, 1)}
            step={1}
            value={at}
            disabled={!view.can_seek || !length}
            onInput={(e) => seek(Number(e.currentTarget.value))}
            onPointerUp={letGo}
          />
          {length ? <span class="at">{clock(length / 1000)}</span> : null}
        </div>
        <div class="row">
          <Key
            main
            label={playing ? "Pause" : status === "ended" ? "Play again" : "Play"}
            keys="Space K"
            disabled={!ready}
            onClick={toggle}
          >
            <Sign name={playing ? "pause" : "play"} />
          </Key>
          <Key label="Back 10 seconds" keys="ArrowLeft" disabled={!view.can_seek} onClick={() => skip(-STEP)}>
            <Sign name="back" />
          </Key>
          <Key label="Forward 10 seconds" keys="ArrowRight" disabled={!view.can_seek} onClick={() => skip(STEP)}>
            <Sign name="forward" />
          </Key>
          <Key label={view.muted ? "Sound on" : "Mute"} keys="M" onClick={mute}>
            <Icon name={view.muted ? "muted" : "volume"} size={20} />
          </Key>
          <input
            type="range"
            name="volume"
            class="volume"
            aria-label="Volume"
            aria-valuetext={`${view.volume}%${view.muted ? ", muted" : ""}`}
            min={0}
            max={100}
            step={VOLUME_STEP}
            value={view.volume}
            onInput={(e) => loud(Number(e.currentTarget.value))}
            onPointerUp={letGo}
          />
          <span class="gap" />
          {view.subtitles.length > 0 ? (
            <label class="list">
              Subtitles
              <select
                {...list}
                aria-label="Subtitles"
                aria-keyshortcuts="S"
                value={view.track ?? "off"}
                onChange={(e) => {
                  const chosen = e.currentTarget.value;
                  picked(e);
                  subtitles(chosen === "off" ? null : Number(chosen));
                }}
              >
                <option value="off">Off</option>
                {view.subtitles.map((label, i) => (
                  <option key={i} value={i}>
                    {label}
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          <label class="list">
            Speed
            <select
              {...list}
              aria-label="Speed"
              value={view.speed}
              disabled={!view.can_seek}
              onChange={(e) => {
                speed(Number(e.currentTarget.value));
                picked(e);
              }}
            >
              {speeds.map((s) => (
                <option key={s} value={s}>
                  {times(s)}
                </option>
              ))}
            </select>
          </label>
          <button type="button" class="word" aria-keyshortcuts="Control+O" title="Open another video (Ctrl+O)" onClick={open}>
            Open…
          </button>
          <Key label={view.full_screen ? "Leave full screen" : "Full screen"} keys="F F11" onClick={() => fullScreen(!view.full_screen)}>
            <Sign name={view.full_screen ? "shrink" : "fill"} />
          </Key>
        </div>
      </section>
      <p class="sr" role="status">
        {said}
      </p>
    </main>
  );
}

const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: string; data?: { high?: boolean } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});

startApp(() => <Video />, { look: "light" });
