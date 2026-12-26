// The editor: the slide sorter on the left, one slide's fields in the middle
// and its speaker notes underneath. Only what the format has: five fixed
// layouts and three themes, both chosen in the bar. No free-form drawing and no animations.
import { word } from "../office/words";
import { SlideView } from "./SlideView";
import {
  blankSlide,
  type Deck,
  MAX_SLIDES,
  paragraphsFrom,
  paragraphsText,
  runsText,
  type Slide,
  titleFrom,
} from "./types";

export interface EditorProps {
  deck: Deck;
  index: number;
  /** Replaces the deck (one undo-worthy change); `select` is the slide to show after. */
  change: (deck: Deck, select?: number) => void;
  select: (i: number) => void;
}

const withSlide = (deck: Deck, i: number, slide: Slide): Deck => ({
  ...deck,
  slides: deck.slides.map((s, j) => (j === i ? slide : s)),
});

export function Editor({ deck, index, change, select }: EditorProps) {
  const slide = deck.slides[index];
  const count = deck.slides.length;
  const edit = (patch: Partial<Slide>) => {
    if (slide) change(withSlide(deck, index, { ...slide, ...patch }));
  };
  const add = () => {
    if (count >= MAX_SLIDES) return;
    const slides = [...deck.slides];
    slides.splice(index + 1, 0, blankSlide());
    change({ ...deck, slides }, index + 1);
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
                  <SlideView slide={s} theme={deck.theme} label="" />
                </span>
              </button>
            </li>
          ))}
        </ol>
        <div class="sorter-bar">
          <button type="button" class="slides-key" onClick={add} disabled={count >= MAX_SLIDES}>
            Add slide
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
          <div class="stage-preview">
            <SlideView slide={slide} theme={deck.theme} />
          </div>
          <div class="stage-fields">
            <label class="field">
              Title
              <input type="text" value={runsText(slide.title)} onInput={(e) => edit({ title: titleFrom(e.currentTarget.value, slide.title) })} />
            </label>
            {slide.layout !== "Section" && slide.layout !== "Picture" && (
              <label class="field">
                {slide.layout === "Title" ? "Subtitle" : slide.layout === "TwoColumn" ? "Left column (one point a line)" : "Text (one point a line)"}
                <textarea rows={5} value={paragraphsText(slide.body)} onInput={(e) => edit({ body: paragraphsFrom(e.currentTarget.value, slide.body) })} />
              </label>
            )}
            {slide.layout === "TwoColumn" && (
              <label class="field">
                Right column (one point a line)
                <textarea rows={5} value={paragraphsText(slide.right)} onInput={(e) => edit({ right: paragraphsFrom(e.currentTarget.value, slide.right) })} />
              </label>
            )}
            <label class="field">
              Speaker notes (text only, never shown on the slide)
              <textarea rows={4} value={slide.notes} onInput={(e) => edit({ notes: e.currentTarget.value })} data-testid="notes-field" />
            </label>
          </div>
        </section>
      )}
    </div>
  );
}
