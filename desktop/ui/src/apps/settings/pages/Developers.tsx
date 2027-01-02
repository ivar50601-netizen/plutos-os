// For developers: "show me how", remote login (only when the computer has it),
// the one ask that sets up developer tools, and "Add a server by address"
// (connectors, SPEC-0033: the host asks for the address and a token in its own
// window; the page names neither). Remote login asks first, in
// the page, and the system asks for permission too. The tools ask is a fixed
// ask sent through the ask bar; the page sends no text.
import { useCallback, useEffect, useState } from "preact/hooks";
import type { DevInfoReply } from "../../../gen/apps/DevInfoReply";
import type { AiConnectorsReply } from "../../../gen/apps/AiConnectorsReply";
import { appCall } from "@plutos/app/appbridge";
import { useAskFocus } from "./ask";
import "./small.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export function Developers() {
  const [info, setInfo] = useState<DevInfoReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const [sent, setSent] = useState(false);
  const [added, setAdded] = useState<string | null>(null);
  const box = useAskFocus(asking);
  const dismiss = () => {
    box.returning();
    setAsking(false);
  };

  const fail = useCallback((e: unknown) => setError(words(e)), []);

  useEffect(() => {
    appCall({ call: "dev_info" }).then((r) => setInfo(r as DevInfoReply), fail);
  }, [fail]);

  const setShowHow = (on: boolean) => {
    setError(null);
    const before = info;
    if (info) setInfo({ ...info, show_me_how: on });
    appCall({ call: "ai_set_pref", args: { pref: { show_me_how: on } } }).catch((e: unknown) => {
      setInfo(before);
      fail(e);
    });
  };

  const setSsh = (on: boolean) => {
    setError(null);
    setAsking(false);
    appCall({ call: "dev_set_ssh", args: { on } }).then((r) => setInfo(r as DevInfoReply), fail);
  };

  const askTools = () => {
    setError(null);
    setSent(false);
    appCall({ call: "dev_ask_tools" }).then(() => setSent(true), fail);
  };

  const addServer = () => {
    setError(null);
    setAdded(null);
    appCall({ call: "ai_connector_add" }).then((r) => {
      // Null: the person cancelled the window.
      if (r) setAdded((r as AiConnectorsReply).message ?? "Added.");
    }, fail);
  };

  const ssh = info?.ssh ?? null;

  return (
    <main class="small" aria-label="For developers">
      {error ? (
        <p class="small-error" role="alert">
          {error}
        </p>
      ) : null}

      <section aria-labelledby="dev-assistant-h">
        <h2 id="dev-assistant-h">Assistant</h2>
        <div class="small-row">
          <label class="small-name" for="dev-show-how">
            Show me how the assistant did it
          </label>
          <input
            id="dev-show-how"
            type="checkbox"
            role="switch"
            data-pap-key="settings.developers.show_me_how"
            disabled={info === null}
            checked={info?.show_me_how === true}
            onChange={(e) => setShowHow((e.target as HTMLInputElement).checked)}
          />
        </div>
        <div class="small-row">
          <span class="small-name">Set up developer tools</span>
          <button type="button" class="small-button" onClick={askTools}>
            Ask the assistant
          </button>
        </div>
        {sent ? (
          <p class="small-note" role="status">
            Sent. Watch the ask bar to see what it plans.
          </p>
        ) : null}
      </section>

      <section aria-labelledby="dev-conn-h">
        <h2 id="dev-conn-h">Connectors</h2>
        <div class="small-row">
          <span class="small-name">Let the assistant use a remote MCP server Plutos hasn't checked</span>
          <button type="button" class="small-button" data-pap-key="settings.developers.add_server" onClick={addServer}>
            Add a server by address
          </button>
        </div>
        {added ? (
          <p class="small-note" role="status">
            {added} <a href="#connectors">See it in Connectors</a>
          </p>
        ) : null}
      </section>

      {ssh ? (
        <section aria-labelledby="dev-ssh-h">
          <h2 id="dev-ssh-h">Remote login</h2>
          <div class="small-row">
            <label class="small-name" for="dev-ssh">
              Let other computers sign in with SSH
            </label>
            <input
              id="dev-ssh"
              type="checkbox"
              role="switch"
              data-pap-key="settings.developers.ssh"
              checked={ssh.enabled && ssh.active}
              onChange={(e) => {
                const on = (e.target as HTMLInputElement).checked;
                if (on) {
                  box.openedBy(e.currentTarget);
                  setAsking(true);
                } else setSsh(false);
              }}
            />
          </div>
          {asking ? (
            <div
              class="small-ask"
              role="alertdialog"
              aria-labelledby="dev-ask-h"
              aria-describedby="dev-ask-d"
              onKeyDown={box.escape(dismiss)}
            >
              <p id="dev-ask-h" class="small-ask-h">
                Turn on remote login?
              </p>
              <p id="dev-ask-d" class="small-note">
                Other computers on your network will be able to try to sign in as you. Only turn this on if you
                need it. The computer will ask for permission.
              </p>
              <div class="small-buttons">
                <button type="button" class="small-button" onClick={() => setSsh(true)}>
                  Turn on
                </button>
                <button type="button" class="small-button" ref={box.cancel} onClick={dismiss}>
                  Cancel
                </button>
              </div>
            </div>
          ) : null}
        </section>
      ) : null}
    </main>
  );
}
