// The downloads list (Task 45d), in the popover over the page. The host sends each download's
// file name only, never where it is. Opening a file is the person's click, and the host never
// opens a file that runs or installs something (it shows its folder instead).
import type { DownloadItem } from "../../gen/apps/DownloadItem";
import type { DownloadOp } from "../../gen/apps/DownloadOp";
import { appCall } from "@plutos/app/appbridge";
import "./tools.css";

const send = (op: DownloadOp) => appCall({ call: "browser_downloads", args: { op } }).catch(() => undefined);

function size(n: number): string {
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)} GB`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)} MB`;
  if (n >= 1e3) return `${Math.round(n / 1e3)} KB`;
  return `${n} bytes`;
}

/** How far a running download is, 0 to 100; null when its size isn't known (no made-up percentage). */
function percent(d: DownloadItem): number | null {
  if (d.state !== "running" || !d.total) return null;
  return Math.min(100, Math.max(0, Math.floor((d.received / d.total) * 100)));
}

function status(d: DownloadItem): string {
  if (d.state === "done") return d.total !== null ? `Done, ${size(d.total)}` : "Done";
  if (d.state === "failed") return "Stopped";
  const p = percent(d);
  if (p !== null) return `Downloading, ${p}%`;
  return `Downloading, ${size(d.received)}`;
}

export function Downloads({ items }: { items: DownloadItem[] }) {
  const finished = items.some((d) => d.state !== "running");
  return (
    <section class="bt-list" aria-label="Downloads">
      <header class="bt-list-head">
        <h1 class="bt-title">Downloads</h1>
        {finished ? (
          <button type="button" class="bt-key" onClick={() => send({ kind: "clear" })}>
            Clear list
          </button>
        ) : null}
      </header>
      {items.length === 0 ? (
        <p class="bt-empty">Nothing downloaded yet.</p>
      ) : (
        <ul class="bt-rows">
          {items.map((d) => (
            <li key={d.id} class="bt-row">
              <div class="bt-row-text">
                <span class="bt-name" dir="auto">
                  {d.name}
                </span>
                <span class="bt-sub" aria-hidden={percent(d) !== null ? "true" : undefined}>
                  {status(d)}
                </span>
                {percent(d) !== null ? (
                  <div
                    class="bt-progress"
                    role="progressbar"
                    aria-label={d.name}
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={percent(d) ?? 0}
                  >
                    <div class="bt-progress-fill" style={{ inlineSize: `${percent(d)}%` }} />
                  </div>
                ) : null}
                {d.note ? <span class="bt-sub">{d.note}</span> : null}
              </div>
              <div class="bt-row-keys">
                {d.state === "done" ? (
                  <button type="button" class="bt-key" aria-label={`Open ${d.name}`} onClick={() => send({ kind: "open", id: d.id })}>
                    Open
                  </button>
                ) : null}
                {d.state === "running" ? (
                  <button type="button" class="bt-key" aria-label={`Cancel ${d.name}`} onClick={() => send({ kind: "cancel", id: d.id })}>
                    Cancel
                  </button>
                ) : (
                  <button type="button" class="bt-key" aria-label={`Show ${d.name} in its folder`} onClick={() => send({ kind: "show", id: d.id })}>
                    Show in folder
                  </button>
                )}
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
