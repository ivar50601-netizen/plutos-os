// The system monitor: what each app uses now (processor, memory, disk), busiest
// first, with the parts that run without a window grouped as "Background",
// and the computer's totals over the last five minutes.
//
// The page asks `monitor_view` every 2 seconds while it is shown; the host
// reads the numbers and works out the rates. Nothing is quit from here: "Force
// quit an app…" opens the menu bar's dialog, which asks first.
import { useEffect, useState } from "preact/hooks";
import type { MonitorApp } from "../../gen/apps/MonitorApp";
import type { MonitorPoint } from "../../gen/apps/MonitorPoint";
import type { MonitorViewReply } from "../../gen/apps/MonitorViewReply";
import { appCall } from "../../lib/appbridge";
import { AppIcon, appIconKey } from "../../lib/components/AppIcon";
import { startApp } from "../_shell";
import "./monitor.css";

export const EVERY_MS = 2000;

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** "0%", "4.2%", "37%". */
export function percent(p: number): string {
  if (!Number.isFinite(p) || p < 0.05) return "0%";
  return p < 10 ? `${p.toFixed(1)}%` : `${Math.round(Math.min(p, 100))}%`;
}

/** "640 KB", "312 MB", "1.4 GB". */
export function size(bytes: number): string {
  const units = ["KB", "MB", "GB", "TB"];
  let v = Math.max(0, bytes) / 1024;
  let i = 0;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  const n = v < 10 && i > 0 ? v.toFixed(1).replace(/\.0$/, "") : String(Math.round(v));
  return `${n} ${units[i]}`;
}

/** "0 KB/s", "1.2 MB/s". */
export function rate(bytes: number): string {
  return `${size(bytes)}/s`;
}

/** A small line of the last minutes, `values` from 0 to `max`. */
function Line({ values, max }: { values: number[]; max: number }) {
  const w = 200;
  const h = 40;
  const n = Math.max(values.length - 1, 1);
  const pts = values.map((v, i) => `${((i / n) * w).toFixed(1)},${(h - (Math.min(v, max) / max) * h).toFixed(1)}`);
  return (
    <svg class="line" viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" aria-hidden="true">
      {pts.length > 1 ? <polyline points={pts.join(" ")} /> : null}
    </svg>
  );
}

/** What the line shows, in words, for a screen reader. */
export function summary(values: number[], say: (v: number) => string): string {
  if (values.length < 2) return "Not enough readings yet.";
  return `Over the last few minutes: lowest ${say(Math.min(...values))}, highest ${say(Math.max(...values))}.`;
}

function Totals({ view }: { view: MonitorViewReply }) {
  const cpu = view.history.map((p: MonitorPoint) => p.cpu);
  const mem = view.history.map((p: MonitorPoint) => p.memory);
  const total = Math.max(view.memory_total, 1);
  return (
    <section class="totals" aria-label="This computer">
      <div class="total">
        <h2>Processor</h2>
        <p class="big">{percent(view.now.cpu)}</p>
        <Line values={cpu} max={100} />
        <p class="sr">{summary(cpu, percent)}</p>
      </div>
      <div class="total">
        <h2>Memory</h2>
        <p class="big">
          {size(view.now.memory)} <span class="of">of {size(view.memory_total)}</span>
        </p>
        <Line values={mem} max={total} />
        <p class="sr">{summary(mem, size)}</p>
      </div>
    </section>
  );
}

function Row({ app }: { app: MonitorApp }) {
  const background = app.id === null;
  return (
    <tr data-app={app.id ?? "background"} class={background ? "background" : undefined}>
      <th scope="row">
        <span class="name">
          {background ? (
            <span class="icon bg" aria-hidden="true" />
          ) : (
            <AppIcon class="icon" name={app.name} icon={appIconKey(app.id, app.name)} />
          )}
          <span dir="auto">{app.name}</span>
        </span>
        {background ? <span class="note">Parts of the system that run without a window</span> : null}
      </th>
      <td>{percent(app.cpu)}</td>
      <td>{size(app.memory)}</td>
      <td>{rate(app.disk)}</td>
    </tr>
  );
}

function Monitor() {
  const [view, setView] = useState<MonitorViewReply | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [quitError, setQuitError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    let timer: number | undefined;
    const ask = (): void => {
      appCall({ call: "monitor_view" }).then(
        (r) => {
          if (!live) return;
          setView(r as MonitorViewReply);
          setError(null);
        },
        (e: unknown) => live && setError(words(e)),
      );
    };
    const run = (): void => {
      window.clearInterval(timer);
      timer = undefined;
      if (document.hidden) return;
      ask();
      timer = window.setInterval(ask, EVERY_MS);
    };
    run();
    document.addEventListener("visibilitychange", run);
    return () => {
      live = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", run);
    };
  }, []);

  const forceQuit = (): void => {
    setQuitError(null);
    appCall({ call: "monitor_force_quit" }).catch((e: unknown) => setQuitError(words(e)));
  };

  return (
    <main class="monitor">
      {error !== null ? (
        <p class="error" role="alert">
          {error}
        </p>
      ) : null}
      {view === null ? (
        error === null ? (
          <p class="waiting" role="status">
            Looking…
          </p>
        ) : null
      ) : (
        <>
          <Totals view={view} />
          <section class="apps" aria-labelledby="apps-title">
            <div class="apps-head">
              <h2 id="apps-title">Apps</h2>
              <button type="button" class="quit" onClick={forceQuit}>
                Force quit an app…
              </button>
            </div>
            {quitError !== null ? (
              <p class="error" role="alert">
                {quitError}
              </p>
            ) : null}
            <table>
              <thead>
                <tr>
                  <th scope="col">App</th>
                  <th scope="col">Processor</th>
                  <th scope="col">Memory</th>
                  <th scope="col">Disk</th>
                </tr>
              </thead>
              <tbody>
                {view.apps.map((a) => (
                  <Row key={a.id} app={a} />
                ))}
                <Row app={view.background} />
              </tbody>
            </table>
            {view.apps.length === 0 ? <p class="note">No apps are open.</p> : null}
          </section>
        </>
      )}
    </main>
  );
}

startApp(() => <Monitor />, { look: "light" });
