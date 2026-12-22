// Rules for a page that isn't ours (an outside website, read through the
// browser add-on): nothing it says about itself is believed. A provider
// started with `outside: true` uses them; our own pages never do.
//
// - The assistant reads what a person can see, and when it can't be sure,
//   it doesn't read. Text is kept only when it is drawn plainly (no filter,
//   mask, clip-path or blending around it, not shrunk below half size), big
//   enough, on at most 64 lines, standing out from a ground known for sure
//   and really under it (the canvas when nothing has a background; never a
//   picture, a gradient, a see-through or blended background, nor one whose
//   painted box doesn't hold the text), inside every clip, in the window,
//   and at five points of every line the text's own element is on top with
//   nothing between it and its ground, nor anything hit testing can't find
//   over it (an element that takes no pointer, a positioned ::before or
//   ::after of anything but the text's own element). Field values, editable
//   text and a button's own words pass the same checks; a placeholder never
//   counts as shown. `hidden` and `aria-hidden` hide nothing: what shows is
//   read.
// - A label for screen readers (aria-label, aria-labelledby, alt, title,
//   hidden text) names only a control (or a picture) with no visible words,
//   and is then marked "not shown on screen". When a control's name differs
//   from the words it shows, the node says what the screen shows. Anything
//   else is named by what it shows.
// - What can't be read is one closed box that says so: a frame (another
//   site's or not), a closed shadow root, a part the page left out
//   (data-pap-omit, or the shell's own data-pikko-protected used by a page).
//   Open shadow DOM is read.
// - Card numbers, expiry dates, security codes, PINs and bank accounts are
//   secure, found by autocomplete, then by the field's name, id, labels and
//   the words around it, and by a value that is or starts a card number. So
//   is a field drawn as discs (text-security), as a password is.
// - A press (or any verb that acts) is checked as it starts: the host's
//   `expect` (name, visible words, full link or form address, method,
//   target, as it judged them) must hold exactly, the address must be one
//   that can be compared whole, and the element must be on top where a
//   person would press it, with nothing painted over it.
//
// Marks. What Plutos says about a node of an outside page goes in front of
// its description, each between \u27e6 and \u27e7. A page can never write those
// two characters nor look-alikes: they are taken out of every string read
// from it (scrub), so every mark in a description is ours:
//
//   the screen shows: WORDS   the control's name differs from what it shows
//   not shown on screen       the control shows no words; its name is a
//                             label for screen readers
//   goes to: URL              a link's full address
//   form sends to: URL        the address of the form a button submits
//   address can't be checked  too long, with credentials, or not http(s),
//                             mailto or tel: an action is refused
//   method: get|post|dialog   a submit's method
//   opens in: TARGET          where a link or a submit opens
//   shape: submit|search|link|other
//                             what the control does, whatever it says (on
//                             every control)
//   risk at least: RISK       the highest of the page's data-pap-risk and
//                             the shape (a submit is send, except a plain
//                             search): a floor, never a ceiling
//
// The host builds an invoke's `expect` from the node it judged with
// expectFromNode, and the page checks it with the same function.
import { CARD_AUTOCOMPLETE_SOURCE, CARD_WORDS_SOURCE, SECRET_WORDS_SOURCE } from "./secretWords";
import type { Risk } from "./types";

/** What the host judged, sent with an invoke on an outside page, as
 * expectFromNode reads it off the node: its name, the words it showed ("" for
 * none), and for a link or a submit its full address (UNCHECKABLE when it
 * can't be compared), the form's method and where it opens ("" for none). */
export interface InvokeExpect {
  name: string;
  shown: string;
  address: string;
  method: string;
  target: string;
}

export type Shape = "submit" | "search" | "link" | "other";

const OPEN = "\u27e6";
const CLOSE = "\u27e7";
export const MARK_OPEN = OPEN;
export const MARK_CLOSE = CLOSE;
const mark = (s: string) => `${OPEN}${s}${CLOSE}`;
export const MARKS = {
  screenShows: (words: string) => mark(`the screen shows: ${words}`),
  notShown: mark("not shown on screen"),
  link: (url: string) => mark(`goes to: ${url}`),
  form: (url: string) => mark(`form sends to: ${url}`),
  uncheckable: mark("address can't be checked"),
  method: (m: string) => mark(`method: ${m}`),
  target: (t: string) => mark(`opens in: ${t}`),
  shape: (s: Shape) => mark(`shape: ${s}`),
  risk: (r: Risk) => mark(`risk at least: ${r}`),
} as const;

/** An address too long, or of a kind (credentials in it, a script, data)
 * that can't be compared: an action on it is refused. A page can't write it
 * (scrub). */
export const UNCHECKABLE = mark("uncheckable");

/** The names Plutos gives what it can't read. */
export const BOX = {
  frame: (host: string) => `Part of this page belongs to ${host}`,
  unreadable: "A part of this page that can't be read",
  leftOut: "Something here was left out by the page",
} as const;

/** Brackets that look like a mark's, and characters that change how text
 * shows without showing (direction overrides, zero-width joiners). */
const LOOKALIKE = /[\u27e6\u27e7\u301a\u301b\u27ea\u27eb\u27ec\u27ed\u2772\u2773\u2983\u2984\u3010\u3011\u3016\u3017\u3018\u3019\u298b\u298c]/g;
const INVISIBLE = /[\u200b-\u200f\u202a-\u202e\u2060-\u2064\u2066-\u2069\u061c\ufeff\u00ad]/g;

/** Words of a page as Plutos passes them on: in NFKC, with no mark
 * brackets or look-alikes (a page can't write a mark of ours, nor seem to)
 * and no invisible direction or joining characters. */
export function scrub(s: string): string {
  return s.normalize("NFKC").replace(INVISIBLE, "").replace(LOOKALIKE, " ");
}

/** Words compared as a person reads them: every letter, digit, symbol and
 * punctuation mark counts; only case and spacing don't. */
export function sameWords(a: string, b: string): boolean {
  const norm = (s: string) => s.normalize("NFKC").toLowerCase().replace(/\s+/g, " ").trim();
  return norm(a) === norm(b);
}

/** What the host expects of a node it judged: read off its name and the
 * marks in its description. */
export function expectFromNode(name: string, description: string): InvokeExpect {
  const get = (prefix: string): string | undefined => {
    const at = description.indexOf(`${OPEN}${prefix}`);
    if (at < 0) return undefined;
    const end = description.indexOf(CLOSE, at);
    return end < 0 ? undefined : description.slice(at + OPEN.length + prefix.length, end);
  };
  const screen = get("the screen shows: ");
  const notShown = description.includes(MARKS.notShown);
  const address = description.includes(MARKS.uncheckable) ? UNCHECKABLE : (get("goes to: ") ?? get("form sends to: ") ?? "");
  return {
    name,
    shown: screen ?? (notShown ? "" : name),
    address,
    method: get("method: ") ?? "",
    target: get("opens in: ") ?? "",
  };
}

/** Only Plutos's marks of a description, the page's own words left out. */
export function marksOf(description: string): string {
  return (description.match(/\u27e6[^\u27e6\u27e7]*\u27e7/g) ?? []).join(" ");
}

/** A well-formed expect, or undefined. */
export function readExpect(v: unknown): InvokeExpect | undefined {
  if (!v || typeof v !== "object") return undefined;
  const e = v as Record<string, unknown>;
  const keys = ["name", "shown", "address", "method", "target"] as const;
  if (!keys.every((k) => typeof e[k] === "string")) return undefined;
  return { name: e.name as string, shown: e.shown as string, address: e.address as string, method: e.method as string, target: e.target as string };
}

/** Whether what the page shows now is exactly what was judged. An address
 * that can't be compared never matches. */
export function sameExpect(judged: InvokeExpect, now: InvokeExpect): boolean {
  if (judged.address === UNCHECKABLE || now.address === UNCHECKABLE) return false;
  return (
    judged.name === now.name &&
    judged.shown === now.shown &&
    judged.address === now.address &&
    judged.method === now.method &&
    judged.target === now.target
  );
}

// ---------------------------------------------------------------------------
// Shape and risk
// ---------------------------------------------------------------------------

const RISK_ORDER: Risk[] = ["read", "change", "send", "delete", "spend"];
export const higher = (a: Risk, b: Risk): Risk => (RISK_ORDER.indexOf(a) >= RISK_ORDER.indexOf(b) ? a : b);

/** The form `el` submits, if pressing it submits one. */
function submits(el: Element): HTMLFormElement | null {
  if (el instanceof HTMLButtonElement) return el.type === "submit" ? el.form : null;
  if (el instanceof HTMLInputElement) return el.type === "submit" || el.type === "image" ? el.form : null;
  return null;
}

/** A form's own property, never a field of it that the page named the same
 * (`<input name="action">` shadows `form.action`). */
function formProp<K extends "action" | "elements">(form: HTMLFormElement, k: K): HTMLFormElement[K] {
  return Object.getOwnPropertyDescriptor(HTMLFormElement.prototype, k)!.get!.call(form) as HTMLFormElement[K];
}
const attrOf = (e: Element, name: string) => Element.prototype.getAttribute.call(e, name);

/** The name a search box goes by. */
const SEARCH_NAMES = /^(q|query|search|search_query|s|k|keywords?|term|text|p|wd)$/i;

/** A plain search: a GET form with one place to type, which is a search box
 * or the form is marked as a search, and nothing else but choices. */
function plainSearch(form: HTMLFormElement): boolean {
  if ((attrOf(form, "method") ?? "get").trim().toLowerCase() !== "get") return false;
  const typed: HTMLInputElement[] = [];
  for (const f of formProp(form, "elements")) {
    if (f instanceof HTMLButtonElement || f instanceof HTMLSelectElement || f instanceof HTMLFieldSetElement) continue;
    if (f instanceof HTMLTextAreaElement || f instanceof HTMLObjectElement || f instanceof HTMLOutputElement) return false;
    if (!(f instanceof HTMLInputElement)) return false;
    const t = f.type;
    if (["hidden", "submit", "image", "button", "reset", "checkbox", "radio"].includes(t)) continue;
    if (t !== "text" && t !== "search") return false;
    typed.push(f);
  }
  if (typed.length !== 1) return false;
  const box = typed[0]!;
  const marked = attrOf(form, "role") === "search" || Element.prototype.closest.call(form, "search, [role=search]") !== null;
  return box.type === "search" || marked || SEARCH_NAMES.test(box.name);
}

/** The address a link (HTML or SVG) points at, unresolved; null for none. */
function linkHref(el: Element): string | null {
  if (el instanceof HTMLAnchorElement || el instanceof HTMLAreaElement) return el.hasAttribute("href") ? (el.getAttribute("href") ?? "") : null;
  if (el instanceof SVGAElement) {
    return el.getAttribute("href") ?? el.getAttributeNS("http://www.w3.org/1999/xlink", "href");
  }
  return null;
}

/** An SVG link: a Link to the assistant, like an HTML one. */
export function isSvgLink(el: Element): boolean {
  return el instanceof SVGAElement && linkHref(el) !== null;
}

/** What pressing `el` does, whatever it says: submits a form, runs a plain
 * search, follows a link, or something else. */
export function shapeOf(el: Element): Shape {
  const form = submits(el);
  if (form) return plainSearch(form) ? "search" : "submit";
  if (linkHref(el) !== null) return "link";
  return "other";
}

const ADDRESS_MAX = 500;
const CHECKABLE = new Set(["http:", "https:", "mailto:", "tel:"]);

/** The full address a link goes to, or the form a submit sends to, as the
 * browser resolves it: "" for neither, UNCHECKABLE when it can't be
 * compared whole (longer than ADDRESS_MAX code points, credentials in it,
 * or not http, https, mailto or tel). */
export function addressOf(el: Element): string {
  let raw: string | null = linkHref(el);
  if (raw === null) {
    const form = submits(el);
    if (!form) return "";
    // A button's own formaction wins; without one, the form's address.
    raw = el.hasAttribute("formaction") ? (el as HTMLButtonElement | HTMLInputElement).formAction : formProp(form, "action");
  }
  let u: URL;
  try {
    u = new URL(raw.trim(), el.baseURI);
  } catch {
    return UNCHECKABLE;
  }
  if (!CHECKABLE.has(u.protocol) || u.username !== "" || u.password !== "") return UNCHECKABLE;
  const href = u.href;
  if (href !== scrub(href) || /[\s\u0000-\u001f\u007f]/.test(href) || [...href].length > ADDRESS_MAX) return UNCHECKABLE;
  return href;
}

/** A submit's method ("get", "post", "dialog"), "" for anything else. */
export function methodOf(el: Element): string {
  const form = submits(el);
  if (!form) return "";
  const m = (el.hasAttribute("formmethod") ? el.getAttribute("formmethod") : attrOf(form, "method")) ?? "";
  const v = m.trim().toLowerCase();
  return v === "post" || v === "dialog" ? v : "get";
}

/** Where a link or a submit opens ("" for here). */
export function targetOf(el: Element): string {
  let t: string | null = null;
  if (linkHref(el) !== null) t = el.getAttribute("target");
  else {
    const form = submits(el);
    if (form) t = el.hasAttribute("formtarget") ? el.getAttribute("formtarget") : attrOf(form, "target");
  }
  const v = scrub(t ?? "").replace(/[\s\u0000-\u001f\u007f]+/g, " ").trim();
  return v === "_self" ? "" : [...v].slice(0, 40).join("");
}

const PAGE_RISKS = new Set<string>(["change", "send", "delete", "spend"]);

/** The lowest risk pressing `el` can be: the highest of what the page says
 * (data-pap-risk on it or around it, which only raises) and its shape (a
 * submit is send, except a plain search). */
export function riskFloor(el: Element, shape: Shape): Risk {
  let r: Risk = shape === "submit" ? "send" : "read";
  for (let e: Element | null = el; e; e = flatParent(e)) {
    const v = (e.getAttribute("data-pap-risk") ?? "").trim().toLowerCase();
    if (PAGE_RISKS.has(v)) r = higher(r, v as Risk);
  }
  return r;
}

// ---------------------------------------------------------------------------
// Secure fields
// ---------------------------------------------------------------------------

const CARD_AUTOCOMPLETE = new RegExp(CARD_AUTOCOMPLETE_SOURCE, "i");
/** Names, ids and labels of card and bank fields, in the words pages use.
 * A word ends at anything but a letter, so "card_cvc" and "ccExp" count.
 * The list is the helper's too (core/pap-tree/src/secret_words.rs). */
const CARD_WORDS = new RegExp(CARD_WORDS_SOURCE, "i");

/** A card number: 13 to 19 digits, spaces or dashes between, that pass the
 * Luhn check. */
export function looksLikeCard(value: string): boolean {
  if (!/^[\d \-]{13,32}$/.test(value.trim())) return false;
  const d = value.replace(/\D/g, "");
  if (d.length < 13 || d.length > 19) return false;
  let sum = 0;
  for (let i = 0; i < d.length; i++) {
    let n = d.charCodeAt(d.length - 1 - i) - 48;
    if (i % 2 === 1) {
      n *= 2;
      if (n > 9) n -= 9;
    }
    sum += n;
  }
  return sum % 10 === 0;
}

/** A card number partly typed: 8 to 19 digits (spaces or dashes between)
 * that start as card numbers do. */
function partCard(value: string): boolean {
  if (!/^[\d \-]{8,32}$/.test(value.trim())) return false;
  const d = value.replace(/\D/g, "");
  return d.length >= 8 && d.length <= 19 && /^[2-6]/.test(d);
}

const PHONE_LIKE = /(tel|phone|mobile|zip|postal|post.?code)/i;

/** The words around a field that may say what it is for: the text just
 * before it, and its parent's own text. */
function nearbyWords(el: Element): string[] {
  const out: string[] = [];
  for (let n = el.previousSibling, i = 0; n && i < 3; n = n.previousSibling, i++) {
    const t = (n.textContent ?? "").trim();
    if (t) {
      out.push(t.slice(0, 200));
      break;
    }
  }
  const p = el.parentElement;
  if (p) for (let c = p.firstChild; c; c = c.nextSibling) if (c.nodeType === Node.TEXT_NODE) out.push((c as Text).data.slice(0, 200));
  return out;
}

/** Words that name a password or another secret a field holds (a one-time
 * code, a PIN, a recovery phrase), in English and the languages Plutos's
 * risk words ship. Latin-script words must stand alone as a word ("pin",
 * not "spinner"); the others count anywhere ("user_password",
 * "loginPasswd"). Words are compared in NFKC, in lower case. One list with
 * the helper's bridge: core/pap-tree/src/secret_words.rs, generated into
 * src/lib/pap/secretWords.ts. */
const SECRET_WORDS = new RegExp(SECRET_WORDS_SOURCE, "iu");

/** What may say what a field is for: its autocomplete, name, id,
 * aria-label, placeholder, labels (aria-labelledby too) and the words just
 * around it. */
function fieldWords(el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement): string[] {
  const words: (string | null)[] = [
    el.getAttribute("autocomplete"),
    el.getAttribute("name"),
    el.id,
    el.getAttribute("aria-label"),
    el.getAttribute("placeholder"),
  ];
  for (const l of el.labels ?? []) words.push(l.textContent);
  for (const id of (el.getAttribute("aria-labelledby") ?? "").trim().split(/\s+/).filter(Boolean).slice(0, 16)) {
    words.push((el.getRootNode() as Document | ShadowRoot).getElementById?.(id)?.textContent ?? null);
  }
  words.push(...nearbyWords(el));
  return words.flatMap((w) => (w ? [w.normalize("NFKC").toLowerCase()] : []));
}

/** A field one types into (not a button, a box to tick or a file). */
function typedField(el: Element): el is HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement {
  if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement)) return false;
  return !(el instanceof HTMLInputElement && ["checkbox", "radio", "submit", "button", "reset", "image", "file", "hidden", "range", "color"].includes(el.type));
}

/** A field for a password or another secret, whatever its type says now:
 * by its autocomplete, name, id, labels, placeholder and the words around
 * it (SECRET_WORDS). */
export function isSecretField(el: Element): boolean {
  return typedField(el) && !(el instanceof HTMLSelectElement) && fieldWords(el).some((w) => SECRET_WORDS.test(w));
}

/** An outside page's field that is secure for good: a card or bank field,
 * a password or other secret by its words, or one drawn as discs. */
export function outsideSecret(el: Element): boolean {
  return isCardField(el) || isSecretField(el) || drawnAsDiscs(el);
}

/** A change the page made that shows a field was a password a moment ago,
 * even if no walk saw it: its type was password, or its style drew it as
 * discs. */
export function wasSecret(r: MutationRecord): boolean {
  if (r.type !== "attributes" || !(r.target instanceof Element) || r.oldValue === null) return false;
  if (r.attributeName === "type") return r.oldValue.trim().toLowerCase() === "password";
  if (r.attributeName === "style") return /text-security\s*:\s*(?!none)\w/i.test(r.oldValue);
  return false;
}

/** A field for a card number, expiry, security code, PIN or bank account:
 * by autocomplete, then by its name, id, labels (aria-labelledby too) and
 * the words just around it, then by its value (a card number, whole or
 * partly typed). */
export function isCardField(el: Element): boolean {
  if (!typedField(el)) return false;
  if (CARD_AUTOCOMPLETE.test(el.getAttribute("autocomplete") ?? "")) return true;
  if (fieldWords(el).some((w) => CARD_WORDS.test(w))) return true;
  if (el instanceof HTMLSelectElement) return false;
  if (looksLikeCard(el.value)) return true;
  const phone = (el instanceof HTMLInputElement && el.type === "tel") || [el.getAttribute("name"), el.id, el.getAttribute("autocomplete")].some((w) => w && PHONE_LIKE.test(w));
  return !phone && partCard(el.value);
}

// ---------------------------------------------------------------------------
// The flat tree: open shadow roots and slots as they render
// ---------------------------------------------------------------------------

/** The element a node renders under: its slot, the host of the shadow root
 * it is at the top of, or its parent. */
export function flatParent(n: Node): Element | null {
  const slot = (n as Element | Text).assignedSlot;
  if (slot) return slot;
  const p = n.parentNode;
  if (p instanceof ShadowRoot) return p.host;
  return p instanceof Element ? p : null;
}

/** The nodes `el` renders, in order: an open shadow root's, a slot's
 * assigned nodes (or its fallback), or its children. */
export function flatChildren(el: Element): Node[] {
  if (el instanceof HTMLSlotElement) {
    const a = el.assignedNodes({ flatten: true });
    if (a.length) return a;
    return [...el.childNodes];
  }
  if (el.shadowRoot) return [...el.shadowRoot.childNodes];
  return [...el.childNodes];
}

/** `outer` is `inner` or renders it, across shadow roots. */
export function flatContains(outer: Element, inner: Node): boolean {
  for (let n: Node | null = inner; n; n = n instanceof Element || n instanceof Text ? flatParent(n) : n.parentNode) {
    if (n === outer) return true;
    if (n instanceof ShadowRoot) n = n.host;
  }
  return false;
}

/** A shadow root the page closed to us. The browser add-on sees it
 * (openOrClosedShadowRoot); elsewhere a custom element that has a box but
 * shows nothing of its own children is taken to have one. */
export function closedShadow(el: Element): boolean {
  if (el.shadowRoot) return false;
  const any = (el as Element & { openOrClosedShadowRoot?: ShadowRoot | null }).openOrClosedShadowRoot;
  if (any) return true;
  if (!el.localName.includes("-")) return false;
  const r = el.getBoundingClientRect();
  if (r.width < 1 || r.height < 1) return false;
  for (let c = el.firstChild; c; c = c.nextSibling) {
    if (c.nodeType === Node.ELEMENT_NODE && (c as Element).getClientRects().length > 0) return false;
    if (c.nodeType === Node.TEXT_NODE && /\S/.test((c as Text).data)) {
      const range = document.createRange();
      range.selectNodeContents(c);
      if (range.getClientRects().length > 0) return false;
    }
  }
  return true;
}

const FRAME_TAGS = new Set(["IFRAME", "FRAME", "OBJECT", "EMBED", "PORTAL", "FENCEDFRAME"]);

/** An element that shows another document: never read. */
export function isFrame(el: Element): boolean {
  return FRAME_TAGS.has(el.tagName.toUpperCase());
}

/** The box's name for frame `el`: the site it belongs to, as the browser
 * gives the address, or "can't be read" for this site's own or one with no
 * site. */
export function frameName(el: Element): string {
  const src =
    el instanceof HTMLIFrameElement || el instanceof HTMLEmbedElement
      ? el.src
      : el instanceof HTMLObjectElement
        ? el.data
        : (el.getAttribute("src") ?? "");
  if (!src) return BOX.unreadable;
  try {
    const u = new URL(src, document.baseURI);
    if ((u.protocol === "https:" || u.protocol === "http:") && u.origin !== location.origin && u.hostname) {
      return BOX.frame(scrub(u.hostname));
    }
  } catch {
    // Not an address: nothing to name.
  }
  return BOX.unreadable;
}

// ---------------------------------------------------------------------------
// What a person can see
// ---------------------------------------------------------------------------

interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** Below this, a part is too faint to read. */
const MIN_OPACITY = 0.1;
/** Text smaller than this (CSS px) is too small to read. */
const MIN_FONT_PX = 6;
/** A line of text lower than this (CSS px) as drawn is too small to read. */
const MIN_LINE_PX = 4;
/** A text's visible part narrower or lower than this (CSS px) is nothing. */
const MIN_PX = 2;
/** A text drawn on more lines than this can't be checked whole: unsure. */
const MAX_LINES = 64;
/** Where on each line a text is checked for something over it (any one
 * covered drops the text). */
const LINE_POINTS = [0.1, 0.3, 0.5, 0.7, 0.9];
/** Text needs at least this contrast with its ground (WCAG ratio). */
const MIN_CONTRAST = 2;
/** Drawn smaller than this (all transforms multiplied), text is unsure. */
const MIN_SCALE = 0.5;
type Rgb = [number, number, number];
/** The canvas behind a page with no background of its own. */
const LIGHT_CANVAS: Rgb[] = [[255, 255, 255]];
const DARK_CANVAS: Rgb[] = [
  [18, 18, 18],
  [28, 27, 34],
];
const SKIP = new Set(["SCRIPT", "STYLE", "TEMPLATE", "NOSCRIPT", "HEAD", "META", "LINK", "TITLE"]);
const ALL: Box = { left: -Infinity, top: -Infinity, right: Infinity, bottom: Infinity };

const meet = (a: Box, b: Box): Box => ({
  left: Math.max(a.left, b.left),
  top: Math.max(a.top, b.top),
  right: Math.min(a.right, b.right),
  bottom: Math.min(a.bottom, b.bottom),
});
const big = (b: Box) => b.right - b.left >= MIN_PX && b.bottom - b.top >= MIN_PX;
const empty = (b: Box) => b.right <= b.left || b.bottom <= b.top;

/** What the nearest ancestor that contains an element of this position must
 * be: any block, a positioned one, or (for a fixed one) a transformed one,
 * failing which the window. */
function containerNeeded(position: string): "any" | "positioned" | "fixed" {
  return position === "fixed" ? "fixed" : position === "absolute" ? "positioned" : "any";
}

/** rgba() channels of a computed colour; alpha 1 when it has none. */
function rgba(c: string): [number, number, number, number] | null {
  if (c === "transparent") return [0, 0, 0, 0];
  const m = /rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:\s*[,/]\s*([\d.]+%?))?\s*\)/.exec(c);
  if (!m) return null;
  let a = m[4] === undefined ? 1 : Number.parseFloat(m[4]);
  if (m[4]?.endsWith("%")) a /= 100;
  return [Number(m[1]), Number(m[2]), Number(m[3]), a];
}

const hides = (v: string) => v === "hidden" || v === "clip";
const scrolls = (v: string) => v === "auto" || v === "scroll" || v === "overlay";

/** What a person can see of a page, for one walk: the answers are kept, so
 * the page's styles and layout are read once per element. Make a new one
 * when the page may have changed. */
export class Sight {
  private readonly styles = new Map<Element, CSSStyleDeclaration>();
  private readonly opacities = new Map<Element, number>();
  private readonly clips = new Map<Element, Box | null>();
  private readonly texts = new Map<Text, boolean>();
  private readonly range = document.createRange();
  private readonly plains = new Map<Element, boolean>();
  private readonly scales = new Map<Element, number>();
  private readonly grounds = new Map<Element, { colours: Rgb[]; el: Element | null } | null>();
  private noHit: Overlay[] | null = null;
  private page: Box | null = null;

  style(el: Element): CSSStyleDeclaration {
    let s = this.styles.get(el);
    if (!s) {
      s = getComputedStyle(el);
      this.styles.set(el, s);
    }
    return s;
  }

  /** `el`'s opacity times every opacity around it. */
  opacity(el: Element): number {
    let o = this.opacities.get(el);
    if (o === undefined) {
      const own = Number.parseFloat(this.style(el).opacity);
      const p = flatParent(el);
      o = (Number.isFinite(own) ? own : 1) * (p ? this.opacity(p) : 1);
      this.opacities.set(el, o);
    }
    return o;
  }

  /** Too faint to see, whatever is in it. */
  faint(el: Element): boolean {
    return this.opacity(el) < MIN_OPACITY;
  }

  /** Where a person can ever see the page: its scrollable area, or the
   * window along an axis the page doesn't scroll. */
  private pageBox(): Box {
    if (this.page) return this.page;
    const html = document.documentElement;
    const se = document.scrollingElement ?? html;
    const hs = this.style(html);
    const bs = document.body ? this.style(document.body) : null;
    const clipX = hides(hs.overflowX) || (hs.overflowX === "visible" && bs !== null && hides(bs.overflowX));
    const clipY = hides(hs.overflowY) || (hs.overflowY === "visible" && bs !== null && hides(bs.overflowY));
    const w = Math.max(se.scrollWidth, innerWidth);
    const h = Math.max(se.scrollHeight, innerHeight);
    this.page = {
      left: clipX ? 0 : -scrollX,
      top: clipY ? 0 : -scrollY,
      right: clipX ? innerWidth : w - scrollX,
      bottom: clipY ? innerHeight : h - scrollY,
    };
    return this.page;
  }

  /** Where `el`'s own clip and clip-path let anything in it show; null for
   * nowhere. */
  private ownClip(el: Element, s: CSSStyleDeclaration): Box | null {
    let box = ALL;
    const clip = s.getPropertyValue("clip");
    const cp = s.getPropertyValue("clip-path");
    const clips = (s.position === "absolute" || s.position === "fixed") && clip !== "" && clip !== "auto";
    if (!clips && (cp === "" || cp === "none")) return box;
    const r = el.getBoundingClientRect();
    if (clips) {
      const m = /rect\(([^)]*)\)/.exec(clip);
      if (m) {
        const v = m[1]!.split(/[\s,]+/).filter(Boolean);
        const at = (i: number, auto: number) => (v[i] === undefined || v[i] === "auto" ? auto : Number.parseFloat(v[i]!));
        box = meet(box, {
          top: r.top + at(0, 0),
          right: r.left + at(1, r.width),
          bottom: r.top + at(2, r.height),
          left: r.left + at(3, 0),
        });
      }
    }
    if (cp !== "" && cp !== "none") {
      const inset = /^inset\(([^)]*)\)/.exec(cp);
      if (inset) {
        const v = inset[1]!.split(/\s+round\s+/)[0]!.split(/\s+/).filter(Boolean);
        const len = (t: string | undefined, of: number) =>
          t === undefined ? undefined : t.endsWith("%") ? (Number.parseFloat(t) / 100) * of : Number.parseFloat(t);
        const top = len(v[0], r.height) ?? 0;
        const right = len(v[1], r.width) ?? len(v[0], r.width) ?? 0;
        const bottom = len(v[2], r.height) ?? top;
        const left = len(v[3], r.width) ?? right;
        box = meet(box, { left: r.left + left, top: r.top + top, right: r.right - right, bottom: r.bottom - bottom });
      } else if (/^(circle|ellipse)\(\s*0(px|%)?[\s)]/.test(cp)) {
        return null;
      }
    }
    return empty(box) ? null : box;
  }

  /** Where `el`'s overflow lets its content show: its padding box along an
   * axis it clips, its whole scrollable area along one it scrolls. */
  private overflowBox(el: Element, s: CSSStyleDeclaration): Box {
    const ox = s.overflowX;
    const oy = s.overflowY;
    if (ox === "visible" && oy === "visible") return ALL;
    const r = el.getBoundingClientRect();
    const left = r.left + el.clientLeft;
    const top = r.top + el.clientTop;
    const along = (o: string, start: number, size: number, scroll: number, full: number): [number, number] =>
      hides(o) ? [start, start + size] : scrolls(o) ? [start - scroll, start - scroll + Math.max(full, size)] : [-Infinity, Infinity];
    const [l, rt] = along(ox, left, el.clientWidth, el.scrollLeft, el.scrollWidth);
    const [t, b] = along(oy, top, el.clientHeight, el.scrollTop, el.scrollHeight);
    return { left: l, top: t, right: rt, bottom: b };
  }

  /** Where anything in `el` can ever be seen, in window coordinates: inside
   * its own clips and every one around it, the page's scrollable area and
   * any scroll container's included (what is scrolled away can be scrolled
   * back). Null for nowhere. An ancestor's overflow clips only what it
   * contains (absolute and fixed elements skip the ones that don't). */
  clipOf(el: Element): Box | null {
    if (this.clips.has(el)) return this.clips.get(el)!;
    const s = this.style(el);
    const own = this.ownClip(el, s);
    const box = own && this.around(el, s, own);
    this.clips.set(el, box);
    return box;
  }

  private around(el: Element, s: CSSStyleDeclaration, start: Box): Box | null {
    const html = document.documentElement;
    let box = start;
    let need = containerNeeded(s.position);
    for (let a = flatParent(el); a && a !== html; a = flatParent(a)) {
      const as = this.style(a);
      const c = this.ownClip(a, as);
      if (!c) return null;
      box = meet(box, c);
      if (empty(box)) return null;
      const transformed =
        as.transform !== "none" ||
        (as.filter !== "none" && as.filter !== "") ||
        (as.perspective !== "none" && as.perspective !== "") ||
        /\b(paint|layout|strict|content)\b/.test(as.contain ?? "");
      const contains = need === "any" || transformed || (need === "positioned" && as.position !== "static");
      if (!contains) continue;
      need = containerNeeded(as.position);
      if (a === document.body) continue;
      box = meet(box, this.overflowBox(a, as));
      if (empty(box)) return null;
      const sx = scrolls(as.overflowX);
      const sy = scrolls(as.overflowY);
      if (sx || sy) {
        // Scrolled into the container's view, the content is wherever the
        // container shows: along a scrolling axis, the container only has to
        // show somewhere.
        const outer = this.clipOf(a);
        if (!outer) return null;
        const r = a.getBoundingClientRect();
        const pad = meet({ left: r.left + a.clientLeft, top: r.top + a.clientTop, right: r.left + a.clientLeft + a.clientWidth, bottom: r.top + a.clientTop + a.clientHeight }, outer);
        if ((sx && pad.right - pad.left < 1) || (sy && pad.bottom - pad.top < 1)) return null;
        const out = {
          left: sx ? box.left : Math.max(box.left, outer.left),
          right: sx ? box.right : Math.min(box.right, outer.right),
          top: sy ? box.top : Math.max(box.top, outer.top),
          bottom: sy ? box.bottom : Math.min(box.bottom, outer.bottom),
        };
        return empty(out) ? null : out;
      }
    }
    box = meet(box, need === "fixed" ? { left: 0, top: 0, right: innerWidth, bottom: innerHeight } : this.pageBox());
    return empty(box) ? null : box;
  }

  /** Whether `el` and everything around it draw plainly: no filter, mask,
   * clip-path or blending anywhere, and not shrunk below MIN_SCALE. Anything else is
   * unsure, so text in it is not read. */
  plain(el: Element): boolean {
    let v = this.plains.get(el);
    if (v === undefined) {
      const s = this.style(el);
      const p = flatParent(el);
      const own =
        none(s.filter) &&
        none(s.getPropertyValue("mask-image")) &&
        none(s.getPropertyValue("-webkit-mask-image")) &&
        none(s.getPropertyValue("mask-border-source")) &&
        none(s.clipPath) &&
        (s.mixBlendMode === "" || s.mixBlendMode === "normal");
      const scale = scaleOf(s) * (p ? this.scale(p) : 1);
      this.scales.set(el, scale);
      v = own && scale >= MIN_SCALE && (p ? this.plain(p) : true);
      this.plains.set(el, v);
    }
    return v;
  }

  private scale(el: Element): number {
    if (!this.scales.has(el)) this.plain(el);
    return this.scales.get(el) ?? 1;
  }

  /** What `el`'s content is drawn on: the colour of the nearest opaque
   * background around it (itself included) and that element, or the
   * canvas's (null element) when none has one. Null when it can't be known:
   * a picture or gradient, or a background that lets what is behind show. */
  ground(el: Element): { colours: Rgb[]; el: Element | null } | null {
    if (this.grounds.has(el)) return this.grounds.get(el)!;
    let g: { colours: Rgb[]; el: Element | null } | null;
    const s = this.style(el);
    const bg = rgba(s.backgroundColor);
    const blend = s.getPropertyValue("background-blend-mode");
    if (!none(s.backgroundImage) || !bg || (blend !== "" && blend !== "normal")) g = null;
    else if (bg[3] >= 1) g = { colours: [[bg[0], bg[1], bg[2]]], el };
    else if (bg[3] > 0) g = null;
    else {
      const p = flatParent(el);
      g = p ? this.ground(p) : { colours: this.canvas(), el: null };
    }
    this.grounds.set(el, g);
    return g;
  }

  /** Every box of text lies on what `ground` paints: inside its border,
   * padding or content box (its background-clip), rounded corners taken
   * into account. The page's own background (html, body) paints the whole
   * canvas. Anything that can't be told is false. */
  private under(ground: Element, boxes: Box[]): boolean {
    if (ground === document.documentElement || ground === document.body) return true;
    const s = this.style(ground);
    const r = ground.getBoundingClientRect();
    const px = (v: string) => Number.parseFloat(v) || 0;
    let box: Box = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    const clip = s.backgroundClip || "border-box";
    if (clip !== "border-box") {
      if (clip !== "padding-box" && clip !== "content-box") return false;
      box = {
        left: box.left + px(s.borderLeftWidth),
        top: box.top + px(s.borderTopWidth),
        right: box.right - px(s.borderRightWidth),
        bottom: box.bottom - px(s.borderBottomWidth),
      };
      if (clip === "content-box") {
        box = {
          left: box.left + px(s.paddingLeft),
          top: box.top + px(s.paddingTop),
          right: box.right - px(s.paddingRight),
          bottom: box.bottom - px(s.paddingBottom),
        };
      }
    }
    const w = box.right - box.left;
    const h = box.bottom - box.top;
    // Each corner's radii, [x, y]; a value this can't read is unsure.
    const radius = (v: string): [number, number] | null => {
      const parts = v.trim().split(/\s+/);
      const one = (t: string | undefined, of: number) =>
        t === undefined ? undefined : t.endsWith("%") ? (Number.parseFloat(t) / 100) * of : t.endsWith("px") || t === "0" ? Number.parseFloat(t) : Number.NaN;
      const x = one(parts[0], w) ?? 0;
      const y = one(parts[1], h) ?? x;
      return Number.isFinite(x) && Number.isFinite(y) ? [x, y] : null;
    };
    const tl = radius(s.borderTopLeftRadius);
    const tr = radius(s.borderTopRightRadius);
    const bl = radius(s.borderBottomLeftRadius);
    const br = radius(s.borderBottomRightRadius);
    if (!tl || !tr || !bl || !br) return false;
    const inside = (x: number, y: number): boolean => {
      if (x < box.left || x > box.right || y < box.top || y > box.bottom) return false;
      const corner = (cx: number, cy: number, [rx, ry]: [number, number], left: boolean, top: boolean) => {
        if (rx <= 0 || ry <= 0) return true;
        const ox = left ? cx + rx : cx - rx;
        const oy = top ? cy + ry : cy - ry;
        if ((left ? x >= ox : x <= ox) || (top ? y >= oy : y <= oy)) return true;
        return ((x - ox) / rx) ** 2 + ((y - oy) / ry) ** 2 <= 1;
      };
      return (
        corner(box.left, box.top, tl, true, true) &&
        corner(box.right, box.top, tr, false, true) &&
        corner(box.left, box.bottom, bl, true, false) &&
        corner(box.right, box.bottom, br, false, false)
      );
    };
    // A box is inside a convex shape when its corners are (half a pixel in).
    return boxes.every(
      (b) =>
        inside(b.left + 0.5, b.top + 0.5) &&
        inside(b.right - 0.5, b.top + 0.5) &&
        inside(b.left + 0.5, b.bottom - 0.5) &&
        inside(b.right - 0.5, b.bottom - 0.5),
    );
  }

  /** The canvas's colour: white, or the dark scheme's when the page asks
   * for it and the person prefers it (either browser's dark default). */
  private canvas(): Rgb[] {
    const scheme = this.style(document.documentElement).getPropertyValue("color-scheme");
    const dark = /\bdark\b/.test(scheme) && (!/\blight\b/.test(scheme) || matchMedia("(prefers-color-scheme: dark)").matches);
    return dark ? DARK_CANVAS : LIGHT_CANVAS;
  }

  /** Ink of `colour` (a computed colour) drawn in `el` stands out from its
   * ground: the ground is known, and the contrast is enough with every
   * colour it may be. Gives the ground's element (null: the canvas). */
  private ink(el: Element, colour: string | null): { ground: Element | null } | null {
    const fg = colour === null ? null : rgba(colour);
    if (!fg) return null;
    const g = this.ground(el);
    if (!g) return null;
    const a = fg[3] * this.opacity(el);
    for (const c of g.colours) {
      const mixed: Rgb = [fg[0] * a + c[0] * (1 - a), fg[1] * a + c[1] * (1 - a), fg[2] * a + c[2] * (1 - a)];
      if (contrast(mixed, c) < MIN_CONTRAST) return null;
    }
    return { ground: g.el };
  }

  /** What hit testing can't find, checked by boxes instead: painted
   * elements that take no pointer (pointer-events: none, static ones too),
   * and every positioned ::before or ::after that draws something, whatever
   * its pointer-events, at the box it is placed in. Gathered once. `below`:
   * it paints under the whole page (underAll); `pseudo`: a ::before or
   * ::after, which counts as its element (so as covering anything but that
   * element's own content). */
  private overlays(): Overlay[] {
    if (this.noHit) return this.noHit;
    const out: Overlay[] = [];
    const visit = (root: Document | ShadowRoot) => {
      for (const e of root.querySelectorAll("*")) {
        if (e.shadowRoot) visit(e.shadowRoot);
        const s = this.style(e);
        if (s.visibility === "visible" && !this.faint(e)) {
          for (const which of ["::before", "::after"] as const) {
            const ps = getComputedStyle(e, which);
            // One in the flow sits beside its element's content, never over
            // anything else; a positioned one can be anywhere.
            if (ps.position !== "absolute" && ps.position !== "fixed") continue;
            if (none(ps.content) || ps.content === "normal" || ps.display === "none" || !paints(ps, false)) continue;
            const holder = this.placedIn(e, ps.position);
            const box = holder ? holder.getBoundingClientRect() : new DOMRect(0, 0, innerWidth, innerHeight);
            if (box.width >= 1 && box.height >= 1) out.push({ el: e, box, below: false, pseudo: true });
          }
        }
        if (s.pointerEvents !== "none" || s.visibility !== "visible" || this.faint(e)) continue;
        if (!paints(s, /\S/.test(e.textContent ?? "") || e instanceof HTMLImageElement || e instanceof HTMLCanvasElement || e instanceof HTMLVideoElement || e instanceof SVGElement)) continue;
        const box = e.getBoundingClientRect();
        if (box.width < 1 || box.height < 1) continue;
        out.push({ el: e, box, below: this.underAll(e), pseudo: false });
      }
    };
    visit(document);
    this.noHit = out;
    return out;
  }

  /** The element a positioned ::before or ::after of `e` is placed in: `e`
   * when it is positioned, else the nearest positioned or transformed one
   * around it; null for the window. */
  private placedIn(e: Element, position: string): Element | null {
    for (let a: Element | null = e; a && a !== document.documentElement; a = flatParent(a)) {
      const s = this.style(a);
      if (!none(s.transform)) return a;
      if (position === "absolute" && s.position !== "static") return a;
    }
    return null;
  }

  /** `e` paints under everything of the page that isn't itself under
   * something: a negative z-index in the page's own stacking order. */
  private underAll(e: Element): boolean {
    const z = Number.parseInt(this.style(e).zIndex, 10);
    if (!(z < 0)) return false;
    for (let a = flatParent(e); a && a !== document.documentElement; a = flatParent(a)) if (this.stacks(a)) return false;
    return true;
  }

  /** `a` starts a stacking order of its own. */
  private stacks(a: Element): boolean {
    const s = this.style(a);
    return (
      (s.position !== "static" && s.zIndex !== "auto") ||
      Number.parseFloat(s.opacity) < 1 ||
      !none(s.transform) ||
      !none(s.filter) ||
      s.isolation === "isolate" ||
      (s.mixBlendMode !== "" && s.mixBlendMode !== "normal")
    );
  }

  /** Something under the whole page lies between `e` and its ground only
   * when `e` has no ground of its own, or is itself under something. */
  private underMatters(e: Element, ground: Element | null): boolean {
    return ground === null || this.inNegative(e);
  }

  /** `e` or one around it has a negative z-index: under-the-page things may
   * be over it. */
  private inNegative(e: Element): boolean {
    for (let a: Element | null = e; a; a = flatParent(a)) if (Number.parseInt(this.style(a).zIndex, 10) < 0) return true;
    return false;
  }

  /** Something hit testing can't find lies over `target` at (x, y): a
   * painted element that takes no pointer, or a ::before or ::after (one of
   * one around `target`, or anyone else's). */
  overNoHit(target: Element, x: number, y: number): boolean {
    for (const o of this.overlays()) {
      if (x < o.box.left || x >= o.box.right || y < o.box.top || y >= o.box.bottom) continue;
      if (o.pseudo) {
        if (!flatContains(target, o.el)) return true;
        continue;
      }
      if (flatContains(o.el, target) || flatContains(target, o.el)) continue;
      if (!o.below || this.inNegative(target)) return true;
    }
    return false;
  }

  /** Whether ink drawn by `owner` in `boxes` (its text's line boxes, or its
   * own box for a field) can be seen. */
  private inkShows(owner: Element, boxes: DOMRect[], colour: string | null): boolean {
    const s = this.style(owner);
    if (s.visibility !== "visible" || this.faint(owner) || !this.plain(owner)) return false;
    if (Number.parseFloat(s.fontSize) < MIN_FONT_PX) return false;
    const ink = this.ink(owner, colour);
    if (!ink) return false;
    const clip = this.clipOf(owner);
    if (!clip) return false;
    const seen = boxes
      .filter((r) => r.width > 0 && r.height > 0)
      .map((r) => meet(r, clip))
      .filter(big);
    if (!seen.length || seen.length > MAX_LINES || seen.some((b) => b.bottom - b.top < MIN_LINE_PX)) return false;
    // The ground must be under the text, not beside it.
    if (ink.ground !== null && !this.under(ink.ground, seen)) return false;
    // Only what is in the window can be checked for what is over it or
    // under it, and any point covered drops the text.
    const view: Box = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
    const root = owner.getRootNode() as Document | ShadowRoot;
    for (const b of seen) {
      const y = (b.top + b.bottom) / 2;
      for (const f of LINE_POINTS) {
        const x = b.left + (b.right - b.left) * f;
        if (x < view.left || x >= view.right || y < view.top || y >= view.bottom) return false;
        if (this.pointShows(owner, ink.ground, root, x, y) !== true) return false;
      }
    }
    return true;
  }

  /** At a point of `owner`'s ink: true when it shows; false when something
   * is over it; null when something lies between it and its ground
   * (unsure). */
  private pointShows(owner: Element, ground: Element | null, root: Document | ShadowRoot, x: number, y: number): boolean | null {
    const stack = typeof root.elementsFromPoint === "function" ? root.elementsFromPoint(x, y) : document.elementsFromPoint(x, y);
    // The top must be the owner itself or inside it, never one around it
    // (an ::after over it hit-tests as its element).
    if (!stack[0] || !flatContains(owner, stack[0])) return false;
    // Below it, down to its ground (which may be the owner itself), only
    // elements around it.
    let i = 0;
    let reached = false;
    for (; i < stack.length && flatContains(owner, stack[i]!); i++) if (stack[i] === ground) reached = true;
    for (; !reached && i < stack.length; i++) {
      const e = stack[i]!;
      if (e === ground) {
        reached = true;
        break;
      }
      if (!flatContains(e, owner)) return null;
    }
    // The ground must really be there, under this point (the page's own
    // background is everywhere).
    if (ground !== null && !reached && ground !== document.documentElement && ground !== document.body) return null;
    for (const o of this.overlays()) {
      if (x < o.box.left || x >= o.box.right || y < o.box.top || y >= o.box.bottom) continue;
      if (o.pseudo) {
        // A ::before or ::after counts as its element: over this point, it
        // covers the text unless it is the text's own element's or inside it.
        if (!flatContains(owner, o.el)) return false;
        continue;
      }
      if (flatContains(o.el, owner) || flatContains(owner, o.el)) continue;
      if (!o.below) return false;
      if (this.underMatters(owner, ground)) return null;
    }
    return true;
  }

  /** A person can see text node `t`: it is drawn, big enough, plainly (no
   * filter, mask, clip-path or shrinking), standing out from a known ground,
   * inside every clip around it, in the window, with nothing over more than
   * a small share of it and nothing between it and its ground. */
  textShows(t: Text): boolean {
    let v = this.texts.get(t);
    if (v === undefined) {
      v = this.textCheck(t);
      this.texts.set(t, v);
    }
    return v;
  }

  private textCheck(t: Text): boolean {
    if (!/\S/.test(t.data)) return false;
    const p = flatParent(t);
    if (!p) return false;
    this.range.selectNodeContents(t);
    return this.inkShows(p, [...this.range.getClientRects()], inkColour(p, this.style(p)));
  }

  /** A field's value (or a button's own words) can be seen: the field is
   * drawn, big enough and plainly, its text stands out from its ground, it
   * is in the window and nothing is over it. */
  fieldShows(el: Element): boolean {
    const r = el.getBoundingClientRect();
    const s = this.style(el);
    const px = (v: string) => Number.parseFloat(v) || 0;
    // Where its text is drawn: its content box.
    const left = r.left + px(s.borderLeftWidth) + px(s.paddingLeft);
    const top = r.top + px(s.borderTopWidth) + px(s.paddingTop);
    const right = r.right - px(s.borderRightWidth) - px(s.paddingRight);
    const bottom = r.bottom - px(s.borderBottomWidth) - px(s.paddingBottom);
    if (right - left < MIN_FONT_PX || bottom - top < MIN_FONT_PX) return false;
    return this.inkShows(el, [new DOMRect(left, top, right - left, bottom - top)], inkColour(el, s));
  }

  /** Every word in an editable `el` can be seen: its value is read whole
   * or not at all. */
  allTextShows(el: Element): boolean {
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (/\S/.test((n as Text).data) && !this.textShows(n as Text)) return false;
    }
    return true;
  }
}

const none = (v: string | undefined) => v === undefined || v === "" || v === "none";

interface Overlay {
  el: Element;
  box: DOMRect;
  below: boolean;
  pseudo: boolean;
}

/** A box with style `s` draws something: a background, a shadow, a border
 * or an outline, or `content` it holds (text, a picture). */
function paints(s: CSSStyleDeclaration, content: boolean): boolean {
  const seen = (c: string) => {
    const v = rgba(c);
    return v === null || v[3] > 0;
  };
  const bg = rgba(s.backgroundColor);
  if ((bg !== null && bg[3] > 0) || !none(s.backgroundImage) || !none(s.boxShadow) || content) return true;
  const sides = [
    [s.borderTopWidth, s.borderTopStyle, s.borderTopColor],
    [s.borderRightWidth, s.borderRightStyle, s.borderRightColor],
    [s.borderBottomWidth, s.borderBottomStyle, s.borderBottomColor],
    [s.borderLeftWidth, s.borderLeftStyle, s.borderLeftColor],
    [s.outlineWidth, s.outlineStyle, s.outlineColor],
  ];
  if (sides.some(([w, st, c]) => Number.parseFloat(w ?? "0") > 0 && !none(st) && st !== "hidden" && seen(c ?? ""))) return true;
  // A ::before or ::after's own words or picture.
  const c = s.content;
  return !none(c) && c !== "normal" && c !== '""' && c !== "''";
}

/** A field drawn as discs (-webkit-text-security, text-security): a
 * password or PIN to the person, so secure for good. */
export function drawnAsDiscs(el: Element): boolean {
  if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || (el instanceof HTMLElement && el.isContentEditable))) return false;
  const s = getComputedStyle(el);
  const v = s.getPropertyValue("-webkit-text-security") || s.getPropertyValue("text-security");
  return v !== "" && v !== "none";
}

/** The colour text in `el` is drawn in: SVG text's fill, else the text fill
 * colour, else its colour; null when it isn't a plain colour. */
function inkColour(el: Element, s: CSSStyleDeclaration): string | null {
  if (el instanceof SVGElement) return /^rgba?\(|^transparent$/.test(s.fill) ? s.fill : null;
  const fill = s.getPropertyValue("-webkit-text-fill-color");
  return fill && rgba(fill) ? fill : s.color;
}

/** How much `s`'s transform and scale shrink what is drawn (the smaller
 * axis). */
function scaleOf(s: CSSStyleDeclaration): number {
  let k = 1;
  const m = s.transform ? /^matrix(3d)?\(([^)]*)\)/.exec(s.transform) : null;
  if (m) {
    const v = m[2]!.split(",").map((x) => Number.parseFloat(x));
    const [a, b, c, d] = m[1] ? [v[0]!, v[1]!, v[4]!, v[5]!] : [v[0]!, v[1]!, v[2]!, v[3]!];
    k = Math.min(Math.hypot(a, b), Math.hypot(c, d));
  }
  const sc = s.getPropertyValue("scale");
  if (sc && sc !== "none") {
    const v = sc.split(/\s+/).map((x) => (x.endsWith("%") ? Number.parseFloat(x) / 100 : Number.parseFloat(x)));
    k *= Math.min(Math.abs(v[0] ?? 1), Math.abs(v[1] ?? v[0] ?? 1));
  }
  return Number.isFinite(k) ? k : 0;
}

/** WCAG contrast ratio of two colours. */
function contrast(a: Rgb, b: Rgb): number {
  const lum = ([r, g, bl]: Rgb) => {
    const f = (c: number) => {
      const x = c / 255;
      return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(bl);
  };
  const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

/** The words a person can see in `el`, words of separate blocks apart: text
 * that shows (Sight.textShows), across open shadow roots; never a field's
 * value, an image's alt text, a secure part's text or a part the page left
 * out. */
export function visibleText(
  el: Element,
  sight: Sight = new Sight(),
  skip: (e: Element) => boolean = () => false,
  max = 2000,
): string {
  const parts: string[] = [];
  let size = 0;
  const walk = (n: Node, depth: number): boolean => {
    if (depth > 256) return true;
    if (n.nodeType === Node.TEXT_NODE) {
      if (!sight.textShows(n as Text)) return true;
      const d = (n as Text).data;
      parts.push(d);
      size += d.length;
      return size < max;
    }
    if (n.nodeType !== Node.ELEMENT_NODE) return true;
    const e = n as Element;
    if (SKIP.has(e.tagName.toUpperCase()) || skip(e) || isFrame(e)) return true;
    if (e instanceof HTMLInputElement || e instanceof HTMLTextAreaElement || e instanceof HTMLSelectElement) return true;
    const block = e !== el && (BLOCKISH.has(sight.style(e).display) || e.hasAttribute("role"));
    if (block) parts.push(" ");
    for (const c of flatChildren(e)) if (!walk(c, depth + 1)) return false;
    if (block) parts.push(" ");
    return true;
  };
  walk(el, 0);
  return parts.join("").replace(/[\s\u0000-\u001f\u007f]+/g, " ").trim();
}

const BLOCKISH = new Set(["block", "flex", "grid", "list-item", "table", "table-row", "table-cell", "flow-root", "table-caption"]);

/** The page says `el` is what a person pressing it presses: at its middle
 * and four points around it (of what shows of it in the window) the top
 * element is it or inside it, and no painted element that takes no pointer
 * lies over it. False when it isn't in the window, or is too faint to see.
 * An option is checked at its list. */
export function onTop(el: Element, sight: Sight = new Sight()): boolean {
  const target = el instanceof HTMLOptionElement ? (el.closest("select") ?? el) : el;
  if (sight.faint(target)) return false;
  const clip = sight.clipOf(target);
  if (!clip) return false;
  const v = meet(meet(target.getBoundingClientRect(), clip), { left: 0, top: 0, right: innerWidth, bottom: innerHeight });
  if (v.right - v.left < 1 || v.bottom - v.top < 1) return false;
  const root = target.getRootNode() as Document | ShadowRoot;
  const w = v.right - v.left;
  const h = v.bottom - v.top;
  const points: [number, number][] = [
    [0.5, 0.5],
    [0.25, 0.25],
    [0.75, 0.25],
    [0.25, 0.75],
    [0.75, 0.75],
  ];
  for (const [fx, fy] of points) {
    const x = v.left + w * fx;
    const y = v.top + h * fy;
    const hit = typeof root.elementFromPoint === "function" ? root.elementFromPoint(x, y) : document.elementFromPoint(x, y);
    if (!hit || !flatContains(target, hit)) return false;
    if (sight.overNoHit(target, x, y)) return false;
  }
  return true;
}
