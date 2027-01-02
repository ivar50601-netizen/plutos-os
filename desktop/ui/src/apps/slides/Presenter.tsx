// The presenter view: the current slide, the next one, the speaker notes, a
// timer and End. Notes are text only: they are shown as a text node, so
// nothing typed into them is ever read as markup.
import { useEffect, useState } from "preact/hooks";
import { useShowKeys } from "./Present";
import { SlideView } from "./SlideView";
import type { Deck } from "./types";

const two = (n: number): string => String(n).padStart(2, "0");

/** `m:ss`, or `h:mm:ss` past an hour. */
export function clockText(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  return h > 0 ? `${h}:${two(m)}:${two(s)}` : `${m}:${two(s)}`;
}

export function Presenter({ deck, index, go, end }: { deck: Deck; index: number; go: (i: number) => void; end: () => void }) {
  useShowKeys(index, deck.slides.length, go, end);
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setSeconds((s) => s + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const slide = deck.slides[index];
  const next = deck.slides[index + 1];
  if (!slide) return null;
  return (
    <div class="presenter" data-testid="presenter">
      <div class="presenter-main">
        <h2 class="visually-hidden">Current slide</h2>
        <SlideView readable slide={slide} theme={deck.theme} label={`Current slide, ${index + 1} of ${deck.slides.length}`} />
      </div>
      <div class="presenter-side">
        <div class="presenter-next">
          <h2>Next</h2>
          {next ? <SlideView slide={next} theme={deck.theme} label="Next slide" /> : <p class="presenter-last">That was the last slide.</p>}
        </div>
        <div class="presenter-notes">
          <h2>Notes</h2>
          <p data-testid="notes">{slide.notes === "" ? "No notes for this slide." : slide.notes}</p>
        </div>
        <div class="presenter-bar">
          <span class="presenter-timer" role="timer" aria-label="Time so far">
            {clockText(seconds)}
          </span>
          <span aria-live="polite">
            {index + 1} / {deck.slides.length}
          </span>
          <button type="button" class="slides-key" onClick={() => go(Math.max(0, index - 1))} disabled={index === 0}>
            Back
          </button>
          <button type="button" class="slides-key" onClick={() => go(Math.min(deck.slides.length - 1, index + 1))} disabled={index >= deck.slides.length - 1}>
            Next
          </button>
          <button type="button" class="slides-go" onClick={end}>
            End
          </button>
        </div>
      </div>
    </div>
  );
}
