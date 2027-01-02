// Scan a document: grab each page (the host looks for the page's corners), then finish into one
// PDF in Documents. The pictures stay in memory until the PDF is saved; nothing is sent anywhere.
import { useState } from "preact/hooks";
import type { ScanEnhance } from "../../gen/apps/ScanEnhance";
import { appCall } from "@plutos/app/appbridge";
import { words } from "./types";

/** How far a scan has got: the pages the host holds, and whether the last one was found.
 * The Camera page keeps it, so it is still right after another mode and back. */
export interface ScanCount {
  pages: number;
  found: boolean | null;
}

export const NO_SCAN: ScanCount = { pages: 0, found: null };

interface Props {
  ready: boolean;
  count: ScanCount;
  onCount(c: ScanCount): void;
  onSaved(text: string): void;
  onError(text: string): void;
}

const LOOKS: { id: ScanEnhance; label: string }[] = [
  { id: "colour", label: "Colour" },
  { id: "grey", label: "Grey" },
  { id: "bw", label: "Black and white" },
];

export function Scan({ ready, count, onCount, onSaved, onError }: Props) {
  const { pages, found } = count;
  const [look, setLook] = useState<ScanEnhance>("colour");
  const [busy, setBusy] = useState(false);

  const add = () => {
    if (busy || !ready) return;
    setBusy(true);
    appCall({ call: "camera_scan_add" }).then(
      (r) => {
        setBusy(false);
        const reply = r as { found: boolean; pages: number };
        onCount({ pages: reply.pages, found: reply.found });
      },
      (e: unknown) => {
        setBusy(false);
        onError(words(e));
      },
    );
  };

  const finish = () => {
    // One press saves once: the buttons stay off until the host has answered.
    if (busy || pages === 0) return;
    setBusy(true);
    appCall({ call: "camera_scan_finish", args: { mode: look } }).then(
      (r) => {
        setBusy(false);
        onCount(NO_SCAN);
        onSaved(`Saved ${(r as { file: string }).file} in Documents.`);
      },
      (e: unknown) => {
        setBusy(false);
        onError(words(e));
      },
    );
  };

  const discard = () => {
    if (busy) return;
    appCall({ call: "camera_scan_discard" }).then(
      () => onCount(NO_SCAN),
      (e: unknown) => onError(words(e)),
    );
  };

  return (
    <div class="cam-scan">
      <div class="cam-row">
        <button type="button" class="cam-shutter" onClick={add} disabled={!ready || busy}>
          {pages === 0 ? "Scan page" : "Add another page"}
        </button>
        <button type="button" class="cam-key" onClick={finish} disabled={busy || pages === 0}>
          Finish ({pages})
        </button>
        <button type="button" class="cam-key" onClick={discard} disabled={busy || pages === 0}>
          Throw away
        </button>
        <label class="cam-look">
          <span>Look</span>
          <select value={look} onChange={(e) => setLook(e.currentTarget.value as ScanEnhance)} disabled={busy}>
            {LOOKS.map((l) => (
              <option key={l.id} value={l.id}>
                {l.label}
              </option>
            ))}
          </select>
        </label>
      </div>
      <p class="cam-hint" role="status">
        {found === true
          ? `Page found. ${pages} ${pages === 1 ? "page" : "pages"} so far.`
          : found === false
            ? "No page found. Lay it flat on a darker surface, with all four corners showing."
            : "Hold the page in view, then press Scan page."}
      </p>
    </div>
  );
}
