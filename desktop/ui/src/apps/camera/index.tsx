// Camera (board: "Camera: photo, video, scan, call"). The live picture is drawn by the window
// itself, above this page, so no video passes through here: this page holds only the controls.
// The camera is on only while this window is showing. Everything stays on this device.
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { type AppApi, startApp } from "@plutos/app";
import { CallCheck } from "./CallCheck";
import { Controls } from "./Controls";
import { NO_SCAN, Scan, type ScanCount } from "./Scan";
import "./camera.css";
import { type CamMode, type CamState, MODES, words } from "./types";

function Camera({ app }: { app: AppApi }) {
  const [mode, setMode] = useState<CamMode>("photo");
  const [state, setState] = useState<CamState>({ kind: "ready", text: "" });
  const [on, setOn] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [card, setCard] = useState<string | null>(null);
  // The host holds the scanned pages until Finish or Throw away, whichever mode is shown.
  const [scan, setScan] = useState<ScanCount>(NO_SCAN);

  useEffect(() => {
    app.setTitle("Camera");
  }, [app]);

  // Scanned pages the host still holds when its close button was pressed: the
  // question "Throw away N scanned pages?" is up while this is set.
  const [closing, setClosing] = useState<number | null>(null);
  const askRef = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLElement | null>(null);

  const start = useCallback(() => {
    setCard(null);
    appCall({ call: "camera_start" }).then(
      () => setOn(true),
      (e: unknown) => {
        setOn(false);
        setCard(words(e));
      },
    );
  }, []);

  useEffect(() => {
    start();
    return onHostEvent((e) => {
      const ev = e as { event?: string; data?: CamState & { pages?: unknown } };
      if (ev.event === "close_requested") {
        const n = Number(ev.data?.pages);
        if (Number.isInteger(n) && n > 0) {
          // Where the focus was, before the strip under the question goes inert.
          back.current ??= document.activeElement as HTMLElement | null;
          setClosing(n);
        }
        return;
      }
      if (ev.event !== "camera_state" || !ev.data) return;
      setState(ev.data);
      if (ev.data.kind === "lost" || ev.data.kind === "error") {
        setOn(false);
        setCard(ev.data.text);
      } else if (ev.data.kind === "ready" && ev.data.text) {
        setNotice(ev.data.text);
      }
    });
  }, [start]);

  const pick = (m: CamMode) => {
    if (m === mode) return;
    setMode(m);
    setNotice(null);
    appCall({ call: "camera_mode", args: { mode: m } }).then(
      (r) => {
        const saved = (r as { saved?: string | null } | null)?.saved;
        if (saved) setNotice(`Saved ${saved} in Videos.`);
        if (!on && !card) start();
      },
      (e: unknown) => setCard(words(e)),
    );
  };

  const onKeys = (e: KeyboardEvent) => {
    const at = MODES.findIndex((m) => m.id === mode);
    const to = e.key === "ArrowRight" ? at + 1 : e.key === "ArrowLeft" ? at - 1 : null;
    if (to === null) return;
    e.preventDefault();
    const next = MODES[(to + MODES.length) % MODES.length]?.id ?? mode;
    pick(next);
    document.getElementById(`cam-tab-${next}`)?.focus();
  };

  // The question takes the focus once, on its safe answer; when it goes, the
  // focus goes back where it was.
  const asking = closing !== null;
  useLayoutEffect(() => {
    if (asking) {
      askRef.current?.querySelector<HTMLElement>("button")?.focus();
    } else if (back.current) {
      back.current.focus();
      back.current = null;
    }
  }, [asking]);

  // The window stays: the host hears so, and the next close asks again
  // (without an answer it would take the page for one that cannot answer).
  const kept = () => {
    appCall({ call: "camera_close_kept" }).catch(() => undefined);
  };
  const keepScanning = () => {
    setClosing(null);
    kept();
  };
  const throwAway = () => {
    setClosing(null);
    appCall({ call: "camera_scan_discard" }).then(
      () => appCall({ call: "app_request_close" }),
      (e: unknown) => {
        setNotice(words(e));
        kept();
      },
    );
  };

  const fail = useCallback((text: string) => setNotice(text), []);
  const saved = useCallback((text: string) => setNotice(text), []);

  return (
    <div class="camera">
      {/* One dark strip under the picture, as drawn: the modes, then the
          shutter, then "On this device only". Scan and the call check need
          more room, so their controls take the row under the modes. */}
      <div class="cam-strip" data-mode={mode} inert={asking}>
        <div class="cam-tabs" role="tablist" aria-label="Camera" onKeyDown={onKeys}>
          {MODES.map((m) => (
            <button
              key={m.id}
              id={`cam-tab-${m.id}`}
              type="button"
              role="tab"
              class="cam-key"
              aria-selected={mode === m.id}
              tabIndex={mode === m.id ? 0 : -1}
              onClick={() => pick(m.id)}
            >
              {m.label}
            </button>
          ))}
        </div>
        {card ? (
          <div class="cam-card" role="alert">
            <p dir="auto">{card}</p>
            <button type="button" class="cam-key" onClick={start}>
              Try again
            </button>
          </div>
        ) : (
          <div class="cam-body" role="tabpanel" aria-label={MODES.find((m) => m.id === mode)?.label}>
            {mode === "photo" || mode === "video" ? (
              <Controls mode={mode} state={state} ready={on} onSaved={saved} onError={fail} />
            ) : null}
            {mode === "scan" ? <Scan ready={on} count={scan} onCount={setScan} onSaved={saved} onError={fail} /> : null}
            {mode === "call" ? <CallCheck ready={on} /> : null}
          </div>
        )}
        <span class="cam-device">On this device only</span>
      </div>
      {closing !== null ? (
        <div
          ref={askRef}
          class="cam-ask"
          role="alertdialog"
          aria-modal="true"
          aria-labelledby="cam-ask-title"
          aria-describedby="cam-ask-body"
          // A click on its background leaves the focus here, so Tab and Esc still work.
          tabIndex={-1}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              keepScanning();
            } else if (e.key === "Tab") {
              const keys = Array.from(e.currentTarget.querySelectorAll<HTMLElement>("button"));
              const at = keys.indexOf(document.activeElement as HTMLElement);
              // From the question itself (not a button), either way goes to the safe answer.
              const next = at === -1 ? 0 : e.shiftKey ? (at === 0 ? keys.length - 1 : at - 1) : at === keys.length - 1 ? 0 : at + 1;
              e.preventDefault();
              keys[next]?.focus();
            }
          }}
        >
          <h2 id="cam-ask-title">{closing === 1 ? "Throw away 1 scanned page?" : `Throw away ${closing} scanned pages?`}</h2>
          <p id="cam-ask-body">{closing === 1 ? "It hasn't been saved yet." : "They haven't been saved yet."}</p>
          <div class="cam-row">
            <button type="button" class="cam-key" onClick={keepScanning}>
              Keep scanning
            </button>
            <button type="button" class="cam-key" onClick={throwAway}>
              Throw away and close
            </button>
          </div>
        </div>
      ) : null}
      {notice && !card ? (
        <p class="cam-notice" role="status" inert={asking}>
          <span dir="auto">{notice}</span>
          <button type="button" class="cam-key" onClick={() => setNotice(null)}>
            OK
          </button>
        </p>
      ) : null}
    </div>
  );
}

startApp((app) => <Camera app={app} />, { look: "light" });
