// The text being edited: a contenteditable made of blocks of lines, changed only by this class, which
// holds the text itself. Offsets are UTF-16 units of the whole text, as the host counts them.
import { byteLength } from "../docs/upload";
import { MAX_LINE, MAX_LINES, MAX_TEXT } from "./limits";

export const TOO_LONG = "That would make the text too long. The most is 10 MB.";
export const LINE_TOO_LONG = "That would make a line too long. The most is 100,000 characters in a line.";
export const TOO_MANY = "That would make too many lines. The most is 500,000.";

const BLOCK_LINES = 100;
const BLOCK_CHARS = 8_000;
/** With no more blocks than this, all of them stay laid out. */
const FEW = 20;
/** The most matches marked at once. */
const MARKS = 1_000;
/** The tallest text, in pixels (see MAX_LINES). */
const MAX_HEIGHT = 30_000_000;
/** Undo keeps at most this many characters. */
const MAX_KEPT = 40_000_000;
/** Kept free above and below the caret, in rows. */
const ROOM = 2;
const MOVES = new Set(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown"]);
const MODIFIERS = new Set(["Shift", "Control", "Alt", "Meta", "AltGraph"]);

interface Block {
  el: HTMLElement;
  /** Followed in `el` by a <br>, which gives an empty last line its row. */
  node: Text;
  text: string;
  lines: number;
  /** How many rows it had when last laid out, or a guess. */
  rows: number;
  wraps?: { text: string; rows: number[] } | undefined;
}

export interface Change {
  at: number;
  del: number;
  ins: string;
}

export interface Selected {
  anchor: number;
  focus: number;
}

/** Steps of the same kind, one after the other, are undone together. */
type Joins = "type" | "erase" | null;

interface Step {
  at: number;
  del: string;
  ins: string;
  joins: Joins;
  before: Selected;
  after: Selected;
}

export interface Look {
  zoom: number;
  wrap: boolean;
  numbers: boolean;
}

export interface Hears {
  changed(change: Change): void;
  /** The caret moved, or the text changed. */
  moved(): void;
  refused(words: string): void;
}

const newlines = (text: string): number => {
  let n = 0;
  for (let at = text.indexOf("\n"); at >= 0; at = text.indexOf("\n", at + 1)) n++;
  return n;
};

/** As a file has it: `\n` ends a line, no half characters, and no NUL, which would make it a file of data. */
const clean = (text: string): string =>
  text.replace(/\r\n?/g, "\n").replaceAll("\0", "").replace(/\p{Surrogate}/gu, "\u{FFFD}");

function block(text: string, lines: number): Block {
  const el = document.createElement("div");
  const node = document.createTextNode(text);
  el.append(node, document.createElement("br"));
  return { el, node, text, lines, rows: lines };
}

const fits = (text: string, lines: number): boolean =>
  lines === 1 || (lines <= 2 * BLOCK_LINES && text.length <= 2 * BLOCK_CHARS);

/** `text` in blocks. The line end between two blocks is in neither. */
function cut(text: string): Block[] {
  const out: Block[] = [];
  let from = 0;
  let lines = 0;
  let at = 0;
  for (;;) {
    const nl = text.indexOf("\n", at);
    const end = nl < 0 ? text.length : nl;
    if (lines === BLOCK_LINES || (lines > 0 && end - from > BLOCK_CHARS)) {
      out.push(block(text.slice(from, at - 1), lines));
      from = at;
      lines = 0;
    }
    lines++;
    if (nl < 0) {
      out.push(block(text.slice(from), lines));
      return out;
    }
    at = nl + 1;
  }
}

export class Surface {
  /** What is selected; the caret is at `focus`. */
  sel: Selected = { anchor: 0, focus: 0 };
  length = 0;
  lines = 0;
  /** Goes up with every change. */
  rev = 0;
  private bytes = 0;
  private blocks: Block[] = [];
  /** The blocks that are laid out: around what is seen, and around the selection's ends. */
  private near = new Set<Block>();
  /** Where matches start and end, by turns. */
  private found: number[] = [];
  private done: Step[] = [];
  private undone: Step[] = [];
  private kept = 0;
  /** Of one row, in pixels. */
  private height = 21;
  private digits = 0;
  private width = 0;
  /** How many characters fit in a row; endless without wrapping. */
  private columns = Infinity;
  /** The first character that is seen. */
  private top = 0;
  private composing = false;
  /** The pointer is down in the text: it says where the caret goes. */
  private pressed = false;
  /** Escape was the last key, so Tab leaves the text. */
  private leaving = false;
  private frame = 0;
  private readonly numbers = new Map<Block, HTMLElement>();
  private readonly stopped = new AbortController();
  private readonly sizes = new ResizeObserver(() => this.reflow());

  constructor(
    private readonly scroller: HTMLElement,
    private readonly page: HTMLElement,
    private readonly gutter: HTMLElement,
    private readonly root: HTMLElement,
    /** A hundred columns wide. */
    private readonly ruler: HTMLElement,
    text: string,
    public look: Look,
    private readonly on: Hears,
  ) {
    this.lines = newlines(text) + 1;
    this.blocks = cut(text);
    this.length = text.length;
    this.bytes = byteLength(text);
    this.dress();
    this.widen();
    this.measure();
    if (this.tooTall()) {
      this.look = { ...look, zoom: 100 };
      this.dress();
      this.measure();
    }
    for (const b of this.blocks) this.hide(b, this.guess(b));
    root.replaceChildren(this.fragment(this.blocks));
    this.layout();

    const { signal } = this.stopped;
    document.addEventListener("selectionchange", () => this.selected(), { signal });
    root.addEventListener("beforeinput", (e) => this.beforeInput(e), { signal });
    root.addEventListener("input", () => this.adopt(), { signal });
    root.addEventListener("keydown", (e) => this.key(e), { signal });
    root.addEventListener("focus", () => this.pressed || this.showSelection(), { signal });
    root.addEventListener("pointerdown", () => (this.pressed = true), { signal });
    for (const end of ["pointerup", "pointercancel"]) window.addEventListener(end, () => (this.pressed = false), { signal });
    root.addEventListener("copy", (e) => this.copy(e), { signal });
    root.addEventListener("cut", (e) => this.cut(e), { signal });
    root.addEventListener("paste", (e) => this.paste(e), { signal });
    root.addEventListener("dragstart", (e) => e.preventDefault(), { signal });
    root.addEventListener("compositionstart", () => this.compose(), { signal });
    root.addEventListener("compositionend", () => this.composed(), { signal });
    scroller.addEventListener("scroll", () => this.soon(), { signal, passive: true });
    this.sizes.observe(scroller);
    // Its width follows the size of the letters.
    this.sizes.observe(ruler);
  }

  stop(): void {
    this.stopped.abort();
    this.sizes.disconnect();
    cancelAnimationFrame(this.frame);
    CSS.highlights.clear();
  }

  // ---- the text

  text(): string {
    return this.blocks.map((b) => b.text).join("\n");
  }

  slice(from: number, to: number): string {
    const [i, a] = this.place(from);
    const [j, z] = this.place(to);
    if (i === j) return this.at(i).text.slice(a, z);
    const between = this.blocks.slice(i + 1, j).map((b) => b.text);
    return [this.at(i).text.slice(a), ...between, this.at(j).text.slice(0, z)].join("\n");
  }

  /** The selection's ends, in the order of the text. */
  ends(): [number, number] {
    const { anchor, focus } = this.sel;
    return anchor < focus ? [anchor, focus] : [focus, anchor];
  }

  /** The caret's line and column, from 1. */
  where(): { line: number; column: number } {
    const [i, off] = this.place(this.sel.focus);
    const before = this.at(i).text.slice(0, off);
    const above = this.blocks.slice(0, i).reduce((n, b) => n + b.lines, 0);
    return { line: above + newlines(before) + 1, column: off - before.lastIndexOf("\n") };
  }

  private at(i: number): Block {
    return this.blocks[i] as Block;
  }

  /** The block `at` is in, and how far into it. */
  private place(at: number): [number, number] {
    const { blocks } = this;
    let i = 0;
    while (i < blocks.length - 1 && at > this.at(i).text.length) at -= this.at(i++).text.length + 1;
    return [i, Math.max(0, Math.min(at, this.at(i).text.length))];
  }

  /** The start of the line `at` is in, and its end. */
  private line(at: number): [number, number] {
    const [i, off] = this.place(at);
    const { text } = this.at(i);
    const from = off === 0 ? 0 : text.lastIndexOf("\n", off - 1) + 1;
    const to = text.indexOf("\n", off);
    return [at - off + from, at - off + (to < 0 ? text.length : to)];
  }

  // ---- changes

  /** Puts `ins` in place of what is between `from` and `to`, if there is room for it. */
  edit(from: number, to: number, ins: string, joins: Joins = null, after?: Selected): boolean {
    if (from === to && ins === "") return false;
    const why = this.tooMuch(from, to, ins);
    if (why !== null) {
      this.on.refused(why);
      return false;
    }
    const before = this.sel;
    const del = this.put(from, to - from, ins);
    this.sel = after ?? { anchor: from + ins.length, focus: from + ins.length };
    this.record({ at: from, del, ins, joins, before, after: this.sel });
    this.on.changed({ at: from, del: del.length, ins });
    this.show();
    return true;
  }

  /** Shows the text the host has by now, as one step to undo. */
  swap(text: string): void {
    const old = this.text();
    const most = Math.min(old.length, text.length);
    let a = 0;
    while (a < most && old.charCodeAt(a) === text.charCodeAt(a)) a++;
    if (/[\uD800-\uDBFF]/.test(old.charAt(a - 1))) a--;
    let z = 0;
    while (z < most - a && old.charCodeAt(old.length - 1 - z) === text.charCodeAt(text.length - 1 - z)) z++;
    if (/[\uDC00-\uDFFF]/.test(old.charAt(old.length - z))) z--;
    const ins = text.slice(a, text.length - z);
    if (ins === "" && a + z === old.length) return;
    const before = this.sel;
    const del = this.put(a, old.length - z - a, ins);
    const focus = Math.min(before.focus, this.length);
    this.sel = { anchor: focus, focus };
    this.record({ at: a, del, ins, joins: null, before, after: this.sel });
    this.show();
  }

  undo(): void {
    const s = this.done.pop();
    if (!s) return;
    s.joins = null;
    this.undone.push(s);
    this.again(s.at, s.ins, s.del, s.before);
  }

  redo(): void {
    const s = this.undone.pop();
    if (!s) return;
    this.done.push(s);
    this.again(s.at, s.del, s.ins, s.after);
  }

  private again(at: number, out: string, ins: string, sel: Selected): void {
    this.put(at, out.length, ins);
    this.sel = sel;
    this.on.changed({ at, del: out.length, ins });
    this.show();
  }

  /** What is typed next is undone apart from what is there now. */
  seal(): void {
    const last = this.done.at(-1);
    if (last) last.joins = null;
  }

  private record(s: Step): void {
    for (const gone of this.undone) this.kept -= gone.del.length + gone.ins.length;
    this.undone = [];
    this.kept += s.del.length + s.ins.length;
    const last = this.done.at(-1);
    if (last && last.joins !== null && last.joins === s.joins) {
      const word = /\s$/.test(last.ins) && /^\S/.test(s.ins);
      if (s.joins === "type" && s.del === "" && s.at === last.at + last.ins.length && !word) {
        last.ins += s.ins;
        last.after = s.after;
        return;
      }
      if (s.joins === "erase" && s.at + s.del.length === last.at) {
        last.del = s.del + last.del;
        last.at = s.at;
        last.after = s.after;
        return;
      }
      if (s.joins === "erase" && s.at === last.at) {
        last.del += s.del;
        return;
      }
    }
    this.done.push(s);
    while (this.kept > MAX_KEPT && this.done.length > 1) {
      const old = this.done.shift() as Step;
      this.kept -= old.del.length + old.ins.length;
    }
  }

  private tooMuch(from: number, to: number, ins: string): string | null {
    const more = byteLength(ins) - byteLength(this.slice(from, to));
    if (more > 0 && this.bytes + more > MAX_TEXT) return TOO_LONG;
    const lines = newlines(ins) - newlines(this.slice(from, to));
    if (lines > 0 && this.lines + lines > MAX_LINES) return TOO_MANY;
    const before = from - this.line(from)[0];
    const after = this.line(to)[1] - to;
    if (before + ins.length + after <= MAX_LINE) return null;
    const parts = ins.split("\n");
    const longest = parts.reduce((n, l, i) => {
      const here = l.length + (i === 0 ? before : 0) + (i === parts.length - 1 ? after : 0);
      return Math.max(n, here);
    }, 0);
    return longest > MAX_LINE ? LINE_TOO_LONG : null;
  }

  /** The change itself, in the text and on the page; what was taken out. */
  private put(at: number, del: number, ins: string): string {
    const gone = this.slice(at, at + del);
    const [i, a] = this.place(at);
    const [j, z] = this.place(at + del);
    const first = this.at(i);
    const text = first.text.slice(0, a) + ins + this.at(j).text.slice(z);
    const more = newlines(ins) - newlines(gone);
    if (i === j && fits(text, first.lines + more)) {
      first.node.replaceData(a, del, ins);
      first.text = text;
      first.lines += more;
    } else {
      const fresh = cut(text);
      for (const b of fresh) this.hide(b, this.guess(b));
      first.el.before(this.fragment(fresh));
      for (const b of this.blocks.slice(i, j + 1)) {
        b.el.remove();
        this.near.delete(b);
      }
      this.blocks = [...this.blocks.slice(0, i), ...fresh, ...this.blocks.slice(j + 1)];
    }
    this.rev++;
    this.lines += more;
    this.length += ins.length - del;
    this.bytes += byteLength(ins) - byteLength(gone);
    this.shift(at, del, ins.length);
    return gone;
  }

  private fragment(blocks: Block[]): DocumentFragment {
    const all = document.createDocumentFragment();
    for (const b of blocks) all.append(b.el);
    return all;
  }

  /** Matches after a change move with their text; one that was changed goes. */
  private shift(at: number, del: number, ins: number): void {
    if (this.found.length === 0) return;
    const now: number[] = [];
    for (let i = 0; i < this.found.length; i += 2) {
      const from = this.found[i] as number;
      const to = this.found[i + 1] as number;
      if (to <= at) now.push(from, to);
      else if (from >= at + del) now.push(from + ins - del, to + ins - del);
    }
    this.found = now;
  }

  // ---- what the person does

  private beforeInput(e: InputEvent): void {
    // Text being composed is the browser's until it is done; `adopt` takes it over then.
    if (this.composing || e.inputType.includes("Composition")) return;
    e.preventDefault();
    this.read();
    const { inputType } = e;
    const erases = inputType.startsWith("delete");
    let ins = "";
    if (inputType === "insertLineBreak" || inputType === "insertParagraph") ins = "\n";
    else if (inputType.startsWith("insert")) ins = clean(e.data ?? e.dataTransfer?.getData("text/plain") ?? "");
    else if (!erases) return;
    const range = e.getTargetRanges()[0];
    const [from, to] = range
      ? [this.offset(range.startContainer, range.startOffset), this.offset(range.endContainer, range.endOffset)]
      : this.ends();
    this.edit(from, to, ins, erases ? "erase" : "type");
  }

  private key(e: KeyboardEvent): void {
    if (e.isComposing || MODIFIERS.has(e.key)) return;
    const ctrl = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    const leaving = this.leaving;
    this.leaving = key === "escape";
    if (key === "tab" && !ctrl && !e.altKey) {
      if (leaving) return;
      e.preventDefault();
      this.tab(e.shiftKey);
    } else if (ctrl && !e.altKey && (key === "z" || key === "y")) {
      e.preventDefault();
      if (key === "y" || e.shiftKey) this.redo();
      else this.undo();
    } else if (ctrl && !e.altKey && key === "a") {
      e.preventDefault();
      this.selectAll();
    } else if (ctrl && (key === "home" || key === "end")) {
      e.preventDefault();
      this.read();
      const focus = key === "home" ? 0 : this.length;
      this.select(e.shiftKey ? this.sel.anchor : focus, focus);
    } else if (MOVES.has(e.key)) {
      // The browser moves the caret only through what is laid out.
      this.read();
      this.reveal(this.sel.focus);
      requestAnimationFrame(() => {
        // This may be the first to see the move: the event for it then finds nothing new.
        this.selected();
        this.reveal(this.sel.focus);
      });
    }
  }

  /** Tab types a tab, or moves the selected lines in; with Shift it moves them out. */
  private tab(out: boolean): void {
    this.read();
    const [a, z] = this.ends();
    if (!out && !this.slice(a, z).includes("\n")) {
      this.edit(a, z, "\t", "type");
      return;
    }
    const from = this.line(a)[0];
    const to = this.line(z > a && this.line(z)[0] === z ? z - 1 : z)[1];
    const old = this.slice(from, to);
    const moved = old.split("\n").map((line) => (out ? line.replace(/^(\t| {1,4})/, "") : line === "" ? "" : `\t${line}`));
    const now = moved.join("\n");
    if (now === old) return;
    const caret = Math.max(from, a + now.length - old.length);
    const after = a === z ? { anchor: caret, focus: caret } : { anchor: from, focus: from + now.length };
    this.edit(from, to, now, null, after);
  }

  private copy(e: ClipboardEvent): boolean {
    this.read();
    const [from, to] = this.ends();
    e.preventDefault();
    if (from === to || !e.clipboardData) return false;
    e.clipboardData.setData("text/plain", this.slice(from, to));
    return true;
  }

  private cut(e: ClipboardEvent): void {
    if (this.copy(e)) this.edit(...this.ends(), "");
  }

  private paste(e: ClipboardEvent): void {
    e.preventDefault();
    this.read();
    const text = clean(e.clipboardData?.getData("text/plain") ?? "");
    if (text !== "") this.edit(...this.ends(), text);
  }

  private compose(): void {
    this.read();
    const [from, to] = this.ends();
    if (from !== to) this.edit(from, to, "", "type");
    this.composing = true;
  }

  private composed(): void {
    this.composing = false;
    this.adopt();
  }

  /** Takes over what the browser wrote in a block itself, as a change like any other. */
  private adopt(): void {
    if (this.composing) return;
    const own = (b: Block): boolean => b.el.childNodes.length === 2 && b.el.firstChild === b.node && b.node.data === b.text;
    const b = [...this.near].find((x) => !own(x));
    if (!b) return;
    const now = b.el.textContent ?? "";
    const start = this.offset(b.el, 0);
    const old = b.text;
    let caret = now.length;
    const s = document.getSelection();
    if (s?.focusNode && b.el.contains(s.focusNode)) {
      const range = document.createRange();
      range.setStart(b.el, 0);
      range.setEnd(s.focusNode, s.focusOffset);
      caret = range.toString().length;
    }
    b.node = document.createTextNode(old);
    b.el.replaceChildren(b.node, document.createElement("br"));
    let a = 0;
    while (a < Math.min(old.length, now.length) && old[a] === now[a]) a++;
    let z = 0;
    while (z < Math.min(old.length, now.length) - a && old.at(-1 - z) === now.at(-1 - z)) z++;
    const focus = start + caret;
    if (!this.edit(start + a, start + old.length - z, now.slice(a, now.length - z), "type", { anchor: focus, focus })) this.show();
  }

  // ---- the selection

  select(anchor: number, focus = anchor): void {
    this.sel = { anchor, focus };
    this.show();
  }

  selectAll(): void {
    this.sel = { anchor: 0, focus: this.length };
    this.arrange();
    this.showSelection();
    this.on.moved();
  }

  focus(): void {
    this.leaving = false;
    this.root.focus({ preventScroll: true });
    this.show();
  }

  private show(): void {
    this.arrange();
    this.showSelection();
    this.reveal(this.sel.focus);
    this.layout();
    this.on.moved();
  }

  private showSelection(): void {
    if (document.activeElement !== this.root) return;
    const [from, to] = [this.point(this.sel.anchor), this.point(this.sel.focus)];
    document.getSelection()?.setBaseAndExtent(...from, ...to);
  }

  /** Where the browser puts the caret for `at`. */
  private point(at: number): [Node, number] {
    const [i, off] = this.place(at);
    const b = this.at(i);
    const last = off === b.text.length && (off === 0 || b.text.endsWith("\n"));
    return last ? [b.el, 1] : [b.node, off];
  }

  /** The offset of a place on the page. */
  private offset(node: Node, off: number): number {
    if (node === this.root) return this.start(off);
    let el: Node = node;
    while (el.parentNode !== null && el.parentNode !== this.root) el = el.parentNode;
    const i = this.blocks.findIndex((b) => b.el === el);
    if (i < 0) return 0;
    const b = this.at(i);
    const into = node === b.node ? off : node === b.el && off === 0 ? 0 : b.text.length;
    return this.start(i) + Math.min(into, b.text.length);
  }

  /** Where block `i` starts; after the last one, the end of the text. */
  private start(i: number): number {
    if (i >= this.blocks.length) return this.length;
    let at = 0;
    for (let k = 0; k < i; k++) at += this.at(k).text.length + 1;
    return at;
  }

  /** Takes the selection from the page: the event for a change to it comes late. */
  private read(): boolean {
    const s = document.getSelection();
    if (this.composing || document.activeElement !== this.root || !s?.anchorNode || !s.focusNode) return false;
    if (!this.root.contains(s.anchorNode) || !this.root.contains(s.focusNode)) return false;
    const anchor = this.offset(s.anchorNode, s.anchorOffset);
    const focus = this.offset(s.focusNode, s.focusOffset);
    if (anchor === this.sel.anchor && focus === this.sel.focus) return false;
    this.sel = { anchor, focus };
    return true;
  }

  private selected(): void {
    if (!this.read()) return;
    this.layout();
    this.on.moved();
  }

  // ---- matches

  setFound(found: number[]): void {
    this.found = found;
    this.mark();
  }

  /** Which match is selected, or -1. */
  match(): number {
    const [from, to] = this.ends();
    const i = this.after(from);
    return from < to && this.found[2 * i] === from && this.found[2 * i + 1] === to ? i : -1;
  }

  /** Selects the next match after the selection or the one before it, and goes round at the ends. */
  step(by: 1 | -1): void {
    const n = this.found.length / 2;
    if (n === 0) return;
    const [from, to] = this.ends();
    let i = this.match();
    if (i >= 0) i = (i + by + n) % n;
    else i = by > 0 ? this.after(from === to ? from : to) % n : (this.after(from) - 1 + n) % n;
    this.select(this.found[2 * i] as number, this.found[2 * i + 1] as number);
  }

  /** The first match that starts at `at` or later; how many there are when none does. */
  private after(at: number): number {
    let lo = 0;
    let hi = this.found.length / 2;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if ((this.found[2 * mid] as number) >= at) hi = mid;
      else lo = mid + 1;
    }
    return lo;
  }

  private mark(): void {
    if (this.found.length === 0) {
      CSS.highlights.clear();
      return;
    }
    const all = new Highlight();
    const chosen = new Highlight();
    const here = this.match();
    let left = MARKS;
    let start = 0;
    for (const b of this.blocks) {
      if (left === 0) break;
      const end = start + b.text.length;
      if (this.near.has(b)) {
        for (let i = this.after(start); left > 0 && (this.found[2 * i] ?? Infinity) < end; i++, left--) {
          const startOffset = (this.found[2 * i] as number) - start;
          const endOffset = (this.found[2 * i + 1] as number) - start;
          const range = new StaticRange({ startContainer: b.node, startOffset, endContainer: b.node, endOffset });
          (i === here ? chosen : all).add(range);
        }
      }
      start = end + 1;
    }
    CSS.highlights.set("found", all);
    CSS.highlights.set("found-here", chosen);
  }

  // ---- what is laid out and what is seen

  /** Changes how the text is shown, unless it gets too tall; what was at the top stays there. */
  setLook(look: Look): boolean {
    const old = this.look;
    this.look = look;
    this.dress();
    this.measure();
    const fine = look.zoom <= 100 || !this.tooTall();
    if (!fine) {
      this.look = old;
      this.dress();
    }
    this.reflow(true);
    return fine;
  }

  private tooTall(): boolean {
    return this.blocks.reduce((n, b) => n + this.guess(b), 0) * this.height > MAX_HEIGHT;
  }

  private dress(): void {
    this.page.style.setProperty("--zoom", String(this.look.zoom / 100));
    this.page.dataset.wrap = this.look.wrap ? "on" : "off";
    this.gutter.hidden = !this.look.numbers;
  }

  private measure(): void {
    const { lineHeight, paddingLeft, paddingRight } = getComputedStyle(this.root);
    this.height = parseFloat(lineHeight);
    this.width = this.scroller.clientWidth;
    const width = this.root.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight);
    const cell = this.ruler.getBoundingClientRect().width / 100;
    this.columns = this.look.wrap && cell > 0 ? Math.max(1, Math.floor(width / cell)) : Infinity;
  }

  private reflow(anew = false): void {
    const { top, width, columns, height } = this;
    this.measure();
    if (!anew && width === this.width && columns === this.columns && height === this.height) {
      this.layout();
      return;
    }
    this.page.style.minWidth = "";
    for (const b of this.blocks) {
      b.wraps = undefined;
      if (!this.near.has(b)) this.hide(b, this.guess(b));
    }
    this.reveal(top, true);
    this.layout();
  }

  private soon(): void {
    cancelAnimationFrame(this.frame);
    this.frame = requestAnimationFrame(() => this.layout());
  }

  private layout(): void {
    if (this.composing) return;
    for (let turn = 0; turn < 5 && this.arrange(); turn++);
    this.number();
    this.mark();
    // A block that isn't laid out has no width: without this, scrolling down could jump sideways.
    if (!this.look.wrap) {
      const width = `${this.page.offsetWidth}px`;
      if (this.page.style.minWidth !== width) this.page.style.minWidth = width;
    }
    const box = this.scroller.getBoundingClientRect();
    const left = this.look.numbers ? this.gutter.getBoundingClientRect().right : box.left;
    const range = document.caretRangeFromPoint(left + 16, box.top + 4);
    if (range && this.root.contains(range.startContainer)) this.top = this.offset(range.startContainer, range.startOffset);
  }

  /** Lays out the blocks around what is seen and around the selection's ends; the others only keep their height. */
  private arrange(): boolean {
    const { blocks, scroller } = this;
    const { scrollTop, clientHeight } = scroller;
    const few = blocks.length <= FEW;
    const first = few ? 0 : this.blockAt(scrollTop - clientHeight);
    const last = few ? blocks.length - 1 : this.blockAt(scrollTop + 2 * clientHeight);
    const near = new Set(blocks.slice(first, last + 1));
    for (const at of [this.sel.anchor, this.sel.focus]) {
      const [i] = this.place(at);
      for (const b of blocks.slice(Math.max(0, i - 1), i + 2)) near.add(b);
    }
    const hide = [...this.near].filter((b) => !near.has(b));
    const show = [...near].filter((b) => !this.near.has(b));
    if (hide.length === 0 && show.length === 0) return false;
    this.near = near;
    const seen = this.at(this.blockAt(scrollTop)).el;
    const was = seen.offsetTop;
    const rows = hide.map((b) => this.rows(b));
    hide.forEach((b, i) => this.hide(b, rows[i] as number));
    for (const b of show) b.el.className = "";
    const moved = seen.offsetTop - was;
    if (moved !== 0) scroller.scrollTop += moved;
    return show.length > 0;
  }

  /** The last block that starts at `y` or above it. */
  private blockAt(y: number): number {
    let lo = 0;
    let hi = this.blocks.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (this.at(mid).el.offsetTop <= y) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }

  private hide(b: Block, rows: number): void {
    b.rows = rows;
    b.el.style.setProperty("--rows", String(rows));
    b.el.className = "far";
  }

  private rows(b: Block): number {
    return Math.max(b.lines, Math.round(b.el.offsetHeight / this.height));
  }

  private guess(b: Block): number {
    if (b.text.length <= this.columns) return b.lines;
    return b.text.split("\n").reduce((n, line) => n + Math.max(1, Math.ceil(line.length / this.columns)), 0);
  }

  /** How many rows each line of a laid out block takes; null when none wraps. */
  private wraps(b: Block): number[] | null {
    if (!this.look.wrap || this.rows(b) === b.lines) return null;
    if (b.wraps?.text !== b.text) {
      let at = 0;
      const rows = b.text.split("\n").map((line) => {
        const from = at;
        at += line.length + 1;
        // No character is wider than two columns, except a tab.
        return line.length * 2 <= this.columns && !line.includes("\t") ? 1 : this.high(b, from, from + line.length);
      });
      b.wraps = { text: b.text, rows };
    }
    return b.wraps.rows;
  }

  /** How many rows a piece of a line takes. */
  private high(b: Block, from: number, to: number): number {
    const range = document.createRange();
    range.setStart(b.node, from);
    range.setEnd(b.node, to);
    return Math.max(1, Math.round(range.getBoundingClientRect().height / this.height));
  }

  /** The row of its block that `off` is in. */
  private rowOf(b: Block, off: number): number {
    const before = b.text.slice(0, off);
    const line = newlines(before);
    const rows = this.wraps(b);
    if (!rows) return line;
    const from = before.lastIndexOf("\n") + 1;
    const into = off > from && (rows[line] ?? 1) > 1 ? this.high(b, from, off) - 1 : 0;
    return rows.slice(0, line).reduce((n, r) => n + r, into);
  }

  /** Scrolls to `at`: no further than needed, or so that it is at the top. */
  private reveal(at: number, top = false): void {
    const { scroller, height } = this;
    const [i, off] = this.place(at);
    const b = this.at(i);
    const seen = scroller.clientHeight;
    for (let turn = 0; turn < 5; turn++) {
      const y = b.el.offsetTop + (this.near.has(b) ? this.rowOf(b, off) * height : 0);
      const up = scroller.scrollTop;
      const room = Math.min(ROOM * height, seen / 4);
      let to = up;
      if (top) to = y;
      else if (y < up - seen || y > up + 2 * seen) to = y - seen / 2;
      else if (y - room < up) to = y - room;
      else if (y + height + room > up + seen) to = y + height + room - seen;
      scroller.scrollTop = to;
      const moved = Math.abs(scroller.scrollTop - up) >= 1;
      if (!this.arrange() && !moved) break;
    }
    if (!this.look.wrap && !top) this.aside(b, off);
  }

  /** Scrolls sideways to the character before `off`, or to its line's first one. */
  private aside(b: Block, off: number): void {
    const { scroller } = this;
    const from = off === 0 || b.text[off - 1] === "\n" ? off : off - 1;
    if (["", "\n"].includes(b.text.charAt(from))) {
      scroller.scrollLeft = 0;
      return;
    }
    const range = document.createRange();
    range.setStart(b.node, from);
    range.setEnd(b.node, from + 1);
    const char = range.getBoundingClientRect();
    const box = scroller.getBoundingClientRect();
    const left = box.left + (this.look.numbers ? this.gutter.offsetWidth : 0) + 40;
    if (char.right > box.right - 40) scroller.scrollLeft += char.right - box.right + 40;
    else if (char.left < left) scroller.scrollLeft -= left - char.left;
  }

  /** Makes the column of line numbers wide enough, which narrows the text. */
  private widen(): boolean {
    const digits = Math.max(3, String(this.lines).length);
    if (digits === this.digits) return false;
    this.digits = digits;
    this.gutter.style.setProperty("--digits", String(digits));
    return true;
  }

  private number(): void {
    if (!this.look.numbers) return;
    if (this.widen()) {
      this.measure();
      for (const b of this.near) b.wraps = undefined;
    }
    const shown = new Map<Block, { top: number; text: string }>();
    let n = 1;
    for (const b of this.blocks) {
      if (this.near.has(b)) {
        const rows = this.wraps(b);
        let text = "";
        for (let i = 0; i < b.lines; i++) text += n + i + "\n".repeat(rows?.[i] ?? 1);
        shown.set(b, { top: b.el.offsetTop, text });
      }
      n += b.lines;
    }
    for (const [b, el] of this.numbers) {
      if (shown.has(b)) continue;
      el.remove();
      this.numbers.delete(b);
    }
    for (const [b, { top, text }] of shown) {
      let el = this.numbers.get(b);
      if (!el) {
        el = document.createElement("div");
        this.gutter.append(el);
        this.numbers.set(b, el);
      }
      if (el.textContent !== text) el.textContent = text;
      el.style.top = `${top}px`;
    }
  }
}
