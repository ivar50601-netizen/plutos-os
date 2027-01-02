// An app page's side of its bridge: calls go to the app host (pikko-app) as
// JSON strings through the one `pikko` message handler and come back as a
// Reply. Same wire as the shell's bridge (bridge.ts), with the app's own
// call types (gen/apps).
import type { AppCall } from "../../../src/gen/apps/AppCall";
import type { AppEnvelope } from "../../../src/gen/apps/AppEnvelope";
import type { Reply } from "../../../src/gen/Reply";
import { startProvider, type Provider, type ProviderOptions } from "./pap/observe";
import { trackCall } from "./pap/settle";
import type { PapHostEvent, PapPageFrame } from "./pap/types";

interface PikkoHandler {
  postMessage(message: string): Promise<unknown>;
}

declare global {
  interface Window {
    webkit?: { messageHandlers?: { pikko?: PikkoHandler } };
  }
}

let nextId = 1;

/** True when this page is an editor inside an Office tab: its calls go
 * through the Office page (its parent), which says whose they are. */
export const embedded = window.parent !== window;

/** What an embedded page asks its parent, and what comes back. */
export interface FrameCall {
  pikko: "call";
  id: number;
  body: AnyCall;
}
export interface FrameReply {
  pikko: "reply";
  id: number;
  ok: unknown;
  err: string | null;
}

const waiting = new Map<number, { ok(v: unknown): void; fail(e: Error): void }>();

if (embedded) {
  window.addEventListener("message", (ev: MessageEvent) => {
    // Replies are matched by the id this page chose, and only pages of the
    // same app (one origin) can send anything here. The sender is not
    // compared with the parent: a browser names the sender of a message posted
    // from a later promise step as the receiving window itself.
    const m = ev.data as { pikko?: string; id?: number; ok?: unknown; err?: string | null; text?: string } | null;
    if (m?.pikko === "reply" && typeof m.id === "number") {
      const w = waiting.get(m.id);
      if (!w) return;
      waiting.delete(m.id);
      if (m.err !== null && m.err !== undefined) w.fail(new Error(m.err));
      else w.ok(m.ok);
    } else if (m?.pikko === "event" && typeof m.text === "string") {
      window.__pikko?.onEvent(m.text);
    }
  });
}

function nextCallId(): number {
  const id = nextId;
  nextId = nextId >= 0xffffffff ? 1 : nextId + 1;
  return id;
}

/** Any app's own call: `{ call: "<ns>_<name>", args? }`. Same wire and same
 * PAP busy tracking as `appCall`. */
export function call<C extends { call: string; args?: unknown }>(c: C): Promise<unknown> {
  // Not embedded, it goes through hostCall, which counts it.
  return embedded ? trackCall(c.call, () => frameCall(c)) : hostCall(c, undefined);
}

/** The shape of any call on the wire. */
type AnyCall = { call: string; args?: unknown };

/** Asks the host; resolves with the reply's `ok`, rejects with its `err`.
 * While it is in flight the page is busy for the agent (pap/settle.ts).
 * The built-in apps' calls are typed (`AppCall`); `call` takes any. */
export function appCall(c: AppCall): Promise<unknown> {
  return call(c);
}

/** An embedded editor's call, through the Office page (its parent). */
function frameCall(c: AnyCall): Promise<unknown> {
  const id = nextCallId();
  return new Promise<unknown>((ok, fail) => {
    waiting.set(id, { ok, fail });
    const m: FrameCall = { pikko: "call", id, body: c };
    window.parent.postMessage(m, "*");
  });
}

/** The Office page's own way to the host: `tab` says which tab's editor the
 * call is for (the host holds each tab to its one editor), or none for Home's. */
export function hostCall(c: AnyCall, tab: number | undefined): Promise<unknown> {
  return trackCall(c.call, () => postToHost(c, tab));
}

async function postToHost(c: AnyCall, tab: number | undefined): Promise<unknown> {
  const handler = window.webkit?.messageHandlers?.pikko;
  if (!handler) {
    throw new Error("Not running inside Plutos's app host.");
  }
  // The host checks the call; the type here only has to carry it.
  const body = c as AppCall;
  const envelope: AppEnvelope = tab === undefined ? { id: nextCallId(), body } : { id: nextCallId(), body, tab };
  const reply = (await handler.postMessage(JSON.stringify(envelope))) as Reply;
  if (reply.err !== null && reply.err !== undefined) {
    throw new Error(reply.err);
  }
  return reply.ok;
}

declare global {
  interface Window {
    __pikko?: { onEvent(e: string): void };
  }
}

const hostListeners = new Set<(event: unknown) => void>();

/** Calls `cb` with each event the host pushes (the event's JSON, parsed and
 * never evaluated); returns a function that stops it. */
export function onHostEvent(cb: (event: unknown) => void): () => void {
  hostListeners.add(cb);
  return () => {
    hostListeners.delete(cb);
  };
}

window.__pikko = {
  onEvent(text: string) {
    let event: unknown;
    try {
      event = JSON.parse(text);
    } catch {
      return;
    }
    for (const cb of [...hostListeners]) cb(event);
  },
};

/** Calls `cb` with the id of each item chosen from this app's menu in the
 * menu bar (`{"event":"menu","data":{"item":…}}`). The id is one the app's
 * own menu model has; the page does what the same key would do, and ignores
 * any id it doesn't know. Returns a function that stops it. */
export function onAppMenu(cb: (item: string) => void): () => void {
  return onHostEvent((e) => {
    const ev = e as { event?: unknown; data?: { item?: unknown } } | null;
    if (ev?.event === "menu" && typeof ev.data?.item === "string") cb(ev.data.item);
  });
}

// ---------------------------------------------------------------------------
// PAP: the page's tree for the agent (F13, F14)
// ---------------------------------------------------------------------------

/** Starts over after a refused frame at most this many times in a row; then
 * the page stops sending until the host next says it is observed. */
const MAX_PAP_RESYNCS = 3;

/** A new page token: 32 hex digits from the system's random source. */
function newPageToken(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Starts this page's PAP provider (packages/app/src/pap) on its bridge: frames go to
 * the host as `pap_frame` calls, and the host's `pap_invoke` and
 * `pap_observed` events reach the provider. Nothing is built until the host
 * says someone observes the page.
 *
 * The host checks every frame. When it refuses one it drops the page's frames
 * until the page opens again, so the page sends `pap_open` and a fresh
 * snapshot. Replies come back in the order the calls went, so a reply to a
 * frame sent before that `pap_open` is ignored.
 *
 * Every `pap_open` carries this page's own token, and the host sends each
 * invoke with the token its page last opened with. One with another token
 * was meant for the page here before a reload, sent before the host had this
 * page's `pap_open`: its ids may name other nodes here, so it is refused and
 * never runs.
 */
export function startAppProvider(opts: Omit<ProviderOptions, "send"> = {}): Provider {
  const token = newPageToken();
  const open = () => appCall({ call: "pap_open", args: { token } });
  let on = false;
  /** Bumped with every `pap_open`: replies to older frames are stale. */
  let epoch = 0;
  let resyncs = 0;

  const send = (frame: PapPageFrame) => {
    const sentIn = epoch;
    appCall({ call: "pap_frame", args: { frame } }).then(
      () => {
        // Accepted, and everything before it since the last pap_open was too.
        const whole = frame.kind !== "snapshot" || !frame.more;
        if (sentIn === epoch && whole) resyncs = 0;
      },
      (e: unknown) => {
        if (sentIn === epoch) refused(e);
      },
    );
  };
  const provider = startProvider({ ...opts, send });

  const setObserved = (want: boolean) => {
    on = want;
    if (want) resyncs = 0;
    provider.observed(want);
  };
  const refused = (e: unknown) => {
    epoch++;
    if (resyncs >= MAX_PAP_RESYNCS) {
      console.error("pap: the host keeps refusing this page's tree", e);
      on = false;
      provider.observed(false);
      return;
    }
    resyncs++;
    // pap_open and the snapshot go in this order, before any other frame.
    void open().catch(() => undefined);
    if (on) provider.snapshot();
  };

  const stopEvents = onHostEvent((e) => {
    const ev = e as (PapHostEvent & { tab?: unknown; token?: unknown }) | null;
    // Office's own page hears its tabs' events too, tagged with their tab
    // for it to hand on: they are never its own (a tab's invoke names a node
    // in that tab's ids). An editor inside a tab gets its own with the tag.
    if (!embedded && ev?.tab !== undefined) return;
    if (ev?.event === "pap_observed" && typeof ev.data?.on === "boolean") {
      if (ev.data.on && !on) {
        // Opening again clears a page the host had stopped listening to.
        epoch++;
        void open().catch(() => undefined);
      }
      setObserved(ev.data.on);
    } else if (ev?.event === "pap_resync") {
      // The host dropped a change this page never finished: start over.
      epoch++;
      void open().catch(() => undefined);
      if (on) provider.snapshot();
    } else if (ev?.event === "pap_invoke" && ev.data && typeof ev.data === "object") {
      if (ev.token !== token) {
        // Meant for the page here before this one loaded.
        const result = { requestId: ev.data.requestId, status: "refused", resultSeq: 0, message: "That page has changed. Read it again." } as const;
        void appCall({ call: "pap_result", args: { result } }).catch(() => undefined);
        return;
      }
      provider
        .invoke(ev.data)
        .then((result) => appCall({ call: "pap_result", args: { result } }))
        .catch(() => undefined);
    }
  });

  epoch++;
  open().then(
    (r) => setObserved((r as { on?: unknown } | null)?.on === true),
    () => undefined,
  );

  return {
    observed: setObserved,
    snapshot: () => provider.snapshot(),
    settle: (busy) => provider.settle(busy),
    invoke: (inv) => provider.invoke(inv),
    stop() {
      stopEvents();
      provider.stop();
    },
  };
}
