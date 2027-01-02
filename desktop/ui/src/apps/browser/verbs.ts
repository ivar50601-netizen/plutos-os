// What the assistant may do with the browser itself (Task 45m): the chrome's
// verbs, registered only while it publishes its tree (an ordinary window; a
// private window and a web app's have none). The browser checks every call
// again (desktop/apps/browser/src/verbs.rs, whose VERBS list these match):
// an address is opened only when it is a website's, and never in a private
// window. agentd judges each: `browser.open` by `judge_open`; the others
// have no undo, so they ask first, and a print is a send.
//
// No verb fills or reads a password, opens a private window or changes a
// site's rights.
import { appCall } from "@plutos/app/appbridge";
import { registerUndoVerb, registerVerb, type VerbResult } from "@plutos/app/pap/verbs";

const done: VerbResult = { status: "done" };

function refused(e: unknown): VerbResult {
  return { status: "refused", message: e instanceof Error ? e.message : String(e) };
}

/** Registers the verbs; returns the function that takes them away. */
export function registerBrowserVerbs(): () => void {
  const off = [
    registerVerb(
      {
        id: "browser.open",
        label: "Open a page",
        params: [
          { name: "url", kind: "string" },
          { name: "new_tab", kind: "boolean" },
        ],
        risk: "change",
        undo: "app",
      },
      async (p) => {
        try {
          const r = (await appCall({
            call: "browser_open",
            args: { address: p.url as string, new_tab: p.new_tab === true },
          })) as { token?: unknown } | null;
          const token = typeof r?.token === "string" ? r.token : undefined;
          return token ? { status: "done", undoToken: token } : done;
        } catch (e) {
          return refused(e);
        }
      },
    ),
    registerUndoVerb("browser", "Take back opening a page", async (token) => {
      try {
        await appCall({ call: "browser_undo", args: { token } });
        return done;
      } catch (e) {
        return refused(e);
      }
    }),
    registerVerb(
      {
        id: "browser.download",
        label: "Download",
        params: [{ name: "link", kind: "string" }],
        risk: "change",
        undo: "none",
      },
      async (p) => {
        try {
          await appCall({ call: "browser_download", args: { address: p.link as string } });
          return done;
        } catch (e) {
          return refused(e);
        }
      },
    ),
    registerVerb(
      { id: "browser.print", label: "Print", params: [], risk: "send", undo: "none" },
      async () => {
        try {
          await appCall({ call: "browser_menu", args: { item: "print" } });
          return done;
        } catch (e) {
          return refused(e);
        }
      },
    ),
    registerVerb(
      { id: "browser.open_in_firefox", label: "Open in Firefox", params: [], risk: "change", undo: "none" },
      async () => {
        try {
          await appCall({ call: "browser_menu", args: { item: "open_in_firefox" } });
          return done;
        } catch (e) {
          return refused(e);
        }
      },
    ),
  ];
  return () => off.forEach((f) => f());
}
