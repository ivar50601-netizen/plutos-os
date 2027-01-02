// The text of a slide as it is written on the slide: one small ProseMirror
// editor for each place that holds text (a title, a subtitle, a list of
// points). ProseMirror for the reasons Docs has it: it lets an input method
// compose (Tamil, Hindi, Japanese) without the page getting in its way.
//
// It holds exactly what the format has (core/pikko-doc: `Slide`): lines of
// runs, one level of points. Bold, italic and underline show and can be set.
// A run's font, size, colour and link don't show on a slide, so they are kept
// (`look`) only while the run's own words are: words typed there never get
// formatting nobody can see.
//
// Nothing but plain text comes in: a paste or a drop is read as text/plain,
// never as markup.
import { baseKeymap, chainCommands, deleteSelection, joinBackward, joinForward, splitBlock, toggleMark } from "prosemirror-commands";
import { keymap } from "prosemirror-keymap";
import { type DOMOutputSpec, Fragment, type Mark, type Node as PMNode, Schema, Slice } from "prosemirror-model";
import { type Command, type EditorState, Selection, TextSelection, type Transaction } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";
import type { Run } from "../docs/schema";

/** One line (a title), lines (a subtitle) or a list of points. */
export type Shape = "line" | "lines" | "points";
export type Format = "strong" | "em" | "underline";

type Look = Pick<Run, "font" | "size_pt" | "color" | "link">;
const NO_LOOK: Look = { font: null, size_pt: null, color: null, link: null };
const hasLook = (l: Look): boolean => l.font !== null || l.size_pt !== null || l.color !== null || l.link !== null;
const lookOf = (r: Look): Look => ({ font: r.font, size_pt: r.size_pt, color: r.color, link: r.link });

const marks = {
  look: { attrs: { look: {} }, inclusive: false, toDOM: (): DOMOutputSpec => ["span", 0] },
  strong: { parseDOM: [{ tag: "strong" }, { tag: "b" }], toDOM: (): DOMOutputSpec => ["strong", 0] },
  em: { parseDOM: [{ tag: "em" }, { tag: "i" }], toDOM: (): DOMOutputSpec => ["em", 0] },
  underline: { parseDOM: [{ tag: "u" }], toDOM: (): DOMOutputSpec => ["u", 0] },
};

/** `pre`: a run's own spaces and line breaks stay as they are in the file. */
const LINE = { content: "text*", whitespace: "pre" as const, parseDOM: [{ tag: "p" }], toDOM: (): DOMOutputSpec => ["p", 0] };

const LINES = (content: string) => new Schema({ nodes: { doc: { content }, line: LINE, text: {} }, marks });
const SCHEMAS: Record<Shape, Schema> = {
  line: LINES("line"),
  lines: LINES("line+"),
  points: new Schema({
    nodes: {
      doc: { content: "list" },
      list: { content: "line+", parseDOM: [{ tag: "ul" }], toDOM: (): DOMOutputSpec => ["ul", { class: "slide-list" }, 0] },
      line: { ...LINE, parseDOM: [{ tag: "li" }], toDOM: (): DOMOutputSpec => ["li", 0] },
      text: {},
    },
    marks,
  }),
};

/** The lines of a document, whichever shape it has. */
function eachLine(doc: PMNode, f: (line: PMNode) => void): void {
  doc.descendants((n) => {
    if (!n.isTextblock) return true;
    f(n);
    return false;
  });
}

/** The words that came from the deck with a look, to know when they changed. */
type Known = { text: string; look: string }[];

/** Turns lines of runs into an editor's document and back. */
export class SlideText {
  readonly schema: Schema;
  private known: Known = [];
  /** The runs each line came from: a line that wasn't touched keeps them. */
  private readonly from = new WeakMap<PMNode, Run[]>();

  constructor(readonly shape: Shape) {
    this.schema = SCHEMAS[shape];
  }

  private line(runs: Run[]): PMNode {
    const m = this.schema.marks;
    const text = runs
      .filter((r) => r.text !== "")
      .map((r) => {
        const on: Mark[] = [];
        const look = lookOf(r);
        if (hasLook(look)) {
          on.push(m.look!.create({ look }));
          this.known.push({ text: r.text, look: JSON.stringify(look) });
        }
        if (r.bold) on.push(m.strong!.create());
        if (r.italic) on.push(m.em!.create());
        if (r.underline) on.push(m.underline!.create());
        return this.schema.text(r.text, on);
      });
    return this.schema.nodes.line!.create(null, text);
  }

  /** `lines` as a document; one with nothing in it has an empty line to write in. */
  doc(lines: Run[][]): PMNode {
    this.known = [];
    const all = (lines.length > 0 ? lines : [[]]).map((r) => this.line(r));
    const n = this.schema.nodes;
    return n.doc!.create(null, this.shape === "points" ? n.list!.create(null, all) : this.shape === "line" ? all.slice(0, 1) : all);
  }

  /** `doc` was made from `lines`: they are what its lines give back. */
  remember(doc: PMNode, lines: Run[][]): void {
    let i = 0;
    eachLine(doc, (n) => {
      const runs = lines[i++];
      if (runs) this.from.set(n, runs);
    });
  }

  private runs(line: PMNode): Run[] {
    const kept = this.from.get(line);
    if (kept) return kept;
    const out: Run[] = [];
    line.forEach((t) => {
      const text = t.text ?? "";
      const has = (name: Format) => t.marks.some((m) => m.type.name === name);
      let look = (t.marks.find((m) => m.type.name === "look")?.attrs.look as Look | undefined) ?? NO_LOOK;
      if (hasLook(look)) {
        const as = JSON.stringify(look);
        if (!this.known.some((k) => k.look === as && k.text.includes(text))) look = NO_LOOK;
      }
      const run: Run = { text, bold: has("strong"), italic: has("em"), underline: has("underline"), ...look };
      const last = out[out.length - 1];
      if (last && JSON.stringify({ ...last, text: "" }) === JSON.stringify({ ...run, text: "" })) last.text += text;
      else out.push(run);
    });
    this.from.set(line, out);
    return out;
  }

  /** `text` from outside as nodes: a line each, or one line in a title. */
  written(text: string, on: readonly Mark[] = []): PMNode[] {
    const lines = this.shape === "line" ? [linesOf(text).filter((l) => l !== "").join(" ")] : linesOf(text);
    return lines.map((l) => this.schema.nodes.line!.create(null, l === "" ? null : this.schema.text(l, on)));
  }

  /** What `doc` holds, as the format has it: nothing at all when it is empty. */
  lines(doc: PMNode): Run[][] {
    const out: Run[][] = [];
    eachLine(doc, (n) => out.push(this.runs(n)));
    return out.length === 1 && out[0]!.length === 0 ? [] : out;
  }
}

export const isBlank = (doc: PMNode): boolean => {
  let lines = 0;
  eachLine(doc, () => lines++);
  return lines <= 1 && doc.textContent === "";
};

// ------------------------------------------------------------------- text in

/** Text from outside as lines: no control characters, and a tab is a space. */
export function linesOf(text: string): string[] {
  return text
    .replace(/\r\n?|\u2028|\u2029/g, "\n")
    .replace(/\n$/, "")
    .split("\n")
    .map((l) => l.replace(/[\u0000-\u001f\u007f-\u009f]/g, " "));
}

/** Plain text in place of the selection, formatted as the words around it. */
export function insertText(view: EditorView, text: SlideText, value: string): void {
  if (value === "") return;
  const { state } = view;
  const on = (state.storedMarks ?? state.selection.$from.marks()).filter((m) => m.type.name !== "look");
  const slice = new Slice(Fragment.from(text.written(value, on)), 1, 1);
  view.dispatch(state.tr.replaceSelection(slice).scrollIntoView().setMeta("paste", true));
}

/** All the text is `value` now (the assistant's set_value). */
export function setText(view: EditorView, text: SlideText, value: string): void {
  const { state } = view;
  const lines = text.written(value);
  const all = text.shape === "points" ? text.schema.nodes.list!.create(null, lines) : lines;
  const tr = state.tr.replaceWith(0, state.doc.content.size, all);
  view.dispatch(tr.setSelection(Selection.atEnd(tr.doc)).setMeta("paste", true));
}

/** Selects all the text (not the document around it). */
const everything = (state: EditorState): Transaction =>
  state.tr.setSelection(TextSelection.between(state.doc.resolve(0), state.doc.resolve(state.doc.content.size)));

// ---------------------------------------------------------------------- keys

export interface Keys {
  /** Enter in a title: on to the next text. */
  next(): void;
  /** Esc: out of the slide. */
  leave(): void;
  /** Alt+F10: the small toolbar. */
  tools(): void;
}

/** At the very start or end there is nothing to join: the browser must not
 * take the point itself apart. */
const stopAt = (end: boolean): Command => (state) => {
  const { selection } = state;
  const cursor = selection instanceof TextSelection ? selection.$cursor : null;
  return !!cursor && cursor.parentOffset === (end ? cursor.parent.content.size : 0);
};

/** Bold stays on in the new point, a look that can't be seen doesn't. */
const newLine: Command = (state, dispatch) =>
  splitBlock(state, (tr) => {
    const on = state.storedMarks ?? state.selection.$from.marks();
    dispatch?.(tr.ensureMarks(on.filter((m) => m.type.name !== "look")));
  });

const does = (f: () => void): Command => () => {
  f();
  return true;
};

export function plugins({ schema, shape }: SlideText, keys: Keys) {
  const enter = shape === "line" ? does(keys.next) : newLine;
  const format = (f: Format) => toggleMark(schema.marks[f]!, null, WHOLE);
  const back = chainCommands(deleteSelection, joinBackward, stopAt(false));
  const forward = chainCommands(deleteSelection, joinForward, stopAt(true));
  return [
    keymap({
      Enter: enter,
      "Shift-Enter": enter,
      "Mod-Enter": enter,
      Backspace: back,
      "Shift-Backspace": back,
      "Mod-Backspace": back,
      Delete: forward,
      "Mod-Delete": forward,
      "Mod-a": (state, dispatch) => {
        dispatch?.(everything(state));
        return true;
      },
      "Mod-b": format("strong"),
      "Mod-i": format("em"),
      "Mod-u": format("underline"),
      // Tab isn't here: it goes to the next text, so nobody gets stuck.
      Escape: does(keys.leave),
      "Alt-F10": does(keys.tools),
    }),
    keymap(baseKeymap),
  ];
}

/** Pressed on words of which some are bold, Bold makes them all bold. */
const WHOLE = { removeWhenPresent: false };

/** Whether what is typed or selected now has `format`. */
export function formatOn(state: EditorState, format: Format): boolean {
  const type = state.schema.marks[format]!;
  const { from, to, empty, $from } = state.selection;
  if (empty) return !!type.isInSet(state.storedMarks ?? $from.marks());
  let on = true;
  let text = false;
  state.doc.nodesBetween(from, to, (n) => {
    if (!n.isText) return true;
    text = true;
    if (!type.isInSet(n.marks)) on = false;
    return false;
  });
  return text && on;
}

/** Turns `format` on or off for the selection, as the button says it is. */
export function setFormat(view: EditorView, format: Format): void {
  toggleMark(view.state.schema.marks[format]!, null, WHOLE)(view.state, view.dispatch);
}

/** What kind of change `next` is, to know which letters are one step of undo;
 * null for one that is always its own. */
export function kindOf(tr: Transaction, before: PMNode, next: PMNode): "in" | "out" | null {
  if (tr.getMeta("paste")) return null;
  // An input method may put a shorter word in place of a longer one (かんじ,
  // then 漢字): that is still one word being written.
  if (tr.getMeta("composition") !== undefined) return "in";
  let a = 0;
  let b = 0;
  eachLine(before, () => a++);
  eachLine(next, () => b++);
  if (a !== b || before.textContent === next.textContent) return null;
  return next.textContent.length >= before.textContent.length ? "in" : "out";
}

/** Shows `lines` in place of what is there, with as little changed as can be,
 * so the caret stays with its words. */
export function showLines(view: EditorView, text: SlideText, lines: Run[][]): void {
  const next = text.doc(lines);
  const now = view.state.doc;
  const start = now.content.findDiffStart(next.content);
  if (start !== null) {
    let { a, b } = now.content.findDiffEnd(next.content)!;
    const overlap = start - Math.min(a, b);
    if (overlap > 0) {
      a += overlap;
      b += overlap;
    }
    const tr = view.state.tr.replace(start, a, next.slice(start, b));
    tr.setSelection(Selection.near(tr.doc.resolve(Math.min(b, tr.doc.content.size)), -1));
    view.updateState(view.state.apply(tr));
  }
  text.remember(view.state.doc, lines);
}
