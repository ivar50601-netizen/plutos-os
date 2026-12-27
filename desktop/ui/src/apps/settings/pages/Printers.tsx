// Printers & scanners: the printers the computer has (state, ink, the default
// one, A4 paper), adding one found on the network, removing one, and scanning
// a page to a PDF. Adding and removing ask first, in the page. Names come from
// the devices and are shown as plain text; the page names a printer only by
// its name from the latest list and a found printer or scanner only by the
// token it was given. Each button's name says which printer or scanner it acts
// on ("Remove Office laser"), its visible words first. Errors are the plain
// words the computer gives.
import { useCallback, useEffect, useState } from "preact/hooks";
import type { FoundPrinterView } from "../../../gen/apps/FoundPrinterView";
import type { PrintDiscoverReply } from "../../../gen/apps/PrintDiscoverReply";
import type { PrintListReply } from "../../../gen/apps/PrintListReply";
import type { PrinterStateView } from "../../../gen/apps/PrinterStateView";
import type { PrinterView } from "../../../gen/apps/PrinterView";
import type { ScanDoneReply } from "../../../gen/apps/ScanDoneReply";
import type { ScanListReply } from "../../../gen/apps/ScanListReply";
import { appCall } from "@plutos/app/appbridge";
import { useAskFocus } from "./ask";
import "./small.css";

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export const stateWords = (s: PrinterStateView): string =>
  s === "idle"
    ? "Ready"
    : s === "printing"
      ? "Printing"
      : s === "offline"
        ? "Can't be reached"
        : "Paused";

type Asking = { kind: "add"; found: FoundPrinterView } | { kind: "remove"; name: string };

export function Printers() {
  const [list, setList] = useState<PrintListReply | null>(null);
  const [found, setFound] = useState<FoundPrinterView[] | null>(null);
  const [looking, setLooking] = useState(false);
  const [scanners, setScanners] = useState<ScanListReply | null>(null);
  const [scanning, setScanning] = useState(false);
  const [saved, setSaved] = useState<string | null>(null);
  const [asking, setAsking] = useState<Asking | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const box = useAskFocus(asking !== null);
  const dismiss = () => {
    box.returning();
    setAsking(null);
  };

  const fail = useCallback((e: unknown) => setError(words(e)), []);

  useEffect(() => {
    appCall({ call: "print_list" }).then((r) => setList(r as PrintListReply), fail);
    appCall({ call: "scan_list" }).then((r) => setScanners(r as ScanListReply), fail);
  }, [fail]);

  /** A call that changes a printer; it replies with the new list. */
  const change = (call: Parameters<typeof appCall>[0]) => {
    setError(null);
    setAsking(null);
    setBusy(true);
    appCall(call)
      .then((r) => setList(r as PrintListReply), fail)
      .finally(() => setBusy(false));
  };

  const look = () => {
    setError(null);
    setFound(null);
    setLooking(true);
    appCall({ call: "print_discover" })
      .then((r) => setFound((r as PrintDiscoverReply).found), fail)
      .finally(() => setLooking(false));
  };

  const scan = (token: string) => {
    setError(null);
    setSaved(null);
    setScanning(true);
    appCall({ call: "scan_to_pdf", args: { token } })
      .then((r) => setSaved((r as ScanDoneReply).name), fail)
      .finally(() => setScanning(false));
  };

  const printers: PrinterView[] = list?.printers ?? [];

  return (
    <main class="small" aria-label="Printers and scanners">
      {error ? (
        <p class="small-error" role="alert">
          {error}
        </p>
      ) : null}

      <section aria-labelledby="print-h">
        <h2 id="print-h">Printers</h2>
        {list === null ? null : !list.available ? (
          <p class="small-note" role="status">
            Printing isn't set up on this computer.
          </p>
        ) : (
          <>
            {printers.length === 0 ? (
              <p class="small-note" role="status">
                No printers found.
              </p>
            ) : null}
            <ul class="small-list" aria-label="Printers">
              {printers.map((p) => (
                <li key={p.name} class="small-item">
                  <div class="small-row">
                    <span class="small-name">{p.name}</span>
                    <span class="small-value">
                      {stateWords(p.state)}
                      {p.is_default ? ", default" : ""}
                    </span>
                  </div>
                  {p.ink.map((i) => (
                    <p key={i.name} class={i.low ? "small-note small-low" : "small-note"}>
                      {i.name}: {i.percent}%{i.low ? " (low)" : ""}
                    </p>
                  ))}
                  {p.actionable ? (
                    <div class="small-buttons">
                      {p.is_default ? null : (
                        <button
                          type="button"
                          class="small-button"
                          aria-label={`Make default: ${p.name}`}
                          disabled={busy}
                          onClick={() => change({ call: "print_set_default", args: { name: p.name } })}
                        >
                          Make default
                        </button>
                      )}
                      <button
                        type="button"
                        class="small-button"
                        aria-label={`Use A4 paper for ${p.name}`}
                        disabled={busy}
                        onClick={() => change({ call: "print_set_a4", args: { name: p.name } })}
                      >
                        Use A4 paper
                      </button>
                      <button
                        type="button"
                        class="small-button"
                        aria-label={`Remove ${p.name}`}
                        disabled={busy}
                        onClick={(e) => {
                          box.openedBy(e.currentTarget);
                          setAsking({ kind: "remove", name: p.name });
                        }}
                      >
                        Remove
                      </button>
                    </div>
                  ) : null}
                </li>
              ))}
            </ul>
            <div class="small-buttons">
              <button type="button" class="small-button" disabled={looking || busy} onClick={look}>
                Add a printer
              </button>
            </div>
            <p class="small-note">To add a printer by its model, ask Plutos in the Ask Settings box.</p>
            {looking ? (
              <p class="small-note" role="status">
                Looking for printers…
              </p>
            ) : null}
            {found !== null && !looking ? (
              found.length === 0 ? (
                <p class="small-note" role="status">
                  I didn't find any new printers. Check that the printer is on and on the same network.
                </p>
              ) : (
                <ul class="small-list" aria-label="Printers I found">
                  {found.map((f) => (
                    <li key={f.token} class="small-row">
                      <span class="small-name">{f.name}</span>
                      <button
                        type="button"
                        class="small-button"
                        aria-label={`Add ${f.name}`}
                        disabled={busy}
                        onClick={(e) => {
                          box.openedBy(e.currentTarget);
                          setAsking({ kind: "add", found: f });
                        }}
                      >
                        Add
                      </button>
                    </li>
                  ))}
                </ul>
              )
            ) : null}
            {asking ? (
              <div
                class="small-ask"
                role="alertdialog"
                aria-labelledby="print-ask-h"
                aria-describedby="print-ask-d"
                onKeyDown={box.escape(dismiss)}
              >
                <p id="print-ask-h" class="small-ask-h">
                  {asking.kind === "add" ? "Add this printer?" : "Remove this printer?"}
                </p>
                <p id="print-ask-d" class="small-note">
                  {asking.kind === "add"
                    ? `${asking.found.name} will be added to this computer. The computer may ask for permission.`
                    : `${asking.name} will be taken off this computer. The printer itself isn't touched.`}
                </p>
                <div class="small-buttons">
                  <button
                    type="button"
                    class="small-button"
                    onClick={() =>
                      change(
                        asking.kind === "add"
                          ? { call: "print_add", args: { token: asking.found.token } }
                          : { call: "print_remove", args: { name: asking.name } },
                      )
                    }
                  >
                    {asking.kind === "add" ? "Add" : "Remove"}
                  </button>
                  <button type="button" class="small-button" ref={box.cancel} onClick={dismiss}>
                    Cancel
                  </button>
                </div>
              </div>
            ) : null}
          </>
        )}
      </section>

      <section aria-labelledby="scan-h">
        <h2 id="scan-h">Scanners</h2>
        {scanners === null ? null : scanners.scanners.length === 0 ? (
          <p class="small-note" role="status">
            No scanners found.
          </p>
        ) : (
          <ul class="small-list" aria-label="Scanners">
            {scanners.scanners.map((s) => (
              <li key={s.token} class="small-row">
                <span class="small-name">{s.name}</span>
                <button
                  type="button"
                  class="small-button"
                  aria-label={`Scan a page with ${s.name}`}
                  disabled={scanning}
                  onClick={() => scan(s.token)}
                >
                  Scan a page
                </button>
              </li>
            ))}
          </ul>
        )}
        {scanning ? (
          <p class="small-note" role="status">
            Scanning…
          </p>
        ) : null}
        {saved ? (
          <p class="small-note" role="status">
            Saved in Documents as {saved}.
          </p>
        ) : null}
      </section>
    </main>
  );
}
