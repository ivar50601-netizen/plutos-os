// The seven mixes, made on this device from the library's own tags (no model, no
// network). One press sends one music_play_mix to the host's engine; the page never
// goes through the assistant.
import { useEffect, useState } from "preact/hooks";
import { appCall } from "@plutos/app/appbridge";
import { type MixesReply, type MixTile, type PlayerState, words } from "./types";

interface Props {
  /** Changes when the scan has found more. */
  generation: number;
  onPlayer(s: PlayerState): void;
  onError(text: string): void;
}

export function Mixes({ generation, onPlayer, onError }: Props) {
  const [mixes, setMixes] = useState<MixTile[] | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    appCall({ call: "music_mixes" }).then(
      (r) => setMixes((r as MixesReply).mixes),
      (e: unknown) => onError(words(e)),
    );
  }, [generation, onError]);

  const play = (m: MixTile) => {
    if (busy) return;
    setBusy(true);
    appCall({ call: "music_play_mix", args: { mix: m.name } }).then(
      (r) => {
        setBusy(false);
        onPlayer(r as PlayerState);
      },
      (e: unknown) => {
        setBusy(false);
        onError(words(e));
      },
    );
  };

  if (mixes === null) return <p class="mu-hint">Making your mixes…</p>;
  return (
    <ul class="mu-mixes" aria-label="Mixes">
      {mixes.map((m) => (
        <li key={m.name}>
          <button
            type="button"
            class="mu-tile"
            data-mix={m.name}
            disabled={m.count === 0}
            aria-disabled={m.count === 0}
            onClick={() => play(m)}
          >
            <span class="mu-tile-title" dir="auto">
              {m.title}
            </span>
            <span class="mu-tile-n">{m.count === 0 ? "No songs yet" : m.count === 1 ? "1 song" : `${m.count.toLocaleString()} songs`}</span>
            <span class="mu-tile-note">{m.note}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}
