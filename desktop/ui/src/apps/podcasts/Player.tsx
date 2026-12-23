import { useEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { PodcastsPlayer } from "../../gen/apps/PodcastsPlayer";
import type { PodcastsShow } from "../../gen/apps/PodcastsShow";
import { Art, Glyph } from "./Art";
import { clock, minutes, spoken } from "./words";

const SPEEDS = [80, 90, 100, 110, 120, 130, 150, 175, 200];
const SLEEPS = [5, 10, 15, 30, 45, 60];

/** Seconds since the host last said how things stand. They are counted only while someone looks. */
function useGone(p: PodcastsPlayer): number {
  const told = useRef({ p, at: performance.now() });
  if (told.current.p !== p) told.current = { p, at: performance.now() };
  const [, again] = useState(0);
  const runs = p.play === "playing" || p.sleep_s !== null;
  useEffect(() => {
    let timer: number | undefined;
    const tick = () => {
      window.clearInterval(timer);
      if (!runs || document.hidden) return;
      timer = window.setInterval(() => again((n) => n + 1), 1000);
    };
    tick();
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [runs]);
  return (performance.now() - told.current.at) / 1000;
}

interface Props {
  player: PodcastsPlayer;
  show: PodcastsShow | undefined;
  send(call: AppCall): void;
}

export function Player({ player, show, send }: Props) {
  const [drag, setDrag] = useState<number | null>(null);
  const gone = useGone(player);
  const { length_s: length, sleep_s: sleep } = player;
  const on = player.play === "playing" ? (gone * player.speed) / 100 : 0;
  const at = Math.floor(drag ?? Math.min(player.position_s + on, length ?? Infinity));
  const held = player.play === "paused";
  const speeds = SPEEDS.includes(player.speed) ? SPEEDS : [...SPEEDS, player.speed].sort((a, b) => a - b);

  return (
    <section class="player" aria-label="Player">
      <Art show={show} name={player.show_name} />
      <div class="what">
        <p class="now" dir="auto">
          {player.title || "Untitled episode"}
        </p>
        <p class="from">
          <span dir="auto">{player.show_name}</span>
          <span role="status">{player.play === "waiting" ? " · Loading…" : ""}</span>
        </p>
      </div>
      <div class="keys">
        <button
          type="button"
          class="key"
          aria-label="Back 15 seconds"
          data-pap-key="podcasts.back"
          onClick={() => send({ call: "podcasts_skip", args: { seconds: -15 } })}
        >
          −15
        </button>
        <button
          type="button"
          class="key play"
          aria-label={held ? "Play" : "Pause"}
          data-pap-key="podcasts.play_pause"
          onClick={() => send({ call: held ? "podcasts_resume" : "podcasts_pause" })}
        >
          <Glyph of={held ? "play" : "pause"} />
        </button>
        <button
          type="button"
          class="key"
          aria-label="Forward 30 seconds"
          data-pap-key="podcasts.forward"
          onClick={() => send({ call: "podcasts_skip", args: { seconds: 30 } })}
        >
          +30
        </button>
      </div>
      <div class="seek">
        <span class="time">{clock(at)}</span>
        {length === null ? null : (
          <>
            <input
              type="range"
              aria-label="Place in the episode"
              aria-valuetext={`${spoken(at)} of ${spoken(length)}`}
              data-pap-key="podcasts.place"
              min={0}
              max={Math.max(length, 1)}
              step={1}
              value={at}
              onInput={(e) => setDrag(Number(e.currentTarget.value))}
              onChange={(e) => {
                setDrag(null);
                send({ call: "podcasts_seek", args: { seconds: Number(e.currentTarget.value) } });
              }}
            />
            <span class="time">{clock(length)}</span>
          </>
        )}
      </div>
      <div class="more">
        <label>
          <span>Speed</span>
          <select
            data-pap-key="podcasts.speed"
            value={player.speed}
            onChange={(e) => send({ call: "podcasts_speed", args: { percent: Number(e.currentTarget.value) } })}
          >
            {speeds.map((s) => (
              <option key={s} value={s}>
                {s / 100}×
              </option>
            ))}
          </select>
        </label>
        <label>
          <span>Stop after</span>
          <select
            data-pap-key="podcasts.sleep"
            value={sleep === null ? 0 : -1}
            onChange={(e) => send({ call: "podcasts_sleep", args: { minutes: Number(e.currentTarget.value) } })}
          >
            {sleep === null ? null : (
              <option value={-1} disabled>
                {minutes(Math.max(0, sleep - gone))}
              </option>
            )}
            <option value={0}>Never</option>
            {SLEEPS.map((m) => (
              <option key={m} value={m}>
                {m === 60 ? "1 hour" : `${m} minutes`}
              </option>
            ))}
          </select>
        </label>
      </div>
      {player.problem === null ? null : (
        <p class="error" role="alert">
          {player.problem}
        </p>
      )}
    </section>
  );
}
