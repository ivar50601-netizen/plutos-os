// The slide being written: the same shape, type and line breaks as in the show
// (SlideView), with an editor in each place that holds text (slideText.ts).
// The small toolbar above it is there while something is being written.
//
// In the show a slide is cut off at its bottom edge. Here it grows instead, so
// nothing that is typed gets out of sight, and a line shows where it ends.
import { EditorState, Selection } from "prosemirror-state";
import { EditorView } from "prosemirror-view";
import type { ComponentChildren, RefObject } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { Run } from "../docs/schema";
import { BarKey, focusBar } from "../office/EditorBar";
import { word } from "../office/words";
import { type Format, formatOn, insertText, isBlank, kindOf, plugins, setFormat, setText, type Shape, showLines, SlideText } from "./slideText";
import { assetUrl, PALETTE, type Slide, type Theme } from "./types";

/** The places of a slide that hold text, by their names in the deck. */
export type Place = "title" | "body" | "right";
/** `kind`: letters of the same kind typed without a pause are one step of undo. */
export type Write = (patch: Partial<Slide>, kind: string | null) => boolean;

const NOT_SHOWN = "Some text doesn't fit on this slide. What is below the line is cut off when you present.";
const FIRST_LINE = "Only the first line of the subtitle shows when you present. A PowerPoint or PDF copy has all of them.";

const NONE: Run[][] = [];
/** The same lines, not only lines that read the same. */
const same = (a: Run[][], b: Run[][]): boolean => a === b || (a.length === b.length && a.every((l, i) => l === b[i]));

interface TextProps {
  place: Place;
  shape: Shape;
  /** Its name, and the faint word in it while it is empty. */
  label: string;
  lines: Run[][];
  /** Takes the new lines; false when the deck can't be changed now. */
  write(lines: Run[][], kind: "in" | "out" | null): boolean;
  views: RefObject<Partial<Record<Place, EditorView>>>;
  /** Something the toolbar shows may have changed. */
  onState(): void;
  next(from: Place): void;
  tools(): void;
  history(redo: boolean): void;
}

function SlideTextBox(p: TextProps) {
  const host = useRef<HTMLDivElement>(null);
  const text = useRef(new SlideText(p.shape)).current;
  /** The lines the editor shows: its own changes come back as these. */
  const shown = useRef(p.lines);
  const now = useRef(p);
  now.current = p;

  useLayoutEffect(() => {
    const el = host.current;
    if (!el) return;
    const doc = text.doc(shown.current);
    text.remember(doc, shown.current);
    const view = new EditorView(el, {
      state: EditorState.create({
        doc,
        plugins: plugins(text, { next: () => now.current.next(p.place), leave: focusBar, tools: () => now.current.tools() }),
      }),
      attributes: (state) => ({
        role: "textbox",
        "aria-label": p.label,
        "aria-multiline": p.shape === "line" ? "false" : "true",
        "aria-placeholder": p.label,
        "data-place": p.place,
        spellcheck: "false",
        ...(isBlank(state.doc) ? { "data-hint": p.label } : {}),
      }),
      dispatchTransaction(tr) {
        const next = view.state.apply(tr);
        if (tr.docChanged) {
          const lines = text.lines(next.doc);
          const kind = kindOf(tr, view.state.doc, next.doc);
          const before = shown.current;
          shown.current = lines;
          if (!now.current.write(lines, kind)) {
            // Another deck is taking this one's place: the change isn't made.
            shown.current = before;
            view.updateState(view.state);
            return;
          }
        }
        view.updateState(next);
        now.current.onState();
      },
      clipboardTextSerializer: (slice) => slice.content.textBetween(0, slice.content.size, "\n"),
      handleDOMEvents: {
        // Only ever plain text comes in, whatever the clipboard has: its
        // markup isn't even read.
        paste(v, e) {
          e.preventDefault();
          insertText(v, text, e.clipboardData?.getData("text/plain") ?? "");
          return true;
        },
        drop(v, e) {
          e.preventDefault();
          const at = v.posAtCoords({ left: e.clientX, top: e.clientY });
          const dropped = e.dataTransfer?.getData("text/plain") ?? "";
          if (at && dropped !== "") {
            v.focus();
            v.dispatch(v.state.tr.setSelection(Selection.near(v.state.doc.resolve(at.pos))));
            insertText(v, text, dropped);
          }
          return true;
        },
        // Words are moved by cutting them: a drag would leave them here too.
        dragstart(_v, e) {
          e.preventDefault();
          return true;
        },
        // The browser's own menu: undo is the deck's, and formats are the toolbar's.
        beforeinput(_v, e) {
          const type = (e as InputEvent).inputType;
          if (type === "historyUndo" || type === "historyRedo") now.current.history(type === "historyRedo");
          else if (!type.startsWith("format")) return false;
          e.preventDefault();
          return true;
        },
      },
    });
    const { views } = p;
    if (views.current) views.current[p.place] = view;
    // The assistant's set_value: each line is a point, as if it were typed.
    const onSet = (e: Event) => {
      e.preventDefault();
      setText(view, text, String((e as CustomEvent<unknown>).detail));
    };
    view.dom.addEventListener("pap-set-value", onSet);
    return () => {
      const all = views.current;
      if (all && all[p.place] === view) delete all[p.place];
      view.destroy();
    };
    // Made once: another slide or layout makes another one (see Editor's key).
  }, []);

  // Changed from outside (an undo, the assistant): shown, with the caret there.
  useLayoutEffect(() => {
    if (same(p.lines, shown.current)) return;
    shown.current = p.lines;
    const view = p.views.current?.[p.place];
    if (view) {
      showLines(view, text, p.lines);
      p.onState();
    }
  }, [p.lines]);

  return <div class="slide-text" ref={host} />;
}

const TOOLS: readonly { format: Format; label: string; papKey?: string; letter: ComponentChildren }[] = [
  { format: "strong", label: word("bold"), papKey: "bold", letter: <b>B</b> },
  { format: "em", label: word("italic"), papKey: "italic", letter: <i>I</i> },
  { format: "underline", label: "Underline", letter: <u>U</u> },
];

export interface SlideEditProps {
  slide: Slide;
  theme: Theme;
  write: Write;
  /** The place the keyboard goes to as this slide appears; taken once. */
  focus: RefObject<Place | null>;
  history(redo: boolean): void;
}

export function SlideEdit({ slide, theme, write, focus, history }: SlideEditProps) {
  const views = useRef<Partial<Record<Place, EditorView>>>({});
  const root = useRef<HTMLDivElement>(null);
  const page = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  /** The text being written: the toolbar is there, and is for it. */
  const [writing, setWriting] = useState<Place | null>(null);
  const [, draw] = useState(0);
  const [fit, setFit] = useState<"fits" | "tall" | "over">("fits");

  useLayoutEffect(() => {
    const to = focus.current;
    focus.current = null;
    if (to) (views.current[to] ?? views.current.title)?.focus();
  }, []);

  useEffect(() => {
    const el = page.current;
    if (!el) return;
    const measure = () => {
      const { offsetWidth: w, offsetHeight: h } = el;
      const edge = (w * 9) / 16;
      // The margin under the text (6% of the width) may go over the edge unseen.
      setFit(h <= edge + 2 ? "fits" : h - w * 0.06 <= edge + 1 ? "tall" : "over");
    };
    measure();
    const seen = new ResizeObserver(measure);
    seen.observe(el);
    return () => seen.disconnect();
  }, []);

  const box = (place: Place, shape: Shape, label: string) => (
    <SlideTextBox
      place={place}
      shape={shape}
      label={label}
      lines={place === "title" ? slide.title.length > 0 ? [slide.title] : NONE : slide[place]}
      views={views}
      write={(lines, kind) =>
        write(place === "title" ? { title: lines[0] ?? [] } : { [place]: lines }, kind && `${place}.${kind}`)
      }
      onState={() => draw((n) => n + 1)}
      next={() => views.current.body?.focus()}
      tools={() => bar.current?.querySelector<HTMLElement>('[tabindex="0"]')?.focus()}
      history={history}
    />
  );

  const c = PALETTE[theme];
  const style = { background: c.bg, color: c.ink, "--accent": c.accent, "--slide-edge": theme === "Dark" ? c.accent : "var(--brand)" } as Record<string, string>;
  const view = writing ? views.current[writing] : undefined;

  return (
    <div
      class="slide-edit"
      ref={root}
      onFocusCapture={(e) => {
        const place = (e.target as HTMLElement).closest<HTMLElement>("[data-place]")?.dataset.place;
        if (place) setWriting(place as Place);
      }}
      onBlurCapture={(e) => {
        const to = e.relatedTarget;
        // Another window in front isn't an end to the writing.
        if ((to instanceof Node && root.current?.contains(to)) || !document.hasFocus()) return;
        setWriting(null);
      }}
    >
      <div class="slide-tools-place">
        {view && (
          <div
            class="slide-tools"
            role="toolbar"
            aria-label="Text format"
            ref={bar}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                view.focus();
                return;
              }
              const all = Array.from(bar.current?.querySelectorAll<HTMLElement>("button") ?? []);
              const at = all.indexOf(e.target as HTMLElement);
              const back = getComputedStyle(e.currentTarget).direction === "rtl" ? "ArrowRight" : "ArrowLeft";
              const to = e.key === "Home" ? 0 : e.key === "End" ? all.length - 1 : e.key === back ? at - 1 : e.key === "ArrowLeft" || e.key === "ArrowRight" ? at + 1 : null;
              if (to === null) return;
              e.preventDefault();
              all[(to + all.length) % all.length]?.focus();
            }}
          >
            {TOOLS.map((t, i) => (
              <BarKey key={t.format} label={t.label} papKey={t.papKey} stop={i === 0} on={formatOn(view.state, t.format)} onPress={() => setFormat(view, t.format)}>
                {t.letter}
              </BarKey>
            ))}
          </div>
        )}
      </div>
      <div class="slide-frame" data-fit={fit}>
        <div class={`slide slide-${slide.layout.toLowerCase()}`} style={style} ref={page}>
          {slide.layout === "Title" || slide.layout === "Section" ? (
            <h1 class="slide-title" role="presentation">
              {box("title", "line", "Title")}
            </h1>
          ) : (
            <h2 class="slide-head" role="presentation">
              {box("title", "line", "Title")}
            </h2>
          )}
          {slide.layout === "Title" && <div class="slide-sub">{box("body", "lines", "Subtitle")}</div>}
          {slide.layout === "TitleBody" && box("body", "points", "Text")}
          {slide.layout === "TwoColumn" && (
            <div class="slide-cols">
              {box("body", "points", "Left column")}
              {box("right", "points", "Right column")}
            </div>
          )}
          {slide.layout === "Picture" && (slide.image ? <img class="slide-img" src={assetUrl(slide.image)} alt="Picture" /> : <div class="slide-img slide-img-empty" />)}
        </div>
      </div>
      <p class="slide-says" role="status">
        {fit === "over" ? NOT_SHOWN : slide.layout === "Title" && slide.body.length > 1 ? FIRST_LINE : ""}
      </p>
    </div>
  );
}
