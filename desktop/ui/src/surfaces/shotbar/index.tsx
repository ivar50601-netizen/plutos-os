// The screenshot bar (board: Screenshot bar, design 9.2.13), a panel opened by
// Shift+Print: a small bar at the bottom centre over the screen with Area,
// Window, Screen, Record and Close. Esc closes it (the host sees Esc first and
// closes it from anywhere, in Area mode too: that is Esc cancelling).
// - Area: the page covers the screen with a dim overlay and the user drags a
//   rectangle; letting go sends it (`capture_rect`, in the screen's own pixels)
//   and the shell crops its picture of the screen. A drag too small to be on
//   purpose, a cancelled one or one the host refuses goes back to the bar, with
//   the focus on Area. Screen is the keyboard's way to a picture.
// - Window: drawn only when the host says it can (`window`: window geometry
//   known). A window that is partly hidden is refused by the host with
//   "Bring the window to the front first.", shown here.
// - Screen: Print's picture. Record: the shell records the screen; while it
//   does, the button is "Stop recording".
// - Left and Right move between the buttons. The bar is closed by the host
//   before any picture is taken, so it is never in one.
import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import { startMotion } from "../../lib/motion";
import "./shotbar.css";
import { call, on } from "../../lib/bridge";
import type { CaptureMode } from "../../gen/CaptureMode";
import { Button } from "@plutos/app/components/Button";

/** A drag shorter than this (in pixels, either way) is a click, not a choice. */
export const MIN_DRAG = 4;

export interface DragRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The rectangle between two points, whichever way it was dragged. */
export function rectBetween(a: { x: number; y: number }, b: { x: number; y: number }): DragRect {
  return {
    x: Math.round(Math.min(a.x, b.x)),
    y: Math.round(Math.min(a.y, b.y)),
    width: Math.round(Math.abs(a.x - b.x)),
    height: Math.round(Math.abs(a.y - b.y)),
  };
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

type Point = { x: number; y: number };

function ShotBar() {
  const [recording, setRecording] = useState(false);
  const [window_, setWindow] = useState(false);
  const [area, setArea] = useState(false);
  const [drag, setDrag] = useState<{ from: Point; to: Point } | null>(null);
  const [note, setNote] = useState("");
  const first = useRef<HTMLButtonElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  // Set when Area mode ends without a picture: Area takes the focus back once
  // the bar is drawn again, so Left and Right work at once.
  const back = useRef(false);

  useEffect(() => {
    if (!area && back.current) {
      back.current = false;
      first.current?.focus();
    }
  }, [area]);

  const backToBar = () => {
    back.current = true;
    setArea(false);
  };

  useEffect(() => {
    const off = on("shot_bar", (d) => {
      setRecording(d.recording);
      setWindow(d.window);
    });
    call({ call: "surface_ready" }).catch(() => undefined);
    first.current?.focus();
    return off;
  }, []);

  const start = async (mode: CaptureMode) => {
    setNote("");
    try {
      await call({ call: "capture_start", args: { mode } });
      if (mode === "area") setArea(true);
    } catch (e) {
      setNote(message(e));
    }
  };

  const close = () => {
    call({ call: "surface_close" }).catch(() => undefined);
  };

  const stop = async () => {
    try {
      await call({ call: "capture_stop_recording" });
    } catch (e) {
      setNote(message(e));
    }
  };

  const moveFocus = (e: KeyboardEvent) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    const all = Array.from(bar.current?.querySelectorAll<HTMLButtonElement>("button") ?? []);
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0 || all.length === 0) return;
    const next = (i + (e.key === "ArrowRight" ? 1 : all.length - 1)) % all.length;
    all[next]?.focus();
    e.preventDefault();
  };

  const point = (e: PointerEvent): Point => ({ x: e.clientX, y: e.clientY });

  const finish = async (e: PointerEvent) => {
    if (!drag) return;
    const r = rectBetween(drag.from, point(e));
    setDrag(null);
    if (r.width < MIN_DRAG || r.height < MIN_DRAG) {
      backToBar();
      return;
    }
    try {
      await call({ call: "capture_rect", args: r });
    } catch (err) {
      backToBar();
      setNote(message(err));
    }
  };

  if (area) {
    const r = drag ? rectBetween(drag.from, drag.to) : null;
    return (
      <div
        class="area"
        role="application"
        aria-label="Drag across the part of the screen to keep. Press Escape to cancel."
        onPointerDown={(e) => {
          (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
          setDrag({ from: point(e), to: point(e) });
        }}
        onPointerMove={(e) => drag && setDrag({ from: drag.from, to: point(e) })}
        onPointerUp={finish}
        onPointerCancel={() => {
          setDrag(null);
          backToBar();
        }}
      >
        {r ? (
          <div class="pick" style={{ left: `${r.x}px`, top: `${r.y}px`, width: `${r.width}px`, height: `${r.height}px` }}>
            <span class="size" aria-hidden="true">
              {r.width} × {r.height}
            </span>
          </div>
        ) : (
          <p class="hint">Drag across the part of the screen to keep. Esc cancels.</p>
        )}
      </div>
    );
  }

  return (
    <div class="backdrop" onClick={(e) => e.target === e.currentTarget && close()}>
      <div class="bar" role="toolbar" aria-label="Screenshot bar" ref={bar} onKeyDown={moveFocus}>
        <Button btnRef={first} onClick={() => void start("area")}>
          Area
        </Button>
        {window_ && <Button onClick={() => void start("window")}>Window</Button>}
        <Button onClick={() => void start("screen")}>Screen</Button>
        {recording ? (
          <Button class="rec" primary onClick={() => void stop()}>
            Stop recording
          </Button>
        ) : (
          <Button onClick={() => void start("record")}>Record</Button>
        )}
        <Button onClick={close}>Close</Button>
        <p class="note" role="status">
          {note}
        </p>
      </div>
    </div>
  );
}

// Opens and closes with the host: see lib/motion.ts.
startMotion();
const root = document.getElementById("root");
if (root) {
  render(<ShotBar />, root);
}
