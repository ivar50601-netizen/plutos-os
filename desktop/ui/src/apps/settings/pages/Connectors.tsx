// Connectors (SPEC-0033): the remote MCP servers the assistant may use. Each
// shows what it may do (only read, or change things too; every use asks
// first), its tools, and Remove, which asks first in the page. A connector
// whose tools changed what they say is held until the person accepts it.
// Adding one is on For developers; the host asks for the address and a token
// in its own window, so the page never sees either.
import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import type { AiConnectorsReply } from "../../../gen/apps/AiConnectorsReply";
import type { AiConnector } from "../../../gen/apps/AiConnector";
import type { AiConnectorKind } from "../../../gen/apps/AiConnectorKind";
import { appCall } from "@plutos/app/appbridge";
import "./small.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

const KIND: Record<AiConnectorKind, string> = {
  read: "Reads",
  change: "Changes things",
  send: "Sends things",
  delete: "Deletes things",
  pay: "Pays",
};

export function Connectors() {
  const [list, setList] = useState<AiConnectorsReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const cancel = useRef<HTMLButtonElement>(null);

  const fail = useCallback((e: unknown) => setError(words(e)), []);
  const show = useCallback((r: unknown) => {
    setError(null);
    setList(r as AiConnectorsReply);
  }, []);

  useEffect(() => {
    appCall({ call: "ai_connector_list" }).then(show, fail);
  }, [show, fail]);

  useEffect(() => {
    if (removing) cancel.current?.focus();
  }, [removing]);

  const allow = (c: AiConnector, on: boolean) => {
    appCall({ call: "ai_connector_allow_changes", args: { id: c.id, on } }).then(show, fail);
  };
  const refresh = (c: AiConnector) => {
    appCall({ call: "ai_connector_refresh", args: { id: c.id } }).then(show, fail);
  };
  const remove = (id: string) => {
    setRemoving(null);
    appCall({ call: "ai_connector_remove", args: { id } }).then(show, fail);
  };

  return (
    <main class="small" aria-label="Connectors">
      {error ? (
        <p class="small-error" role="alert">
          {error}
        </p>
      ) : null}
      {list?.message ? (
        <p class="small-note" role="status">
          {list.message}
        </p>
      ) : null}
      <section aria-labelledby="conn-h">
        <h2 id="conn-h">Services the assistant may use</h2>
        <p class="small-note">
          Each one is a server Plutos hasn't checked. The assistant asks you before every use, and a new one may
          only read.
        </p>
        {list?.device_only ? (
          <p class="small-note">&ldquo;This device only&rdquo; is on, so none of them is used.</p>
        ) : null}
        {list && list.connectors.length === 0 ? (
          <p class="small-note">No connectors yet. A developer can add a server by its address in For developers.</p>
        ) : null}
      </section>

      {(list?.connectors ?? []).map((c) => (
        <section key={c.id} aria-labelledby={`conn-${c.id}-h`} data-pap-key={`settings.connectors.${c.id}`}>
          <h2 id={`conn-${c.id}-h`}>{c.name}</h2>
          <p class="small-note">
            <span class="small-value">{c.address}</span>
            {c.has_token ? " · with a token kept in the keyring" : ""}
          </p>
          {c.changed ? (
            <div class="small-row">
              <span class="small-name">Its tools changed what they say they do. They are held until you check.</span>
              <button type="button" class="small-button" onClick={() => refresh(c)}>
                Accept the change
              </button>
            </div>
          ) : null}
          <div class="small-row">
            <label class="small-name" for={`conn-${c.id}-changes`}>
              Let it change things (each change asks you first)
            </label>
            <input
              id={`conn-${c.id}-changes`}
              type="checkbox"
              role="switch"
              checked={c.changes_allowed}
              onChange={(e) => allow(c, (e.target as HTMLInputElement).checked)}
            />
          </div>
          <ul class="small-zones" aria-label={`Tools of ${c.name}`}>
            {c.tools.map((t) => (
              <li key={t.name} class="small-row">
                <span class="small-name">{t.title ?? t.name}</span>
                <span class="small-value">
                  {KIND[t.kind]}
                  {t.usable ? "" : ` · ${t.note ?? "Not used"}`}
                </span>
              </li>
            ))}
          </ul>
          <div class="small-row">
            <span class="small-name">Remove it, its tools and its token</span>
            <button type="button" class="small-button" onClick={() => setRemoving(c.id)}>
              Remove
            </button>
          </div>
          {removing === c.id ? (
            <div class="small-ask" role="alertdialog" aria-labelledby={`conn-${c.id}-ask`}>
              <p id={`conn-${c.id}-ask`} class="small-ask-h">
                Remove {c.name}?
              </p>
              <div class="small-buttons">
                <button type="button" class="small-button" onClick={() => remove(c.id)}>
                  Remove
                </button>
                <button type="button" class="small-button" ref={cancel} onClick={() => setRemoving(null)}>
                  Cancel
                </button>
              </div>
            </div>
          ) : null}
        </section>
      ))}
    </main>
  );
}
