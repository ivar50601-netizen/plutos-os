// Text for PAP. PAP counts every text offset in Unicode code points; the DOM
// counts UTF-16 units, so offsets are converted here, at the boundary, and
// nowhere else. Also: the edit between two values (common prefix and
// suffix), JSON sizes, cutting a long text into frame-sized pieces, and the
// text of an editable element (ProseMirror's contenteditable among them).

const isHigh = (c: number) => c >= 0xd800 && c <= 0xdbff;
const isLow = (c: number) => c >= 0xdc00 && c <= 0xdfff;

/** Code points in `s` (a lone surrogate counts as one). */
export function cpLength(s: string): number {
  return cpCount(s, 0, s.length);
}

/** Code points in s[from, to) (UTF-16 offsets). */
function cpCount(s: string, from: number, to: number): number {
  let n = 0;
  for (let i = from; i < to; i++) {
    if (isHigh(s.charCodeAt(i)) && i + 1 < to && isLow(s.charCodeAt(i + 1))) i++;
    n++;
  }
  return n;
}

/** The code-point offset of UTF-16 offset `u` in `s`. An offset inside a
 * surrogate pair counts as the pair's start. */
export function utf16ToCp(s: string, u: number): number {
  let at = Math.max(0, Math.min(s.length, Math.floor(u)));
  if (at > 0 && at < s.length && isHigh(s.charCodeAt(at - 1)) && isLow(s.charCodeAt(at))) at--;
  return cpCount(s, 0, at);
}

/** The UTF-16 offset of code-point offset `cp` in `s` (clamped to its end). */
export function cpToUtf16(s: string, cp: number): number {
  let i = 0;
  for (let n = 0; n < cp && i < s.length; n++) {
    i += isHigh(s.charCodeAt(i)) && i + 1 < s.length && isLow(s.charCodeAt(i + 1)) ? 2 : 1;
  }
  return i;
}

export interface Edit {
  /** Code points. */
  start: number;
  /** Code points. */
  deleteLen: number;
  insert: string;
}

/** The edit that turns `from` into `to`: their common prefix and suffix are
 * kept, never splitting a surrogate pair. null when they are equal. */
export function textDelta(from: string, to: string): Edit | null {
  if (from === to) return null;
  const max = Math.min(from.length, to.length);
  let p = 0;
  while (p < max && from.charCodeAt(p) === to.charCodeAt(p)) p++;
  if (p > 0 && isHigh(from.charCodeAt(p - 1))) p--;
  let s = 0;
  while (s < max - p && from.charCodeAt(from.length - 1 - s) === to.charCodeAt(to.length - 1 - s)) s++;
  if (s > 0 && isLow(from.charCodeAt(from.length - s))) s--;
  return {
    start: cpCount(from, 0, p),
    deleteLen: cpCount(from, p, from.length - s),
    insert: to.slice(p, to.length - s),
  };
}

/** UTF-8 bytes the code unit(s) at s[i] take inside a JSON string, and how
 * many UTF-16 units they are (JSON.stringify's escapes counted). */
function jsonCost(s: string, i: number): [bytes: number, units: number] {
  const c = s.charCodeAt(i);
  if (c === 0x22 || c === 0x5c) return [2, 1];
  if (c < 0x20) return [c === 0x08 || c === 0x09 || c === 0x0a || c === 0x0c || c === 0x0d ? 2 : 6, 1];
  if (c < 0x80) return [1, 1];
  if (c < 0x800) return [2, 1];
  if (isHigh(c) && i + 1 < s.length && isLow(s.charCodeAt(i + 1))) return [4, 2];
  if (isHigh(c) || isLow(c)) return [6, 1];
  return [3, 1];
}

/** UTF-8 bytes of JSON.stringify(s), quotes included. */
export function jsonStringBytes(s: string): number {
  let n = 2;
  for (let i = 0; i < s.length; ) {
    const [b, u] = jsonCost(s, i);
    n += b;
    i += u;
  }
  return n;
}

/** UTF-8 bytes of a well-formed string (JSON.stringify output). */
export function utf8Bytes(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (isHigh(c) && i + 1 < s.length && isLow(s.charCodeAt(i + 1))) {
      n += 4;
      i++;
    } else n += 3;
  }
  return n;
}

/** Cuts `s` into pieces whose JSON string (quotes included) is at most
 * `maxJsonBytes` UTF-8 bytes, never inside a surrogate pair. "" gives []. */
export function splitText(s: string, maxJsonBytes: number): string[] {
  const budget = Math.max(8, maxJsonBytes) - 2;
  const out: string[] = [];
  let from = 0;
  let size = 0;
  for (let i = 0; i < s.length; ) {
    const [b, u] = jsonCost(s, i);
    if (size + b > budget) {
      out.push(s.slice(from, i));
      from = i;
      size = 0;
    }
    size += b;
    i += u;
  }
  if (from < s.length) out.push(s.slice(from));
  return out;
}

/** Elements whose text starts on a new line in an editable's value. */
const BLOCKS = new Set([
  "ADDRESS",
  "ARTICLE",
  "ASIDE",
  "BLOCKQUOTE",
  "DD",
  "DIV",
  "DL",
  "DT",
  "FIGCAPTION",
  "FIGURE",
  "FOOTER",
  "H1",
  "H2",
  "H3",
  "H4",
  "H5",
  "H6",
  "HEADER",
  "HR",
  "LI",
  "OL",
  "P",
  "PRE",
  "SECTION",
  "TABLE",
  "TR",
  "UL",
]);
const SKIP = new Set(["SCRIPT", "STYLE", "TEMPLATE", "NOSCRIPT"]);
/** Text nested deeper than this in an editable is not read (no unbounded
 * recursion on a pathological DOM). */
const MAX_DEPTH = 256;

export function isBlock(el: Element): boolean {
  return BLOCKS.has(el.tagName);
}

export interface EditableText {
  text: string;
  /** Code points; absent when the selection is not inside. */
  caret?: number;
  selectionStart?: number;
  selectionEnd?: number;
}

/** The text of a contenteditable element: its text nodes in order, a line
 * break for each <br> and between blocks (one <p> per line, as ProseMirror
 * draws a document), with `sel`'s ends as code-point offsets when they lie
 * inside. Elements `secret` names are left out, text and all. */
export function editableText(
  root: Element,
  sel: Selection | null,
  secret: (el: Element) => boolean = () => false,
): EditableText {
  const parts: string[] = [];
  let len = 0; // code points so far
  let last = 0; // the last code unit pushed (0: none)
  let breakDue = false;
  const ends: { node: Node | null; offset: number; at?: number }[] = [
    { node: sel?.anchorNode ?? null, offset: sel?.anchorOffset ?? 0 },
    { node: sel?.focusNode ?? null, offset: sel?.focusOffset ?? 0 },
  ];
  const newline = () => {
    parts.push("\n");
    len++;
    last = 0x0a;
  };
  // A block's text starts on a line of its own.
  const lineFirst = () => {
    if (breakDue && last !== 0 && last !== 0x0a) newline();
    breakDue = false;
  };
  const mark = (node: Node, offset: number, at: number) => {
    for (const e of ends) if (e.node === node && e.offset === offset) e.at = at;
  };
  const walk = (node: Node, depth: number) => {
    if (depth > MAX_DEPTH) return;
    if (node.nodeType === Node.TEXT_NODE) {
      const data = (node as Text).data;
      if (data !== "") lineFirst();
      for (const e of ends) if (e.node === node) e.at = len + utf16ToCp(data, e.offset);
      if (data !== "") {
        parts.push(data);
        len += cpLength(data);
        last = data.charCodeAt(data.length - 1);
      }
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const el = node as Element;
    // A secure element's text is never read.
    if (SKIP.has(el.tagName) || secret(el)) return;
    if (el.tagName === "BR") {
      lineFirst();
      newline();
      return;
    }
    const block = el !== root && isBlock(el);
    if (block) breakDue = true;
    const kids = el.childNodes;
    for (let i = 0; i < kids.length; i++) {
      mark(el, i, len);
      walk(kids[i]!, depth + 1);
    }
    mark(el, kids.length, len);
    if (block) breakDue = true;
  };
  walk(root, 0);
  // An empty editor holds one line break, to have a line to write in: that
  // isn't text.
  if (parts.length === 1 && parts[0] === "\n") {
    parts.pop();
    for (const e of ends) if (e.at !== undefined) e.at = 0;
  }
  const out: EditableText = { text: parts.join("") };
  const a = ends[0]!;
  const f = ends[1]!;
  if (f.at !== undefined) {
    out.caret = f.at;
    const anchor = a.at ?? f.at;
    if (anchor !== f.at) {
      out.selectionStart = Math.min(anchor, f.at);
      out.selectionEnd = Math.max(anchor, f.at);
    }
  }
  return out;
}
