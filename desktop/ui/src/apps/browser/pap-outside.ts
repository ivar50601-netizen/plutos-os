// Plutos Browser's script in a web page (Task 45g): the page as a PAP tree,
// built with pap-web's rules for a page that isn't ours (`outside: true`,
// packages/app/src/pap/outside.ts). build.mjs bundles it alone into
// dist/pap-outside.js, outside dist/apps, so no Plutos page ever serves it;
// the browser embeds it and adds it to a tab (desktop/apps/browser/src/
// inject.rs) only while the tab is the one shown, someone observes the
// window and the page's site is allowed.
//
// It runs in the script world "plutos-pap", never in the page's own world:
// the page's scripts can't see its globals, call it or post to its handler,
// plutosPap, which exists only in this world. Nothing is written into the
// page and no event is sent to it; the one thing the page sees is an action
// the helper asks for (a press is an untrusted click, as WebKit marks every
// click a script makes).
//
// The browser wraps this script with the site it read from its own view
// (PLUTOS_PAP_SITE, the origin as the network writes it): in a document of
// any other origin (the tab went on before the script came) nothing at all
// happens here.
//
// To the browser (each a JSON string): `open` with this page's token, `frame`
// and `result`. From it (plutosPapHost): `pap_observed`, `pap_resync`,
// `pap_invoke` (with the token of the page it was sent to, and the helper's
// `expect` for the node) and `stop`.
import { startProvider, type Provider } from "@plutos/app/pap/observe";
import { readExpect } from "@plutos/app/pap/outside";
import type { PapPageInvoke, PapPageResult } from "@plutos/app/pap/types";

declare const PLUTOS_PAP_SITE: string | undefined;

interface Handler {
  postMessage(m: string): void;
}

/** What this script keeps in its own world: whether a provider runs here. */
interface Here {
  live: boolean;
}

const world = globalThis as unknown as {
  plutosPap?: Here;
  plutosPapHost?: (e: unknown) => void;
  webkit?: { messageHandlers?: { plutosPap?: Handler } };
};

/** Starts over after a refused frame at most this many times in a row. */
const MAX_RESYNCS = 3;

function newToken(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

function start() {
  if (window.top !== window) return;
  if (typeof PLUTOS_PAP_SITE !== "string" || PLUTOS_PAP_SITE !== location.origin) return;
  if (world.plutosPap?.live) return;
  const handler = world.webkit?.messageHandlers?.plutosPap;
  if (!handler) return;
  const here: Here = { live: true };
  world.plutosPap = here;
  const token = newToken();
  let provider: Provider | null = null;
  let on = false;
  let resyncs = 0;
  /** An `open` went and its answer hasn't come yet. */
  let opening = false;

  const post = (m: unknown) => {
    if (!here.live) return;
    try {
      handler.postMessage(JSON.stringify(m));
    } catch {
      // Nothing to say: the page never hears from this world.
    }
  };
  const open = () => {
    opening = true;
    post({ kind: "open", token });
  };
  const answer = (inv: PapPageInvoke, message: string): PapPageResult => ({
    requestId: inv.requestId,
    status: "refused",
    resultSeq: 0,
    message,
  });
  const stop = () => {
    if (!here.live) return;
    provider?.stop();
    provider = null;
    here.live = false;
    world.plutosPapHost = undefined;
  };

  world.plutosPapHost = (raw: unknown) => {
    if (!here.live || !raw || typeof raw !== "object") return;
    const e = raw as { event?: unknown; data?: { on?: unknown } & PapPageInvoke; token?: unknown; expect?: unknown };
    switch (e.event) {
      case "pap_observed": {
        // The browser answers every `open` with this. Observed again
        // otherwise: opening again clears a tree the browser had stopped
        // taking.
        const want = e.data?.on === true;
        if (want && !on && !opening) {
          resyncs = 0;
          open();
        }
        opening = false;
        on = want;
        provider ??= startProvider({
          send: (frame) => post({ kind: "frame", frame }),
          root: document.body ?? document.documentElement,
          outside: true,
        });
        provider.observed(want);
        break;
      }
      case "pap_resync":
        if (resyncs >= MAX_RESYNCS) {
          on = false;
          provider?.observed(false);
          return;
        }
        resyncs++;
        open();
        if (on) provider?.snapshot();
        break;
      case "pap_invoke": {
        const inv = e.data;
        if (!inv || typeof inv !== "object") return;
        if (e.token !== token || !provider) {
          post({ kind: "result", result: answer(inv, "That page has changed. Read it again.") });
          return;
        }
        // What the helper judged the node as (Task 45m): the page does the
        // action only if the element still shows exactly that; with none,
        // the outside rules refuse it.
        provider.invoke(inv, readExpect(e.expect)).then(
          (result) => post({ kind: "result", result }),
          () => post({ kind: "result", result: { ...answer(inv, "The action failed."), status: "failed" } }),
        );
        break;
      }
      case "stop":
        stop();
        break;
    }
  };
  open();
}

start();
