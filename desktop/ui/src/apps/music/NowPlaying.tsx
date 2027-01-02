// Now Playing, as drawn (PvMusic): the picture (from the song's own tags, when it has one)
// beside the tag text, the queue under them, and at the bottom the seek slider and the
// controls, Play / Pause in the middle. Tag text is drawn as text nodes, never markup.
import { useEffect, useState } from "preact/hooks";
import { appCall } from "@plutos/app/appbridge";
import { LineIcon } from "../../lib/LineIcon";
import { clock, NEXT_REPEAT, type PlayerState, REPEAT_WORDS, spoken, words } from "./types";

interface Props {
  player: PlayerState;
  /** The seek slider's place while it is being dragged (null when it is not). */
  dragging: number | null;
  onDrag(seconds: number | null): void;
  onPlayer(s: PlayerState): void;
  onError(text: string): void;
}

/** "4 songs, 16 minutes": the queue's length, in time only when all of it is here. */
function lengthWords({ queue, queue_total }: PlayerState): string {
  const total = Math.max(queue_total, queue.length);
  const songs = `${total.toLocaleString("en")} ${total === 1 ? "song" : "songs"}`;
  const minutes = Math.round(queue.reduce((n, s) => n + s.duration, 0) / 60);
  if (queue.length < total || minutes === 0) return songs;
  return `${songs}, ${minutes.toLocaleString("en")} ${minutes === 1 ? "minute" : "minutes"}`;
}

export function NowPlaying({ player, dragging, onDrag, onPlayer, onError }: Props) {
  const song = player.now;
  const [noArt, setNoArt] = useState(false);
  useEffect(() => setNoArt(false), [song?.id]);

  const send = (call: Parameters<typeof appCall>[0]) =>
    appCall(call).then(
      (r) => onPlayer(r as PlayerState),
      (e: unknown) => onError(words(e)),
    );

  const length = song?.duration ?? 0;
  const at = Math.min(dragging ?? player.position, length);
  const playing = player.status === "playing";

  return (
    <section class="mu-now" aria-label="Now playing">
      <div class="mu-hero">
        <div class="mu-art" aria-hidden="true">
          {song && !noArt ? <img src={song.art} alt="" width={108} height={108} onError={() => setNoArt(true)} /> : <span>♪</span>}
        </div>
        <div class="mu-meta">
          <h2 class="mu-now-title" dir="auto">
            {song ? song.title : "Nothing playing"}
          </h2>
          {song ? (
            <>
              <p class="mu-now-artist" dir="auto">
                {song.artist}
              </p>
              <p class="mu-now-album" dir="auto">
                {song.album}
              </p>
            </>
          ) : null}
        </div>
      </div>
      {player.queue.length > 0 ? (
        <div class="mu-queue">
          <div class="mu-queue-head">
            <h3>Up next</h3>
            <span>{lengthWords(player)}</span>
          </div>
          <ol aria-label="Queue">
            {player.queue.map((s, i) => (
              <li key={`${s.id}-${i}`} aria-current={i === player.index}>
                <span class="mu-song-title" dir="auto">
                  {s.title}
                </span>
                <span class="mu-song-sub" dir="auto">
                  {s.artist}
                </span>
                <span class="mu-song-len">{clock(s.duration)}</span>
              </li>
            ))}
          </ol>
        </div>
      ) : null}
      <div class="mu-player">
        <div class="mu-seek">
          <span class="mu-time">{clock(at)}</span>
          <input
            type="range"
            aria-label="Seek"
            aria-valuetext={`${spoken(at)} of ${spoken(length)}`}
            min={0}
            max={Math.max(length, 1)}
            step={1}
            value={at}
            disabled={!song}
            onInput={(e) => onDrag(Number((e.currentTarget as HTMLInputElement).value))}
            onChange={(e) => {
              const v = Number((e.currentTarget as HTMLInputElement).value);
              onDrag(null);
              send({ call: "music_seek", args: { seconds: v } });
            }}
          />
          <span class="mu-time">{clock(length)}</span>
        </div>
        <div class="mu-controls">
          <button
            type="button"
            class="mu-key mu-word"
            aria-label="Shuffle"
            aria-pressed={player.shuffle}
            onClick={() => send({ call: "music_shuffle", args: { on: !player.shuffle } })}
          >
            Shuffle
          </button>
          <button type="button" class="icon-tool" aria-label="Previous" disabled={!song} onClick={() => send({ call: "music_previous" })}>
            <LineIcon name="previous" size={18} />
          </button>
          <button
            type="button"
            class="mu-key mu-main"
            aria-label={playing ? "Pause" : "Play"}
            disabled={!song}
            onClick={() => send({ call: playing ? "music_pause" : "music_resume" })}
          >
            <LineIcon name={playing ? "pause" : "play"} size={20} />
          </button>
          <button type="button" class="icon-tool" aria-label="Next" disabled={!song} onClick={() => send({ call: "music_next" })}>
            <LineIcon name="next" size={18} />
          </button>
          <button
            type="button"
            class="mu-key mu-word"
            aria-label={REPEAT_WORDS[player.repeat]}
            onClick={() => send({ call: "music_repeat", args: { mode: NEXT_REPEAT[player.repeat] } })}
          >
            {REPEAT_WORDS[player.repeat]}
          </button>
        </div>
        <label class="mu-volume">
          <span>Volume</span>
          <input
            type="range"
            min={0}
            max={100}
            step={1}
            value={player.volume}
            aria-valuetext={`${player.volume} percent`}
            onChange={(e) => send({ call: "music_volume", args: { percent: Number((e.currentTarget as HTMLInputElement).value) } })}
          />
        </label>
      </div>
    </section>
  );
}
