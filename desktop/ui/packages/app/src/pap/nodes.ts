// DOM and ARIA -> PAP nodes. One walk of the provider's root builds the whole
// tree as the page shows it now; observe.ts compares two walks field by
// field. What becomes a node:
//
// - the root, every element with a role (ARIA or its tag's), a data-pap-key,
//   a label or focus, and a plain element with text of its own (a "Label")
//   unless a node around it already takes its name from its content;
// - not: hidden, aria-hidden, display:none, and decorative images and SVGs.
//   Plain wrappers pass their children up to the nearest node.
//
// Controls (buttons, fields, images…) are leaves, and so are canvases: a
// <canvas>, a <video>, and any element marked data-pap-canvas (a slide, a
// game board) is one Canvas node whose pixels are its content, so nothing
// inside it is read (Task 34), apart from its secure parts: each is still a
// node (no value), so its bounds can be blacked out. A list, grid or table with
// more than `viewportRows` rows sends only the rows that show, plus the total
// in rowCount. A secure element (a password field, or anything marked
// data-pap-secure) never carries its value or caret, its text is never read
// (not for its own name, an ancestor's name, a label reference or an
// editable's value), and it stays secure for its element's lifetime. Inside
// an element marked data-pap-see-only, nodes offer no verb but scrolling.
// An element the shell protects (data-pikko-protected: an agent card, an
// approval, a banner) or leaves out (data-pap-omit: the home's thread, a
// never-show app's dock item) is never read at all: no node, no text, not
// as a label. Inside data-pap-no-title, title attributes (hover text) are
// never read; a data-pap-no-value field's value and caret are never read.
//
// The root also offers the page's app verbs (verbs.ts): the node a verb is
// chosen from. A see-only root offers none.
//
// A page that isn't ours (`outside`, outside.ts has the rules) is read as a
// person sees it: text nobody can see is dropped, a label for screen readers
// is kept only on a control with no visible words (and marked), open shadow
// DOM is read, and frames, closed shadow roots and left-out parts are closed
// boxes that say so. Card and bank fields are secure too. Its root offers no
// app verbs. Without `outside`, nothing here changes.
//
// Bounds are layout points (CSS px), relative to the surface's top-left
// corner, whatever the screen's scale: the host's own rects are points too.
// A page in a frame (an Office tab) adds where its frame is in the window.
// While its frame isn't shown (another tab is), nothing in it is anywhere on
// screen: every node is offscreen, has no bounds and no focus, whatever the
// page's own layout says. Its root and verbs stay, so it can still be asked to
// do things by name.
import {
  LEAF,
  NAME_FROM_CONTENT,
  PRESSABLE,
  SELECTABLE,
  TEXT_ENTRY,
  VIEWPORT_ROWS,
  isEditableRoot,
  roleOf,
  type RoleInfo,
} from "./roles";
import { cpToUtf16, editableText, isBlock, utf16ToCp } from "./text";
import { verbDescriptors } from "./verbs";
import {
  BOX,
  MARKS,
  Sight,
  addressOf,
  closedShadow,
  outsideSecret,
  expectFromNode,
  flatChildren,
  frameName,
  isFrame,
  isSvgLink,
  methodOf,
  riskFloor,
  targetOf,
  UNCHECKABLE,
  sameWords,
  scrub,
  shapeOf,
  visibleText,
  type InvokeExpect,
} from "./outside";
import {
  STANDARD_VERBS as V,
  STATE,
  type PapRect,
  type PapRelationJson,
  type PapRole,
  type PapTextInfoJson,
  type PapValueJson,
  type RelationKind,
} from "./types";

/** A node with every field present, defaults included. */
export interface FullNode {
  id: number;
  key: string;
  role: PapRole;
  roleRaw: string;
  name: string;
  description: string;
  value?: PapValueJson;
  states: number;
  bounds: PapRect;
  children: number[];
  actions: number[];
  relations: PapRelationJson[];
  text?: PapTextInfoJson;
  rowCount: number;
}

/** One walk's tree. */
export interface Tree {
  root: number;
  /** Every node, parents before children, children in reading order. */
  order: FullNode[];
  byId: Map<number, FullNode>;
  parent: Map<number, number>;
  els: Map<number, Element>;
  /** The focused node's id, 0 when none. */
  focus: number;
  /** An outside page's open shadow roots the walk read (their changes are
   * watched too). */
  shadows: ShadowRoot[];
  /** The page isn't ours: its descriptions start with Plutos's marks. */
  outside: boolean;
}

export interface Limits {
  /** Lists, grids and tables with more rows are sent viewport-only. */
  viewportRows: number;
  /** The walk stops adding nodes past this many (a huge DOM). */
  maxNodes: number;
  /** ... and visiting elements past this many (plain wrappers included). */
  maxVisits: number;
  /** ... and descending past this depth. */
  maxDepth: number;
}

/** Names, descriptions and keys are cut to this many code points (at most
 * 4 KB as UTF-8, the string table's limit). */
const TEXT_MAX = 1000;
/** Text deeper than this under a node is not read (no unbounded recursion). */
const TEXT_DEPTH = 256;
/** Targets kept per relation. */
const TARGETS_MAX = 64;
const SKIP_TAGS = new Set(["SCRIPT", "STYLE", "TEMPLATE", "NOSCRIPT", "HEAD", "META", "LINK", "TITLE", "BR", "WBR"]);
const RELATIONS: [attr: string, kind: RelationKind][] = [
  ["aria-labelledby", "labelled_by"],
  ["aria-controls", "controls"],
  ["aria-errormessage", "error_message"],
];
const VALUE_NOW_ROLES = new Set<PapRole>(["Slider", "SpinButton", "ScrollBar", "ProgressIndicator", "Meter", "Splitter"]);
const SECURE_AUTOCOMPLETE = /\b(current-password|new-password|one-time-code)\b/i;

interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

interface Ctx {
  /** Inside a viewport-only container: its rows, and where they show. */
  rows?: Set<Element>;
  rowClip?: Box;
  /** A node around takes its name from its content. */
  named: boolean;
  inert: boolean;
}

/** Elements found secure once stay secure: a password field shown as text
 * ("show password") still never sends its value. */
const secureEls = new WeakSet<Element>();

/** `el` stays secure from now on (an outside page's card field). */
export function markSecure(el: Element) {
  secureEls.add(el);
}

export function isSecure(el: Element): boolean {
  if (secureEls.has(el)) return true;
  if (
    el.hasAttribute("data-pap-secure") ||
    (el instanceof HTMLInputElement && (el.type === "password" || SECURE_AUTOCOMPLETE.test(el.autocomplete)))
  ) {
    secureEls.add(el);
    return true;
  }
  return false;
}

/** Keeps ids for elements across walks: from 1, never reused. */
export class TreeBuilder {
  private ids = new WeakMap<Element, number>();
  private next = 1;

  idOf(el: Element): number {
    let id = this.ids.get(el);
    if (id === undefined) {
      id = this.next++;
      this.ids.set(el, id);
    }
    return id;
  }

  /** The id of an element in the last walk, if it has one. */
  peek(el: Element): number | undefined {
    return this.ids.get(el);
  }

  /** An element left the tree: if it comes back, it gets a new id. */
  retire(el: Element) {
    this.ids.delete(el);
  }

  /** `outside`: the page isn't ours (outside.ts). */
  build(root: Element, limits: Limits, outside = false): Tree {
    return new Walk(this, root, limits, outside).run();
  }
}

class Walk {
  private tree: Tree;
  private count = 0;
  private visits = 0;
  private cut = false;
  private cutMarked = false;
  private readonly active: Element | null;
  private readonly sel: Selection | null;
  private readonly pending: [FullNode, RelationKind, Element[]][] = [];
  /** Where the page is in the surface; null while its frame isn't shown. */
  private readonly origin = frameOrigin();
  /** What a person can see, on an outside page. */
  private readonly sight: Sight | null;

  constructor(
    private b: TreeBuilder,
    private root: Element,
    private limits: Limits,
    outside: boolean,
  ) {
    this.tree = { root: 0, order: [], byId: new Map(), parent: new Map(), els: new Map(), focus: 0, shadows: [], outside };
    this.active = this.origin ? (outside ? deepActive() : document.activeElement) : null;
    this.sel = document.getSelection();
    this.sight = outside ? new Sight() : null;
    if (outside) markCardFields(root);
  }

  run(): Tree {
    const viewport: Box = { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight };
    const top: number[] = [];
    this.visit(this.root, viewport, { named: false, inert: false }, 0, top);
    const t = this.tree;
    t.root = top[0] ?? 0;
    for (const [node, kind, els] of this.pending) {
      const targets = els.flatMap((e) => {
        const id = this.b.peek(e);
        return id !== undefined && t.byId.has(id) ? [id] : [];
      });
      if (targets.length) node.relations.push({ kind, targets });
    }
    const focus = this.active ? this.b.peek(this.active) : undefined;
    t.focus = focus !== undefined && t.byId.has(focus) ? focus : 0;
    return t;
  }

  /** Adds the ids of `el`'s nodes (itself, or its children's when it is a
   * plain wrapper) to `out`. */
  private visit(el: Element, clip: Box, ctx: Ctx, depth: number, out: number[]) {
    if (this.count >= this.limits.maxNodes || ++this.visits > this.limits.maxVisits) {
      this.cut = true;
      return;
    }
    const isRoot = el === this.root;
    const sight = this.sight;
    if (!isRoot) {
      if (SKIP_TAGS.has(el.tagName.toUpperCase())) return;
      // On an outside page these hide nothing a person sees: what shows is read.
      if (!sight && (el.hasAttribute("hidden") || el.getAttribute("aria-hidden") === "true")) return;
      if (!sight && isUnread(el)) return;
      if (el instanceof HTMLInputElement && el.type === "hidden") return;
      // A row of a viewport-only container counts only where it shows.
      if (ctx.rows?.has(el) && !meets(el.getBoundingClientRect(), ctx.rowClip!)) return;
    }
    const shown = rendered(el);
    if (shown === "none" && !isRoot) return;
    if (sight && !isRoot) {
      // Too faint to see: nothing in it is read.
      if (sight.faint(el)) return;
      // What can't be read is one closed box that says so.
      const box = isUnread(el) ? BOX.leftOut : isFrame(el) ? frameName(el) : closedShadow(el) ? BOX.unreadable : null;
      if (box !== null) {
        if (shown === "box") out.push(this.box(el, isFrame(el) ? "Iframe" : "Group", box, clip, ctx.inert || el.hasAttribute("inert")));
        return;
      }
      if (outsideSecret(el)) markSecure(el);
    }
    const inert = ctx.inert || el.hasAttribute("inert");
    const info = sight ? outsideRole(el) : roleOf(el);
    const ownText = sight ? hasVisibleOwnText(el, sight) : hasOwnText(el);
    const rect = el.getBoundingClientRect();
    const sb = scrollBox(el);
    const inner = sb === "none" ? clip : intersect(clip, paddingBox(el, rect));
    // A secure element is always one node, and nothing in it is walked.
    const secret = !isRoot && isSecure(el);
    const include = isRoot || (shown === "box" && (secret || wanted(el, info, ownText, ctx)));
    if (!include && secret) return;
    if (!include) {
      if (depth < this.limits.maxDepth) this.kids(el, inner, { ...ctx, inert }, depth + 1, out);
      return;
    }

    const node = this.node(el, info, ownText, rect, clip, sb === "scroll", inert, isRoot);
    // An outside page has no app verbs of ours.
    if (isRoot && !sight && !(node.states & STATE.SEE_ONLY)) node.actions.push(...verbDescriptors().map((d) => d.index));
    out.push(node.id);
    if (node.role === "Canvas" && !isSecure(el) && depth < this.limits.maxDepth) {
      // A canvas is its pixels, but a secure part inside it is still a node,
      // so its bounds can be blacked out (Task 34). Nothing else is read.
      this.securesIn(el, inner, { ...ctx, inert, rows: undefined, rowClip: undefined }, depth + 1, node.children);
      for (const c of node.children) this.tree.parent.set(c, node.id);
      return;
    }
    if (LEAF.has(node.role) || isSecure(el) || depth >= this.limits.maxDepth) return;

    const kidCtx: Ctx = { named: ctx.named || NAME_FROM_CONTENT.has(node.role), inert, rows: ctx.rows, rowClip: ctx.rowClip };
    const rowRoles = VIEWPORT_ROWS[node.role];
    if (rowRoles) {
      const rows = rowsOf(el, rowRoles);
      const declared = Number.parseInt(el.getAttribute("aria-rowcount") ?? "", 10);
      const total = Math.max(rows.length, Number.isFinite(declared) ? declared : 0);
      if (total > this.limits.viewportRows) {
        node.rowCount = total;
        kidCtx.rows = new Set(rows);
        kidCtx.rowClip = intersect(inner, paddingBox(el, rect));
      } else {
        kidCtx.rows = undefined;
        kidCtx.rowClip = undefined;
      }
    }
    this.kids(el, inner, kidCtx, depth + 1, node.children);
    for (const c of node.children) this.tree.parent.set(c, node.id);
    if (this.cut && !this.cutMarked) {
      // The innermost node whose children a cap cut. Its rowCount is the
      // element's child count: an estimate of the original child count
      // (the nodes under plain wrappers that were never walked are unknown).
      this.cutMarked = true;
      if (!node.rowCount) node.rowCount = el.childElementCount;
    }
  }

  /** The outermost secure elements inside `canvas`, each as its one node. */
  private securesIn(canvas: Element, clip: Box, ctx: Ctx, depth: number, out: number[]) {
    for (const s of canvas.querySelectorAll("[data-pap-secure], input")) {
      if (!isSecure(s)) continue;
      let p = s.parentElement;
      while (p && p !== canvas && !isSecure(p)) p = p.parentElement;
      if (p === canvas) this.visit(s, clip, ctx, depth, out);
    }
  }

  private kids(el: Element, clip: Box, ctx: Ctx, depth: number, out: number[]) {
    if (this.sight) {
      // As it renders: an open shadow root's, a slot's assigned elements.
      if (el.shadowRoot) {
        this.tree.shadows.push(el.shadowRoot);
        markCardFields(el.shadowRoot);
      }
      for (const c of flatChildren(el)) if (c instanceof Element) this.visit(c, clip, ctx, depth, out);
      return;
    }
    for (let c = el.firstElementChild; c; c = c.nextElementSibling) this.visit(c, clip, ctx, depth, out);
  }

  /** A closed box (an outside page's frame, closed shadow root or left-out
   * part): Plutos's own name, nothing inside it, nothing to do with it. */
  private box(el: Element, role: PapRole, name: string, clip: Box, inert: boolean): number {
    const id = this.b.idOf(el);
    const rect = el.getBoundingClientRect();
    const node: FullNode = {
      id,
      key: "",
      role,
      roleRaw: "",
      name,
      description: "",
      states: statesOf(el, false, false, inert, this.origin !== null && meets(rect, clip)) & ~STATE.FOCUSED,
      bounds: this.origin ? toRect(rect, this.origin) : { x: 0, y: 0, w: 0, h: 0 },
      children: [],
      actions: [],
      relations: [],
      rowCount: 0,
    };
    this.count++;
    this.tree.order.push(node);
    this.tree.byId.set(id, node);
    this.tree.els.set(id, el);
    return id;
  }

  private node(
    el: Element,
    info: RoleInfo,
    ownText: boolean,
    rect: DOMRect,
    clip: Box,
    scrollable: boolean,
    inert: boolean,
    isRoot: boolean,
  ): FullNode {
    const id = this.b.idOf(el);
    const secure = isSecure(el);
    const role = nodeRole(info, ownText, secure);
    const focused = el === this.active;
    const actions = actionsOf(el, role, secure, scrollable, !this.sight && picksValue(el));
    const said = this.sight ? outsideLabels(el, role, isRoot, secure, actions, this.sight) : null;
    const name = said ? said.name : nameOf(el, role, isRoot, secure);
    // A framed page's root shows exactly when its frame does: that is how the
    // host knows which tab is in front.
    const shows = this.origin !== null && ((isRoot && window.frameElement !== null) || meets(rect, clip));
    const node: FullNode = {
      id,
      key: said ? clean(scrub(el.getAttribute("data-pap-key") ?? "")) : clean(el.getAttribute("data-pap-key") ?? ""),
      role,
      roleRaw: said ? clean(scrub(info.raw ?? "")) : (info.raw ?? ""),
      name,
      description: said ? said.description : descriptionOf(el, name),
      states: statesOf(el, focused, secure, inert, shows),
      bounds: this.origin ? toRect(rect, this.origin) : { x: 0, y: 0, w: 0, h: 0 },
      children: [],
      actions,
      relations: [],
      rowCount: 0,
    };
    // On an outside page, a value is read only as far as a person sees it.
    const valueShows = !this.sight || (isEditableRoot(el) ? this.sight.allTextShows(el) : !hasTextValue(el) || this.sight.fieldShows(el));
    if (!secure && !valueUnread(el) && valueShows) {
      if (isEditableRoot(el)) {
        const et = editableText(el, focused || el.contains(this.active) ? this.sel : null, isSecure);
        node.value = { text: et.text };
        if (et.caret !== undefined) node.text = textInfo(et.caret, et.selectionStart, et.selectionEnd);
      } else {
        node.value = !this.sight && picksValue(el) ? { text: textIn(el) } : valueOf(el, role);
        if (focused) node.text = fieldText(el);
      }
    }
    for (const [attr, kind] of RELATIONS) {
      const els = idrefs(el, attr);
      if (els.length) this.pending.push([node, kind, els.slice(0, TARGETS_MAX)]);
    }
    this.count++;
    this.tree.order.push(node);
    this.tree.byId.set(id, node);
    this.tree.els.set(id, el);
    return node;
  }
}

function nodeRole(info: RoleInfo, ownText: boolean, secure: boolean): PapRole {
  if (info.role === "GenericContainer" && ownText) return "Label";
  if (secure && TEXT_ENTRY.has(info.role)) return "PasswordInput";
  return info.role;
}

/** What `el`'s node offers now, read from the element as it is (an invoke
 * checks this, not the last walk's copy, which may be a frame old). On an
 * outside page, `sight` is what a person sees now. */
export function liveNode(el: Element, sight?: Sight): { role: PapRole; actions: number[]; enabled: boolean; secure: boolean } {
  if (sight && outsideSecret(el)) markSecure(el);
  const secure = isSecure(el);
  const role = nodeRole(sight ? outsideRole(el) : roleOf(el), sight ? hasVisibleOwnText(el, sight) : hasOwnText(el), secure);
  const inert = el.closest("[inert]") !== null;
  // A closed box offers nothing.
  const boxed = sight && (insideUnread(el) || isFrame(el) || closedShadow(el));
  return {
    role,
    actions: boxed ? [] : actionsOf(el, role, secure, scrollBox(el) === "scroll", !sight && picksValue(el)),
    enabled: !isDisabled(el, inert),
    secure,
  };
}

/** What an outside page's `el` would be judged by now: its name, visible
 * words and address, read off its node as the host reads them. */
export function liveExpect(el: Element, isRoot: boolean, sight: Sight): InvokeExpect {
  const live = liveNode(el, sight);
  const said = outsideLabels(el, live.role, isRoot, live.secure, live.actions, sight);
  return expectFromNode(said.name, said.description);
}

// ---------------------------------------------------------------------------
// What is a node
// ---------------------------------------------------------------------------

function wanted(el: Element, info: RoleInfo, ownText: boolean, ctx: Ctx): boolean {
  if (el.hasAttribute("data-pap-key")) return true;
  if (info.presentational) return focusable(el);
  if (info.explicit) return true;
  if (info.role === "SvgRoot") return hasLabel(el) || el.querySelector(":scope > title") !== null;
  if (info.role !== "GenericContainer") return true;
  if (focusable(el) || hasLabel(el)) return true;
  return ownText && !ctx.named;
}

function hasLabel(el: Element): boolean {
  return (
    (el.getAttribute("aria-label") ?? "").trim() !== "" ||
    (el.getAttribute("aria-labelledby") ?? "").trim() !== "" ||
    titleOf(el) !== ""
  );
}

function hasOwnText(el: Element): boolean {
  for (let c = el.firstChild; c; c = c.nextSibling) {
    if (c.nodeType === Node.TEXT_NODE && /\S/.test((c as Text).data)) return true;
  }
  return false;
}

/** A field whose value is text drawn in it. */
function hasTextValue(el: Element): boolean {
  return el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement;
}

/** An outside page's role for `el`: an SVG link is a Link too. */
function outsideRole(el: Element): RoleInfo {
  const info = roleOf(el);
  return !info.explicit && isSvgLink(el) ? { role: "Link", explicit: false, presentational: false } : info;
}

/** `el` has text of its own that a person can see. */
function hasVisibleOwnText(el: Element, sight: Sight): boolean {
  for (const c of flatChildren(el)) if (c.nodeType === Node.TEXT_NODE && sight.textShows(c as Text)) return true;
  return false;
}

/** The focused element, inside open shadow roots too. */
function deepActive(): Element | null {
  let a = document.activeElement;
  while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement;
  return a;
}

/** An outside page's card and bank fields, and fields drawn as discs, in
 * `root` are secure from now on. */
function markCardFields(root: Element | ShadowRoot) {
  for (const f of root.querySelectorAll("input, textarea, select, [contenteditable]")) if (outsideSecret(f)) markSecure(f);
}

/** "box": shown; "contents": not drawn itself, but its children may be
 * (display: contents, visibility: hidden); "none": nothing in it shows. */
function rendered(el: Element): "box" | "contents" | "none" {
  if (typeof el.checkVisibility === "function") {
    if (el.checkVisibility({ visibilityProperty: true })) return "box";
    if (el.checkVisibility()) return "contents";
  } else if (el.getClientRects().length > 0) {
    return "box";
  }
  return getComputedStyle(el).display === "contents" ? "contents" : "none";
}

function focusable(el: Element): boolean {
  if (el.hasAttribute("tabindex") || isEditableRoot(el)) return true;
  switch (el.tagName) {
    case "A":
    case "AREA":
      return el.hasAttribute("href");
    case "INPUT":
      return (el as HTMLInputElement).type !== "hidden";
    case "BUTTON":
    case "SELECT":
    case "TEXTAREA":
    case "SUMMARY":
    case "IFRAME":
      return true;
  }
  return false;
}

/** The rows of a viewport-only container: its own, not a nested one's. */
function rowsOf(container: Element, rowRoles: ReadonlySet<PapRole>): Element[] {
  const out: Element[] = [];
  const candidates = container.querySelectorAll("[role], tr, li, option");
  for (const r of candidates) {
    if (!rowRoles.has(roleOf(r).role)) continue;
    let p = r.parentElement;
    while (p && p !== container && !VIEWPORT_ROWS[roleOf(p).role]) p = p.parentElement;
    if (p === container) out.push(r);
  }
  return out;
}

// ---------------------------------------------------------------------------
// Fields
// ---------------------------------------------------------------------------

/** Whitespace and control characters as single spaces, trimmed, cut to
 * TEXT_MAX code points. */
function clean(s: string): string {
  const t = s.replace(/[\s\u0000-\u001f\u007f]+/g, " ").trim();
  return t.length > TEXT_MAX ? t.slice(0, cpToUtf16(t, TEXT_MAX)) : t;
}

/** The visible text in `el`, words of separate blocks apart, stopping once
 * there is more than a name needs (a huge subtree costs no more). */
function textIn(el: Element): string {
  const parts: string[] = [];
  let size = 0;
  const walk = (n: Node, depth = 0): boolean => {
    if (depth > TEXT_DEPTH) return true;
    if (n.nodeType === Node.TEXT_NODE) {
      const d = (n as Text).data;
      parts.push(d);
      size += d.length;
      return size < TEXT_MAX * 2;
    }
    if (n.nodeType !== Node.ELEMENT_NODE) return true;
    const e = n as Element;
    if (
      SKIP_TAGS.has(e.tagName.toUpperCase()) ||
      e.hasAttribute("hidden") ||
      e.getAttribute("aria-hidden") === "true" ||
      isSecure(e) ||
      isUnread(e)
    ) {
      return true;
    }
    if (e.tagName === "IMG") {
      parts.push(` ${e.getAttribute("alt") ?? ""} `);
      return true;
    }
    if (e instanceof HTMLInputElement || e instanceof HTMLTextAreaElement || e instanceof HTMLSelectElement) return true;
    const block = e !== el && (isBlock(e) || e.hasAttribute("role"));
    if (block) parts.push(" ");
    for (let c = e.firstChild; c; c = c.nextSibling) if (!walk(c, depth + 1)) return false;
    if (block) parts.push(" ");
    return true;
  };
  walk(el);
  return clean(parts.join(""));
}

function idrefs(el: Element, attr: string): Element[] {
  const v = el.getAttribute(attr);
  if (!v) return [];
  const doc = el.ownerDocument;
  return v
    .trim()
    .split(/\s+/)
    .slice(0, TARGETS_MAX)
    .flatMap((id) => {
      const t = doc.getElementById(id);
      return t ? [t] : [];
    });
}

/** What marks an element the shell protects from computer control (an
 * agent card, an approval, a banner). The same name as protect.ts's
 * PROTECTED_ATTR, not imported: that module pulls in the shell's bridge,
 * which an app page must never load. */
const PROTECTED_ATTR = "data-pikko-protected";

/** Leaves an element and everything in it out of the tree. */
const OMIT_ATTR = "data-pap-omit";
const UNREAD = `[${PROTECTED_ATTR}], [${OMIT_ATTR}]`;

/** `el` is protected by the shell or left out: it and everything in it are
 * never read. */
function isUnread(el: Element): boolean {
  return el.hasAttribute(PROTECTED_ATTR) || el.hasAttribute(OMIT_ATTR);
}

/** `el` or an element around it is never read. */
function insideUnread(el: Element): boolean {
  return el.closest(UNREAD) !== null;
}

/** `el`'s hover text, unless it is inside data-pap-no-title. */
function titleOf(el: Element): string {
  if (el.closest("[data-pap-no-title]")) return "";
  return clean(el.getAttribute("title") ?? "");
}

/** `el`'s value is never read (an ask field's draft). */
function valueUnread(el: Element): boolean {
  return el.hasAttribute("data-pap-no-value");
}

/** `el` or an element around it is secure. */
export function insideSecure(el: Element): boolean {
  for (let e: Element | null = el; e; e = e.parentElement) if (isSecure(e)) return true;
  return false;
}

function refText(el: Element, attr: string): string {
  return clean(
    idrefs(el, attr)
      .filter((t) => !insideSecure(t) && !insideUnread(t))
      .map((t) => clean(t.getAttribute("aria-label") ?? "") || textIn(t))
      .join(" "),
  );
}

/** `el`'s name. `upto` "labels": only a label's (anything but its content
 * and hover text), "" if it has none. */
function nameOf(el: Element, role: PapRole, isRoot: boolean, secure: boolean, upto: "all" | "labels" = "all"): string {
  const by = refText(el, "aria-labelledby");
  if (by) return by;
  const label = clean(el.getAttribute("aria-label") ?? "");
  if (label) return label;
  if (isRoot) {
    const title = clean(document.title);
    if (title) return title;
  }
  if (el instanceof HTMLInputElement && ["button", "submit", "reset"].includes(el.type)) {
    const v = clean(el.value);
    if (v) return v;
  }
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement) {
    const labels = [...(el.labels ?? [])]
      .filter((l) => !insideSecure(l) && !insideUnread(l))
      .map(textIn)
      .filter(Boolean)
      .join(" ");
    if (labels) return clean(labels);
    const ph = clean(el.getAttribute("placeholder") ?? "");
    if (ph) return ph;
  }
  if (el.tagName === "IMG" || el.tagName === "AREA" || (el instanceof HTMLInputElement && el.type === "image")) {
    const alt = clean(el.getAttribute("alt") ?? "");
    if (alt) return alt;
  }
  const caption = { FIELDSET: "legend", FIGURE: "figcaption", TABLE: "caption" }[el.tagName];
  if (caption) {
    const c = el.querySelector(`:scope > ${caption}`);
    if (c && !insideSecure(c) && !insideUnread(c)) {
      const t = textIn(c);
      if (t) return t;
    }
  }
  if (el.tagName === "svg") {
    const t = el.querySelector(":scope > title");
    if (t) return clean(t.textContent ?? "");
  }
  if (upto === "labels") return "";
  if (NAME_FROM_CONTENT.has(role) && !secure) {
    const t = textIn(el);
    if (t) return t;
  }
  return titleOf(el);
}

/** Roles that are pictures: their name says what they show. */
const PICTURES = new Set<PapRole>(["Image", "SvgRoot", "Canvas", "Video"]);
/** Words of a "the screen shows" mark, at most this many code points. */
const SHOWN_MAX = 300;

/** An outside page's name and description of `el` (outside.ts): the name
 * is what the screen shows, a label for screen readers only on a control
 * (or a picture) with no visible words, and the description starts with
 * Plutos's marks. Nothing a person can't see is read, but such a label. */
function outsideLabels(
  el: Element,
  role: PapRole,
  isRoot: boolean,
  secure: boolean,
  actions: number[],
  sight: Sight,
): { name: string; description: string } {
  const page = (s: string) => clean(scrub(s));
  const unseen = (e: Element) => isSecure(e) || isUnread(e);
  const seen = (e: Element) => visibleText(e, sight, unseen);
  if (isRoot) return { name: page(nameOf(el, role, true, secure)), description: "" };
  const label = page(nameOf(el, role, false, secure, "labels"));
  const fromContent = NAME_FROM_CONTENT.has(role) && !secure;
  // The words it shows: the first of its visible label text, its own words
  // (a button's value, a caption) and its content.
  let shown = "";
  const refs = idrefs(el, "aria-labelledby").filter((t) => !insideSecure(t) && !insideUnread(t));
  if (refs.length) shown = page(refs.map(seen).join(" "));
  const field = el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement ? el : null;
  if (!shown && field) {
    // A placeholder's colour can't be read for sure: it is never counted
    // as shown, only as a label for screen readers.
    shown = page([...(field.labels ?? [])].filter((l) => !insideSecure(l) && !insideUnread(l)).map(seen).join(" "));
  }
  if (!shown && el instanceof HTMLInputElement && ["button", "submit", "reset"].includes(el.type) && sight.fieldShows(el)) shown = page(el.value);
  if (!shown) {
    const caption = { FIELDSET: "legend", FIGURE: "figcaption", TABLE: "caption" }[el.tagName];
    const c = caption ? el.querySelector(`:scope > ${caption}`) : null;
    if (c && !insideSecure(c) && !insideUnread(c)) shown = page(seen(c));
  }
  if (!shown && fromContent) shown = page(seen(el));
  shown = clean(shown.slice(0, cpToUtf16(shown, SHOWN_MAX)));

  const acts = actions.some((a) => a !== V.scroll_into_view && a !== V.scroll_by);
  let name: string;
  // A label for screen readers names a control; anything else is named by
  // the words it shows.
  if (label && (acts || PICTURES.has(role) || !shown)) name = label;
  else if (shown && (fromContent || !acts)) name = shown;
  else name = page((fromContent ? textIn(el) : "") || titleOf(el));
  const marks: string[] = [];
  if (shown) {
    if (!sameWords(name, shown)) marks.push(MARKS.screenShows(shown));
  } else if (name) {
    // A label for screen readers is kept only where nothing shows words.
    if (acts || PICTURES.has(role)) marks.push(MARKS.notShown);
    else name = "";
  }
  if (acts) {
    const shape = shapeOf(el);
    const address = addressOf(el);
    if (address === UNCHECKABLE) marks.push(MARKS.uncheckable);
    else if (address) marks.push(shape === "link" ? MARKS.link(address) : MARKS.form(address));
    const method = methodOf(el);
    if (method) marks.push(MARKS.method(method));
    const target = targetOf(el);
    if (target) marks.push(MARKS.target(target));
    // Every control says what it does (44f judges a press by it): a
    // button with no shape mark counts as send.
    marks.push(MARKS.shape(shape));
    const floor = riskFloor(el, shape);
    if (floor !== "read") marks.push(MARKS.risk(floor));
  }
  // The page's own description, only as far as it shows.
  const said = page(
    idrefs(el, "aria-describedby")
      .filter((t) => !insideSecure(t) && !insideUnread(t))
      .map(seen)
      .join(" "),
  );
  if (said && !sameWords(said, name)) marks.push(said);
  return { name, description: clean(marks.join(" ")) };
}

function descriptionOf(el: Element, name: string): string {
  const by = refText(el, "aria-describedby");
  if (by) return by;
  const d = clean(el.getAttribute("aria-description") ?? "");
  if (d) return d;
  const title = titleOf(el);
  return title !== name ? title : "";
}

function isDisabled(el: Element, inert: boolean): boolean {
  return inert || el.getAttribute("aria-disabled") === "true" || safeMatches(el, ":disabled");
}

function statesOf(el: Element, focused: boolean, secure: boolean, inert: boolean, shows: boolean): number {
  let s = 0;
  if (!isDisabled(el, inert)) s |= STATE.ENABLED;
  if (focused) s |= STATE.FOCUSED;
  if (el.getAttribute("aria-selected") === "true" || (el instanceof HTMLOptionElement && el.selected)) s |= STATE.SELECTED;
  if (
    el.getAttribute("aria-checked") === "true" ||
    el.getAttribute("aria-pressed") === "true" ||
    (el instanceof HTMLInputElement && (el.type === "checkbox" || el.type === "radio") && el.checked)
  ) {
    s |= STATE.CHECKED;
  }
  const details = el instanceof HTMLDetailsElement ? el : el.tagName === "SUMMARY" ? el.parentElement : null;
  if (el.getAttribute("aria-expanded") === "true" || (details instanceof HTMLDetailsElement && details.open)) {
    s |= STATE.EXPANDED;
  }
  if (el.getAttribute("aria-busy") === "true") s |= STATE.BUSY;
  if (!shows) s |= STATE.OFFSCREEN;
  if (secure) s |= STATE.SECURE;
  if (el.getAttribute("aria-required") === "true" || (el as { required?: unknown }).required === true) s |= STATE.REQUIRED;
  const invalid = el.getAttribute("aria-invalid");
  if (invalid !== null && invalid !== "false") s |= STATE.INVALID;
  if (el.closest("[data-pap-see-only]")) s |= STATE.SEE_ONLY;
  return s;
}

function safeMatches(el: Element, sel: string): boolean {
  try {
    return el.matches(sel);
  } catch {
    return false;
  }
}

function valueOf(el: Element, role: PapRole): PapValueJson | undefined {
  const num = (n: number): PapValueJson | undefined => (Number.isFinite(n) ? { number: n } : undefined);
  if (el instanceof HTMLInputElement) {
    if (el.type === "range") return num(el.valueAsNumber);
    if (["checkbox", "radio", "button", "submit", "reset", "image", "file", "hidden"].includes(el.type)) return undefined;
    return { text: el.value };
  }
  if (el instanceof HTMLTextAreaElement) return { text: el.value };
  if (el instanceof HTMLSelectElement) {
    return { text: [...el.selectedOptions].map((o) => clean(o.label || o.text)).join(", ") };
  }
  if (el instanceof HTMLProgressElement || el instanceof HTMLMeterElement) return num(el.value);
  const now = el.getAttribute("aria-valuenow");
  if (now !== null && VALUE_NOW_ROLES.has(role)) return num(Number.parseFloat(now));
  return undefined;
}

function textInfo(caret: number, start?: number, end?: number): PapTextInfoJson {
  return start === undefined || end === undefined || start === end ? { caret } : { caret, selectionStart: start, selectionEnd: end };
}

/** Caret and selection of a focused input or textarea, in code points. */
function fieldText(el: Element): PapTextInfoJson | undefined {
  if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement)) return undefined;
  try {
    const { selectionStart: s, selectionEnd: e, value } = el;
    if (s === null || e === null) return undefined;
    const start = utf16ToCp(value, s);
    const end = utf16ToCp(value, e);
    return textInfo(el.selectionDirection === "backward" ? start : end, start, end);
  } catch {
    return undefined;
  }
}

/** A choice an app's page draws itself (role="combobox", not a <select>) and
 * marks as taking set_value: its words are its value. Ours only; an outside
 * page's mark says nothing. */
export function picksValue(el: Element): boolean {
  return el.getAttribute("role") === "combobox" && el.hasAttribute("data-pap-settable");
}

function actionsOf(el: Element, role: PapRole, secure: boolean, scrollable: boolean, picks: boolean): number[] {
  const a: number[] = [];
  if (PRESSABLE.has(role)) a.push(V.press);
  if (focusable(el)) a.push(V.focus);
  const readOnly =
    el.getAttribute("aria-readonly") === "true" ||
    ((el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) && el.readOnly);
  // Only what the set_value verb can set: a native field or an editable
  // root (an ARIA slider or spin button the app draws has no value to set).
  const native = el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement;
  const settable =
    picks ||
    isEditableRoot(el) ||
    (native && (TEXT_ENTRY.has(role) || ["Slider", "SpinButton", "ComboBox", "ColorWell"].includes(role)));
  if (!secure && !readOnly && settable) a.push(V.set_value);
  if (SELECTABLE.has(role) || (el.hasAttribute("aria-selected") && ["Row", "Cell", "GridCell"].includes(role))) {
    a.push(V.select);
  }
  if (el.hasAttribute("aria-expanded") || el.tagName === "DETAILS" || el.tagName === "SUMMARY") a.push(V.expand, V.collapse);
  // An app marks the elements it draws a context menu for.
  if (el.hasAttribute("data-pap-context-menu")) a.push(V.context_menu);
  if (a.length) a.push(V.scroll_into_view);
  if (scrollable && !LEAF.has(role)) a.push(V.scroll_by);
  // A part the app publishes to be read only (Settings' pages, whose every
  // change goes through agentd's set_pref tiers): it may be scrolled to read
  // it, nothing more, so an invoke of any other verb there is refused.
  if (el.closest("[data-pap-see-only]")) return a.filter((v) => v === V.scroll_into_view || v === V.scroll_by);
  return a;
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

const I32 = 2 ** 31 - 1;
const i32 = (n: number) => Math.max(-I32, Math.min(I32, Math.round(n)));

/** Where this page's viewport is in the surface: 0,0 unless the page is in a
 * frame, whose content box it then fills. Null while that frame has no box (a
 * tab that isn't shown): inside it, the page's own rectangles and
 * checkVisibility() still read as if it were. */
function frameOrigin(): { x: number; y: number } | null {
  const frame = window.frameElement;
  if (!frame) return { x: 0, y: 0 };
  if (frame.getClientRects().length === 0) return null;
  const r = frame.getBoundingClientRect();
  return { x: r.left + frame.clientLeft, y: r.top + frame.clientTop };
}

/** Layout points (CSS px), relative to the surface, whose `origin` the
 * viewport is at. */
function toRect(r: DOMRect, origin: { x: number; y: number }): PapRect {
  return { x: i32(r.left + origin.x), y: i32(r.top + origin.y), w: Math.max(0, i32(r.width)), h: Math.max(0, i32(r.height)) };
}

function meets(r: DOMRect | Box, clip: Box): boolean {
  return !(r.right <= clip.left || r.left >= clip.right || r.bottom <= clip.top || r.top >= clip.bottom);
}

function intersect(a: Box, b: Box): Box {
  return {
    left: Math.max(a.left, b.left),
    top: Math.max(a.top, b.top),
    right: Math.min(a.right, b.right),
    bottom: Math.min(a.bottom, b.bottom),
  };
}

function paddingBox(el: Element, r: DOMRect): Box {
  const left = r.left + el.clientLeft;
  const top = r.top + el.clientTop;
  return { left, top, right: left + el.clientWidth, bottom: top + el.clientHeight };
}

/** Whether `el` clips its overflowing content, and whether one can scroll
 * it. Reads the style only when something overflows. */
function scrollBox(el: Element): "none" | "clip" | "scroll" {
  if (el.scrollHeight <= el.clientHeight && el.scrollWidth <= el.clientWidth) return "none";
  const s = getComputedStyle(el);
  const scroll = (v: string) => v === "auto" || v === "scroll";
  if (scroll(s.overflowX) || scroll(s.overflowY)) return "scroll";
  const clips = (v: string) => v === "hidden" || v === "clip";
  return clips(s.overflowX) || clips(s.overflowY) ? "clip" : "none";
}
