// The common frame of every built-in app: the page's one root, Pikko's focus
// ring and "never a web page" rules (base.css), and the start-up handshake.
// The compositor draws the 40 px title bar, so the frame has none.
//
// startApp() draws the frame, and after two animation frames (the first
// frame is on screen) calls app_ready. The reply hands back the state the app
// last kept with app_save_state (null the first time, or when it kept none):
// the page was gone while the app was hidden, and this is how it comes back.
import { type ComponentChildren, render } from "preact";
import { useEffect, useState } from "preact/hooks";
import "../base.css";
import "./app.css";
import { appCall, embedded } from "../appbridge";
import { followContrast } from "./contrast";

/** What the host gives an app's body. */
export interface AppApi {
  /** The state kept by the last app_save_state, or null. */
  restored: string | null;
  /** How the window was asked for (Files: place, folder token, notice), or
   * null for an app that is told nothing. Words and tokens, never paths. */
  launch: unknown;
  /** Keeps `state` (at most 32 KB) with the window, for the next start. */
  saveState(state: string): void;
  /** Sets the window title (at most 120 characters). */
  setTitle(title: string): void;
  /** Asks the host to close this window. */
  close(): void;
}

function report(what: string, e: unknown): void {
  console.log(`app: ${what} failed: ${e instanceof Error ? e.message : String(e)}`);
}

const api = (restored: string | null, launch: unknown): AppApi => ({
  restored,
  launch,
  saveState(state) {
    appCall({ call: "app_save_state", args: { state } }).catch((e: unknown) => report("app_save_state", e));
  },
  setTitle(title) {
    appCall({ call: "app_set_title", args: { title } }).catch((e: unknown) => report("app_set_title", e));
  },
  close() {
    appCall({ call: "app_request_close" }).catch((e: unknown) => report("app_request_close", e));
  },
});

/** How an app is drawn: "dark" (the default until each app moves) or
 * "light", the white apps of step two (app.css). */
export type AppLook = "dark" | "light";

function Frame({ body, look }: { body: (api: AppApi) => ComponentChildren; look: AppLook }) {
  const [ready, setReady] = useState<{ restored: string | null; launch: unknown } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        appCall({ call: "app_ready" }).then(
          (reply) => {
            const r = reply as { state?: unknown; launch?: unknown } | null;
            setReady({ restored: typeof r?.state === "string" ? r.state : null, launch: r?.launch ?? null });
          },
          (e: unknown) => {
            report("app_ready", e);
            setFailed(e instanceof Error ? e.message : String(e));
          },
        );
      }),
    );
  }, []);
  return (
    <div class="app-frame" data-look={look}>
      {ready ? (
        body(api(ready.restored, ready.launch))
      ) : failed !== null ? (
        <p class="app-start-failed" role="alert">
          This app couldn't start. {failed}
        </p>
      ) : null}
    </div>
  );
}

/** An editor inside an Office tab does not see the keys that switch and close
 * tabs: the frame has the keyboard. It tells the Office page, which acts on
 * them, and the editor never gets them. */
function forwardTabKeys(): void {
  window.addEventListener(
    "keydown",
    (e) => {
      const k = e.key.toLowerCase();
      if (!(e.ctrlKey || e.metaKey) || e.altKey || (k !== "tab" && k !== "w" && k !== "pagedown" && k !== "pageup")) return;
      e.preventDefault();
      e.stopPropagation();
      window.parent.postMessage({ pikko: "key", key: e.key, shift: e.shiftKey }, "*");
    },
    true,
  );
}

/** Draws the frame in the page's root, follows high contrast and starts the
 * handshake. */
export function startApp(body: (api: AppApi) => ComponentChildren, opts: { look?: AppLook } = {}): void {
  if (embedded) forwardTabKeys();
  followContrast();
  const root = document.getElementById("root");
  if (root) {
    render(<Frame body={body} look={opts.look ?? "dark"} />, root);
  }
}
