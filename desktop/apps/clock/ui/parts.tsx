// What Clock's pages are made of.
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ClockCall } from "./gen/ClockCall";
import { Button } from "@plutos/app/components/Button";
import type { Clock, Gone } from "./state";

/** Draws again when its result is called. */
function useAgain(): () => void {
  const [, set] = useState(0);
  return () => set((n) => n + 1);
}

/** Draws again after `wait` ms, null for never: what counts on from a view knows when it next looks
 * different, so nothing adds up to a drift. */
export function useNext(wait: number | null) {
  const again = useAgain();
  useLayoutEffect(() => {
    if (wait === null) return undefined;
    const id = setTimeout(again, wait);
    return () => clearTimeout(id);
  });
}

/** Room for the ring around what has the keyboard, which isn't part of it. */
const RING = 6;

/** One of the three pages: what scrolls, and what stays at the bottom. */
export function Page({ title, foot, children }: { title: string; foot: ComponentChildren; children: ComponentChildren }) {
  const shown = useRef<HTMLDivElement>(null);
  // WebKit scrolls what gets the keyboard only up to the edge, so its ring would be cut off there. Once
  // it has done that, before the next frame, a little more.
  const reveal = (e: FocusEvent) => {
    const el = e.target as HTMLElement;
    const box = shown.current;
    if (!box || el === box) return;
    requestAnimationFrame(() => {
      if (document.activeElement !== el) return;
      const view = box.getBoundingClientRect();
      const at = el.getBoundingClientRect();
      if (at.height + 2 * RING > view.height) return;
      if (at.top - RING < view.top) box.scrollTop -= view.top - (at.top - RING);
      else if (at.bottom + RING > view.bottom) box.scrollTop += at.bottom + RING - view.bottom;
    });
  };
  const [alone, setAlone] = useState(false);
  const again = useAgain();
  useEffect(() => {
    window.addEventListener("resize", again);
    return () => window.removeEventListener("resize", again);
  }, []);
  // With nothing in it that takes the keyboard, it takes it itself when there is more than fits.
  useLayoutEffect(() => {
    const el = shown.current;
    if (el) setAlone(el.scrollHeight > el.clientHeight && !el.querySelector("button, input"));
  });
  return (
    <>
      <h1 class="sr-only" tabIndex={-1} data-at="page">
        {title}
      </h1>
      <div
        class="shown"
        ref={shown}
        tabIndex={alone ? 0 : undefined}
        role={alone ? "group" : undefined}
        aria-label={alone ? title : undefined}
        onFocusIn={reveal}
      >
        {children}
      </div>
      {foot && <div class="foot">{foot}</div>}
    </>
  );
}

/** About how wide a text is, in its own size. */
export function ems(text: string): number {
  return [...text].reduce((sum, c) => sum + (/\d/.test(c) ? 0.63 : /[a-z]/i.test(c) ? 0.8 : 0.3), 0);
}

/** "9:48 PM", with the half of the day small behind it. */
export function Time({ text }: { text: string }) {
  const [digits, half] = text.split(" ");
  return (
    <>
      {digits}
      {half && <span class="half"> {half}</span>}
    </>
  );
}

/** The large time at the top of a page. */
export function Figures({ text, timer }: { text: string; timer?: boolean }) {
  return (
    <p class="figures" role={timer ? "timer" : undefined} style={{ "--ems": String(ems(text)) }}>
      <Time text={text} />
    </p>
  );
}

/** What a row says: its time, if it has one, its name, and what there is to say under that. A city
 * whose time this computer doesn't know has a dash, and the words under its name say why. */
export function RowText({ time, name, more }: { time?: string; name: string; more?: string }) {
  return (
    <>
      {time !== undefined && (
        <span class="row-time">{time === "" ? <span aria-hidden="true">—</span> : <Time text={time} />}</span>
      )}{" "}
      <span class="row-words">
        <span class="row-name" dir="auto">
          {name}
        </span>{" "}
        {more !== undefined && <span class="row-more">{more}</span>}
      </span>
    </>
  );
}

/** What the host refused, said where it was asked. `words` is what the page itself can't take. */
export function Words({ clock, at, words }: { clock: Clock; at: string; words?: string }) {
  return (
    <p class="words" role="alert">
      {words ?? (clock.refusal?.at === at ? clock.refusal.words : "")}
    </p>
  );
}

/** Where something stood that was just taken away. */
export function GoneRow({ clock, gone }: { clock: Clock; gone: Gone }) {
  return (
    <li class="row off">
      <div class="row-text">
        <RowText time={gone.time} name={gone.name} more={gone.word} />
      </div>
      <Button class="next" data-at="undo" aria-label={`Undo: ${gone.name}, ${gone.word}`} onClick={() => clock.putBack(gone)}>
        Undo
      </Button>
      <Words clock={clock} at="undo" />
    </li>
  );
}

/** Whether this row was just added. It is brought into sight then, and said, since the keyboard stays
 * where the person is. */
export function useAdded(clock: Clock, kind: "ring" | "city", id: number, words: string) {
  const row = useRef<HTMLLIElement>(null);
  const { added } = clock.undo;
  const mine = added?.kind === kind && added.id === id;
  useEffect(() => {
    if (!mine) return;
    row.current?.scrollIntoView({ block: "nearest" });
    clock.speak(`Added: ${words}`);
  }, [mine]);
  return { row, added: mine };
}

/** Takes back what was just added; `then` has the keyboard after that. */
export function UndoAdded({ clock, at, call, then }: { clock: Clock; at: string; call: ClockCall; then: string }) {
  return (
    <Button class="next" onClick={() => clock.takeBack(at, call, then)}>
      Undo
    </Button>
  );
}

export function Switch({ label, on, off, papKey, onChange }: { label: string; on: boolean; off?: boolean; papKey?: string; onChange(on: boolean): void }) {
  return (
    <button
      type="button"
      role="switch"
      class="switch"
      aria-label={label}
      aria-checked={on ? "true" : "false"}
      aria-disabled={off ? "true" : undefined}
      data-pap-key={papKey}
      onClick={() => {
        if (!off) onChange(!on);
      }}
    />
  );
}
