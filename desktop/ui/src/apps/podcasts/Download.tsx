import { useEffect, useRef } from "preact/hooks";
import type { PodcastsDownload } from "../../gen/apps/PodcastsDownload";
import { fmtSize } from "../files/words";

/** How far a download is, or why it stopped. */
export function Getting({ d, title, onAgain }: { d: PodcastsDownload; title: string; onAgain(): void }) {
  const { on, done, size, problem, held } = d;
  const far = !on ? "Waiting for its turn" : size === null ? `${fmtSize(done)} so far` : `${fmtSize(done)} of ${fmtSize(size)}`;
  return (
    <div class="getting">
      {on && size !== null ? <progress aria-label={`Download of ${title}`} value={done} max={size} /> : null}
      {problem === null ? <span class="facts">{far}</span> : null}
      <p class={problem === null ? undefined : held ? "facts" : "error"} role="status">
        {problem}
      </p>
      {problem === null ? null : (
        <button
          type="button"
          class="quiet"
          aria-label={held ? `Download ${title} now` : `Try again to download ${title}`}
          onClick={onAgain}
        >
          {held ? "Download now" : "Try again"}
        </button>
      )}
    </div>
  );
}

interface AskProps {
  name: string;
  text: string;
  no: string;
  yes: string;
  onAnswer(yes: boolean): void;
}

/** A question in an episode's row. */
export function AskFirst({ name, text, no: keep, yes, onAnswer }: AskProps) {
  const no = useRef<HTMLButtonElement>(null);
  useEffect(() => no.current?.focus(), []);
  return (
    <div
      class="ask"
      role="alertdialog"
      aria-label={name}
      onKeyDown={(e) => e.key === "Escape" && onAnswer(false)}
    >
      <p>{text}</p>
      <div class="line">
        <button ref={no} type="button" class="quiet" onClick={() => onAnswer(false)}>
          {keep}
        </button>
        <button type="button" class="quiet" onClick={() => onAnswer(true)}>
          {yes}
        </button>
      </div>
    </div>
  );
}
