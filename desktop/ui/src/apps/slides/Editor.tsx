// The editor: the list of slides on the left, the slide itself in the middle,
// written on as it is (SlideEdit), and its speaker notes underneath. Only what
// the format has: five fixed layouts and three themes, both chosen in the bar.
// No free-form drawing and no animations.
import { useRef } from "preact/hooks";
import { word } from "../office/words";
import { type Place, SlideEdit, type Write } from "./SlideEdit";
import { SlideView } from "./SlideView";
import {
  blankSlide,
  type Deck,
  MAX_SLIDES,
  runsText,
  type Slide,
} from "./types";

export interface EditorProps {
  deck: Deck;
  index: number;
  /** The deck as it is now, which may be newer than the one drawn. */
  now: () => Deck | null;
  /** Replaces the deck; `select` is the slide to show after. One step of undo,
   * or part of the last one when `typing` names the same text again soon. False
   * when it can't be changed now. */
  change: (deck: Deck, select?: number, typing?: string) => boolean;
  history: (redo: boolean) => void;
  select: (i: number) => void;
}

const withSlide = (deck: Deck, i: number, slide: Slide): Deck => ({
  ...deck,
  slides: deck.slides.map((s, j) => (j === i ? slide : s)),
});

/** The part of a step of undo that typing in the notes is; null for a paste or a new line. */
const notesKind = (e: InputEvent): string | null => {
  if (e.isComposing) return "notes.in";
  if (e.inputType === "insertText") return "notes.in";
  return e.inputType.startsWith("delete") ? "notes.out" : null;
};

export function Editor({ deck, index, now, change, history, select }: EditorProps) {
  const slide = deck.slides[index];
  const count = deck.slides.length;
  const edit: Write = (patch, kind) => {
    const d = now() ?? deck;
    const s = d.slides[index];
    return s ? change(withSlide(d, index, { ...s, ...patch }), undefined, kind === null ? undefined : `${index}.${kind}`) : false;
  };
  /** Where the keyboard goes on the next slide that is drawn. */
  const focus = useRef<Place | null>(null);
  // Another slide or layout is another set of texts. An undo that goes to
  // another slide takes the writing with it.
  const key = `${index}.${slide?.layout ?? ""}`;
  const drawn = useRef(key);
  if (drawn.current !== key) {
    drawn.current = key;
    const at = document.activeElement?.closest<HTMLElement>("[data-place]")?.dataset.place;
    if (at && focus.current === null) focus.current = at as Place;
  }
  const add = () => {
    if (count >= MAX_SLIDES) return;
    const slides = [...deck.slides];
    slides.splice(index + 1, 0, blankSlide());
    // It is written on next.
    if (change({ ...deck, slides }, index + 1)) focus.current = "title";
  };
  const duplicate = () => {
    if (!slide || count >= MAX_SLIDES) return;
    const slides = [...deck.slides];
    slides.splice(index + 1, 0, structuredClone(slide));
    change({ ...deck, slides }, index + 1);
  };
  const remove = () => {
    if (count <= 1) return;
    const slides = deck.slides.filter((_, i) => i !== index);
    change({ ...deck, slides }, Math.min(index, slides.length - 1));
  };
  const shift = (by: -1 | 1) => {
    const to = index + by;
    if (to < 0 || to >= count) return;
    const slides = [...deck.slides];
    const [moved] = slides.splice(index, 1);
    if (moved) slides.splice(to, 0, moved);
    change({ ...deck, slides }, to);
  };

  return (
    <div class="editor">
      <nav class="sorter" aria-label="Slides">
        <ol>
          {deck.slides.map((s, i) => (
            <li key={i}>
              <button
                type="button"
                class="sorter-item"
                data-pap-key={`slide.${i + 1}`}
                aria-current={i === index ? "true" : undefined}
                aria-label={word("slide", { n: i + 1, title: runsText(s.title) || word("emptySlide") })}
                onClick={() => select(i)}
              >
                <span class="sorter-n">{i + 1}</span>
                <span class="sorter-thumb">
                  <SlideView slide={s} theme={deck.theme} />
                </span>
              </button>
            </li>
          ))}
        </ol>
        <div class="sorter-bar">
          <button type="button" class="slides-key sorter-new" onClick={add} disabled={count >= MAX_SLIDES}>
            <span aria-hidden="true">+</span> New slide
          </button>
          <button type="button" class="slides-key" onClick={duplicate} disabled={count >= MAX_SLIDES}>
            Duplicate
          </button>
          <button type="button" class="slides-key" onClick={() => shift(-1)} disabled={index === 0}>
            Move up
          </button>
          <button type="button" class="slides-key" onClick={() => shift(1)} disabled={index >= count - 1}>
            Move down
          </button>
          <button type="button" class="slides-key" onClick={remove} disabled={count <= 1}>
            Delete
          </button>
        </div>
      </nav>
      {slide && (
        <section class="stage" aria-label={`Slide ${index + 1}`}>
          <SlideEdit key={key} slide={slide} theme={deck.theme} write={edit} focus={focus} history={history} />
          <label class="stage-notes-name" htmlFor="slide-notes">
            Notes
          </label>
          <textarea
            id="slide-notes"
            class="stage-notes"
            placeholder="For you. They never show on the slide."
            rows={3}
            value={slide.notes}
            onInput={(e) => edit({ notes: e.currentTarget.value }, notesKind(e as unknown as InputEvent))}
            data-testid="notes-field"
          />
        </section>
      )}
    </div>
  );
}
