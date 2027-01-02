// Invokes: what the host asks the page to do, and the standard verbs.
//
// An invoke names an action by index: a standard verb (1-9) on a node, or an
// app verb (100 and up, verbs.ts) without one. The page runs them one at a
// time, in order, and each request id at most once while its deadline lasts
// (Invoker.invoke has the rules). It never starts one after its deadline
// (F10): that one is answered `refused` with message "late" and never runs,
// and a verb that hangs never keeps the others from being answered. It refuses, without running anything, an
// unknown index, an unknown or gone node, a verb the node does not offer
// now, a disabled node, and params that don't match the verb's. After a
// verb runs the page sends the frames that show its result and names the
// last one in `resultSeq` (its own seq, F12; 0 when nothing changed).
//
// The standard verbs run on a node's element the way the page's own code
// would: a click, a focus without scrolling, a value set with the input and
// change events an app listens for. None of them calls window.focus() or
// moves the pointer (synthetic events carry no pointer), so the student can
// keep typing in another window while the agent works. A secure field never
// gets a value set and is never read.
//
// On a page that isn't ours (`outside`, outside.ts), every standard verb but
// the two scrolls is checked once more as it starts, after the checks above:
// the element must not be too faint to see, the host's `expect` (what it
// judged: name, visible words, link or form address, method and target)
// must still hold exactly ("It changed, so I looked again."), an address must
// be one that can be compared whole, and the element must be what is on top
// where a person would press it, with nothing painted over it. An invoke with no expect is refused, and so is an app verb.
import { insideSecure, isSecure, liveExpect, liveNode, picksValue } from "./nodes";
import { Sight, UNCHECKABLE, onTop, readExpect, sameExpect, type InvokeExpect } from "./outside";
import { isEditableRoot } from "./roles";
import {
  FIRST_APP_VERB,
  STANDARD_VERBS,
  isLate,
  type PapPageInvoke,
  type PapPageResult,
  type ParamSpecJson,
  type StandardVerb,
} from "./types";
import { checkParams, verbAt, verbReply, type VerbResult } from "./verbs";

/** What the invoker needs from its provider. */
export interface InvokeHost {
  /** The element of node `id` as the host knows it, if still in the page. */
  element(id: number): Element | undefined;
  /** The seq of the last frame sent. */
  seq(): number;
  /** Sends the frames for what changed, now (nothing if not observed). */
  flush(): void;
  stopped(): boolean;
  /** The provider's root element. */
  root?(): Element;
}

const VERB_AT = new Map<number, StandardVerb>(
  Object.entries(STANDARD_VERBS).map(([name, index]) => [index, name as StandardVerb]),
);
/** setTimeout's longest delay; a deadline further off needs no timer. */
const MAX_TIMER_MS = 2 ** 31 - 1;

type Prepared = { refused: string } | { start: () => Promise<VerbResult> };

/** A request id the page remembers until its deadline has passed. */
interface Seen {
  deadline: bigint;
  result: Promise<PapPageResult>;
  finished: boolean;
}

/** An invoke waiting for the one running to finish. */
interface Waiting {
  inv: PapPageInvoke;
  expect: unknown;
  deadline: bigint;
  answer: (r: PapPageResult) => void;
  timer: number;
}

const now = () => BigInt(Date.now());
const refusal = (requestId: number, message: string): PapPageResult => ({ requestId, status: "refused", resultSeq: 0, message });

/** The request id an invoke carries, if it is one (a u53, as types.ts has
 * it). */
function readableId(v: unknown): number | undefined {
  return typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : undefined;
}

export class Invoker {
  /** Request ids whose deadline has not passed, or whose invoke still runs. */
  private readonly seen = new Map<number, Seen>();
  private readonly waiting: Waiting[] = [];
  /** The deadline of the invoke running now. */
  private running: bigint | null = null;

  /** `outside`: the page isn't ours (outside.ts). */
  constructor(
    private readonly host: InvokeHost,
    private readonly outside = false,
  ) {}

  /**
   * Answers every invoke, at the latest at its deadline, except one whose
   * verb hangs (the host times that one out):
   * - a request id seen before its deadline passed gets that invoke's reply,
   *   and it runs once; after the deadline the id is forgotten, so a host
   *   that starts its ids over is not refused for good;
   * - a late invoke is refused "late" at once;
   * - while a verb runs past its own deadline (it hangs), a new invoke is
   *   refused "busy" at once; the queue is never released while a verb runs;
   * - a queued invoke whose deadline passes while it waits is refused "late"
   *   then, by a timer, and never runs.
   *
   * `expect` is what the host judged, for an outside page (outside.ts).
   */
  invoke(inv: PapPageInvoke, expect?: InvokeExpect): Promise<PapPageResult> {
    const id = inv && typeof inv === "object" ? readableId(inv.requestId) : undefined;
    if (id === undefined) return Promise.resolve(refusal(0, "Bad invoke."));
    this.forget();
    const kept = this.seen.get(id);
    if (kept && !kept.finished && now() > kept.deadline) return Promise.resolve(refusal(id, "busy"));
    if (kept) return kept.result.then((r) => ({ ...r }));
    if (typeof inv.deadlineUnixMs !== "string" || isLate(inv.deadlineUnixMs)) return Promise.resolve(refusal(id, "late"));
    if (typeof inv.action !== "number" || !Number.isInteger(inv.action)) return Promise.resolve(refusal(id, "Bad invoke."));
    if (this.running !== null && now() > this.running) return Promise.resolve(refusal(id, "busy"));
    const deadline = BigInt(inv.deadlineUnixMs);
    let answer!: (r: PapPageResult) => void;
    const result = new Promise<PapPageResult>((r) => (answer = r));
    const entry: Seen = { deadline, result, finished: false };
    this.seen.set(id, entry);
    void result.then(() => (entry.finished = true));
    const w: Waiting = { inv, expect, deadline, answer, timer: 0 };
    const wait = Number(deadline - now()) + 1;
    if (wait <= MAX_TIMER_MS) w.timer = window.setTimeout(() => this.expire(w), wait);
    this.waiting.push(w);
    this.next();
    return result.then((r) => ({ ...r }));
  }

  /** Drops the ids whose deadline has passed and whose invoke is over. */
  private forget() {
    const t = now();
    for (const [id, s] of this.seen) if (s.finished && t > s.deadline) this.seen.delete(id);
  }

  /** A queued invoke's deadline passed: it is answered late, never run. */
  private expire(w: Waiting) {
    const i = this.waiting.indexOf(w);
    if (i < 0) return;
    this.waiting.splice(i, 1);
    w.answer(refusal(w.inv.requestId, "late"));
  }

  /** Starts the next queued invoke, if none runs. */
  private next() {
    if (this.running !== null) return;
    const w = this.waiting.shift();
    if (!w) return;
    clearTimeout(w.timer);
    this.running = w.deadline;
    this.run(w.inv, w.expect)
      .catch((): PapPageResult => ({ requestId: w.inv.requestId, status: "failed", resultSeq: 0, message: "The app could not do it." }))
      .then((r) => {
        w.answer(r);
        this.running = null;
        this.next();
      });
  }

  private async run(inv: PapPageInvoke, expect: unknown): Promise<PapPageResult> {
    const start = this.host.seq();
    const reply = (r: VerbResult): PapPageResult => {
      const seq = this.host.seq();
      const out: PapPageResult = { requestId: inv.requestId, status: r.status, resultSeq: seq > start ? seq : 0 };
      if (r.undoToken !== undefined) out.undoToken = r.undoToken;
      if (r.message !== undefined) out.message = r.message;
      return out;
    };
    if (this.host.stopped()) return reply({ status: "refused", message: "The page is closing." });
    // Checked as it would start: everything from here to the verb's start is
    // synchronous.
    if (typeof inv.deadlineUnixMs !== "string" || isLate(inv.deadlineUnixMs)) return reply({ status: "refused", message: "late" });
    const p = this.prepare(inv, expect);
    if ("refused" in p) return reply({ status: "refused", message: p.refused });
    let result: VerbResult;
    try {
      result = await p.start();
    } catch (e) {
      // The verb's own error, never its params (an undo token among them).
      console.error(`pap: action ${inv.action} failed:`, e instanceof Error ? e.name : typeof e);
      result = { status: "failed", message: "The app could not do it." };
    }
    // The app renders what changed (a framework batches to a microtask or
    // the next frame), then the frames that show it go out before the reply.
    await nextFrame();
    try {
      this.host.flush();
    } catch (e) {
      console.error("pap: could not send the frames for an action", e);
    }
    return reply(result);
  }

  private prepare(inv: PapPageInvoke, expect: unknown): Prepared {
    const { action } = inv;
    const node = inv.node ?? undefined;
    const verb = typeof action === "number" ? VERB_AT.get(action) : undefined;
    if (verb) {
      if (node === undefined) return { refused: "A standard verb needs a node." };
      const el = typeof node === "number" ? this.host.element(node) : undefined;
      if (!el) return { refused: "Unknown node." };
      const sight = this.outside ? new Sight() : undefined;
      const live = liveNode(el, sight);
      if (!live.actions.includes(action)) return { refused: `The node has no ${verb}.` };
      if (!live.enabled) return { refused: "The node is disabled." };
      if (typeof el.checkVisibility === "function" && !el.checkVisibility()) return { refused: "The node is not shown." };
      if (sight && verb !== "scroll_into_view" && verb !== "scroll_by") {
        const why = this.outsideRefusal(el, expect, sight);
        if (why) return { refused: why };
      }
      let params: unknown = inv.params;
      const value = (params as Record<string, unknown> | undefined)?.value;
      if (verb === "set_value" && typeof value === "number" && Number.isFinite(value)) {
        params = { ...(params as object), value: String(value) };
      }
      const c = checkParams(STANDARD_PARAMS[verb], params);
      if ("refused" in c) return c;
      return { start: async () => runStandard(verb, el, c.ok) };
    }
    if (typeof action === "number" && action >= FIRST_APP_VERB) {
      if (this.outside) return { refused: "Unknown verb." };
      const reg = verbAt(action);
      if (!reg) return { refused: "Unknown verb." };
      if (node !== undefined) return { refused: "An app verb takes no node." };
      const c = checkParams(reg.descriptor.params, inv.params);
      if ("refused" in c) return c;
      return { start: async () => verbReply(reg.descriptor, await reg.run(c.ok)) };
    }
    return { refused: "Unknown action." };
  }

  /** Why an outside page's verb on `el` must not start now, or null. */
  private outsideRefusal(el: Element, expect: unknown, sight: Sight): string | null {
    if (sight.faint(el)) return "The node is not shown.";
    const judged = readExpect(expect);
    if (!judged) return "Nothing to check it against: it wasn't judged.";
    const now = liveExpect(el, el === this.host.root?.(), sight);
    if (now.address === UNCHECKABLE) return "Its address can't be checked.";
    if (!sameExpect(judged, now)) return "It changed, so I looked again.";
    if (!onTop(el, sight)) return "Something else is on top of it.";
    return null;
  }
}

/** The next animation frame, or 50 ms when frames stop (a hidden surface). */
function nextFrame(): Promise<void> {
  return new Promise((r) => {
    const t = setTimeout(r, 50);
    requestAnimationFrame(() => {
      clearTimeout(t);
      r();
    });
  });
}

/** The params each standard verb takes. set_value's `value` may also be a
 * number (a range or number field); it is set as text. scroll_by's dx and dy
 * are layout points, as node bounds are. */
export const STANDARD_PARAMS: Record<StandardVerb, ParamSpecJson[]> = {
  press: [],
  focus: [],
  set_value: [{ name: "value", kind: "string" }],
  select: [],
  expand: [],
  collapse: [],
  scroll_into_view: [],
  scroll_by: [
    { name: "dx", kind: "number" },
    { name: "dy", kind: "number" },
  ],
  context_menu: [],
};

const done: VerbResult = { status: "done" };

/** Runs standard verb `verb` on `el` with params already checked against
 * STANDARD_PARAMS. The caller has checked that the element offers it and is
 * enabled. */
export function runStandard(verb: StandardVerb, el: Element, params: Record<string, unknown>): VerbResult {
  switch (verb) {
    case "press":
      click(el);
      return done;
    case "focus":
      if (!(el instanceof HTMLElement || el instanceof SVGElement)) return { status: "refused", message: "It can't take focus." };
      el.focus({ preventScroll: true });
      return done;
    case "set_value":
      return setValue(el, String(params.value));
    case "select":
      return select(el);
    case "expand":
    case "collapse":
      return expand(el, verb === "expand");
    case "scroll_into_view":
      el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
      return done;
    case "scroll_by": {
      // Points, like every rect the page sends.
      el.scrollBy({ left: params.dx as number, top: params.dy as number, behavior: "instant" });
      return done;
    }
    case "context_menu": {
      const r = el.getBoundingClientRect();
      el.dispatchEvent(
        new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          composed: true,
          view: window,
          button: 2,
          clientX: r.left + r.width / 2,
          clientY: r.top + r.height / 2,
        }),
      );
      return done;
    }
  }
}

/** A click as the element's own click() gives it: no pointer moves, no focus
 * changes. */
function click(el: Element) {
  if (el instanceof HTMLElement) el.click();
  else el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, composed: true, view: window }));
}

function fire(el: Element, value: string) {
  el.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, inputType: "insertReplacementText", data: value }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
}

function setValue(el: Element, value: string): VerbResult {
  // Never through a verb either: the field's value is the student's alone.
  if (insideSecure(el)) return { status: "refused", message: "A secure field's value is never set." };
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    // The prototype's setter, so a framework that wraps `value` on the
    // element still sees the change as the user's.
    const proto = el instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(el, value);
    fire(el, value);
    return done;
  }
  if (el instanceof HTMLSelectElement) {
    const option = [...el.options].find((o) => o.value === value) ?? [...el.options].find((o) => (o.label || o.text).trim() === value);
    if (!option || option.disabled) return { status: "refused", message: "No such choice." };
    el.value = option.value;
    fire(el, option.value);
    return done;
  }
  // A choice the page draws takes the value itself, or leaves it.
  if (picksValue(el)) {
    const taken = !el.dispatchEvent(new CustomEvent("pap-set-value", { cancelable: true, detail: value }));
    return taken ? done : { status: "refused", message: "No such choice." };
  }
  if (isEditableRoot(el)) {
    // Replacing the text would overwrite (and drop) a secure part inside it.
    if ([...el.querySelectorAll("*")].some(isSecure)) {
      return { status: "refused", message: "This text holds a secure part; its value is never set." };
    }
    // An editor that keeps its own copy of the text takes the value itself, so
    // that its lines come out as they do when they are typed.
    if (!el.dispatchEvent(new CustomEvent("pap-set-value", { cancelable: true, detail: value }))) return done;
    el.textContent = value;
    fire(el, value);
    return done;
  }
  return { status: "refused", message: "This control has no value the page can set." };
}

function select(el: Element): VerbResult {
  if (el instanceof HTMLOptionElement) {
    if (!el.selected) {
      el.selected = true;
      const owner = el.closest("select");
      if (owner) fire(owner, el.value);
    }
    return done;
  }
  const chosen =
    el.getAttribute("aria-selected") === "true" ||
    (el instanceof HTMLInputElement && (el.type === "radio" || el.type === "checkbox") && el.checked);
  if (!chosen) click(el);
  return done;
}

/** Expands or collapses: a click only when the state differs, so a second
 * call changes nothing. */
function expand(el: Element, open: boolean): VerbResult {
  const details = el instanceof HTMLDetailsElement ? el : el.tagName === "SUMMARY" ? el.parentElement : null;
  if (details instanceof HTMLDetailsElement) {
    if (details.open !== open) details.open = open;
    return done;
  }
  if ((el.getAttribute("aria-expanded") === "true") !== open) click(el);
  return done;
}
