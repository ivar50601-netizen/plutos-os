// The slideshow: one slide filling the screen. Right arrow, Space, Enter, Page
// Down and Down go on; Left, Page Up, Backspace and Up go back; Home and End
// jump; Esc ends it. Enter and Space press a button that has the keyboard
// instead. The page never leaves this view by itself.
import { useLayoutEffect, useRef } from "preact/hooks";
import { SlideView } from "./SlideView";
import type { Deck } from "./types";

export type Step = "next" | "prev" | "first" | "last" | "end";

/** What a key means in a slideshow, or null for a key the show ignores. */
export function stepFor(key: string): Step | null {
  switch (key) {
    case "ArrowRight":
    case "ArrowDown":
    case "PageDown":
    case " ":
    case "Enter":
      return "next";
    case "ArrowLeft":
    case "ArrowUp":
    case "PageUp":
    case "Backspace":
      return "prev";
    case "Home":
      return "first";
    case "End":
      return "last";
    case "Escape":
      return "end";
    default:
      return null;
  }
}

/** The index after `step`, kept inside the deck. */
export function move(index: number, count: number, step: Exclude<Step, "end">): number {
  const last = Math.max(0, count - 1);
  switch (step) {
    case "next":
      return Math.min(last, index + 1);
    case "prev":
      return Math.max(0, index - 1);
    case "first":
      return 0;
    case "last":
      return last;
  }
}

/** True when the keyboard is on something Enter and Space press themselves. */
function pressesItself(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest('button, a[href], input, select, textarea, summary, [role="button"]') !== null;
}

/** Keys for a show or presenter view: calls `go` with the new index, `end` on Esc. */
export function useShowKeys(index: number, count: number, go: (i: number) => void, end: () => void): void {
  // The listener is added once and reads what is current from here. Adding it
  // again after each paint left a gap in which a key still used the old slide.
  const now = useRef({ index, count, go, end });
  now.current = { index, count, go, end };
  // Before the first paint: a key pressed in the first frame of the show is not lost.
  useLayoutEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const step = stepFor(e.key);
      if (!step) return;
      // Enter and Space press a focused button; they only turn the slide when none has the keyboard.
      if ((e.key === "Enter" || e.key === " ") && pressesItself(e.target)) return;
      e.preventDefault();
      const c = now.current;
      if (step === "end") {
        c.end();
        return;
      }
      // The slide this key went to is the one the next key starts from, even before the page has painted.
      const next = move(c.index, c.count, step);
      c.index = next;
      c.go(next);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

export function Present({ deck, index, go, end }: { deck: Deck; index: number; go: (i: number) => void; end: () => void }) {
  useShowKeys(index, deck.slides.length, go, end);
  const slide = deck.slides[index];
  if (!slide) return null;
  return (
    <div class="show" data-testid="slideshow">
      <div class="show-slide">
        <SlideView readable slide={slide} theme={deck.theme} label={`Slide ${index + 1} of ${deck.slides.length}`} />
      </div>
      <div class="show-count" aria-live="polite">
        {index + 1} / {deck.slides.length}
      </div>
    </div>
  );
}
