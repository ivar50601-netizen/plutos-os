// "Add a cloud key (optional)": the host's native field (this page has no
// input of its own: the key never enters the page), the three monthly
// limits and Save key. The field is placed on this screen only; the host
// takes it away when the screen goes.
import { useEffect, useRef, useState } from "preact/hooks";
import { call } from "../../../lib/bridge";
import { arrowTarget, inRtl, type StepProps } from "./types";

export const KEY_TITLE = "Add a cloud key (optional)";
const CAPS = [2, 5, 10] as const;
const DEFAULT_CAP = 5;
const SLOT_HEIGHT = 44;

export function Key({ view, run }: StepProps) {
  const slot = useRef<HTMLDivElement>(null);
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const [saving, setSaving] = useState(false);
  const [said, setSaid] = useState<string | null>(null);
  const cap = view.cap_usd ?? DEFAULT_CAP;

  // Where the host's field goes: this box, kept lined up.
  useEffect(() => {
    let placed = "";
    const place = () => {
      const el = slot.current;
      if (!el) return;
      const r = el.getBoundingClientRect();
      if (r.width < 1 || r.height < 1) return;
      const rect = { x: Math.round(r.x), y: Math.round(r.y), width: Math.round(r.width), height: Math.round(r.height) };
      const key = JSON.stringify(rect);
      if (key === placed) return;
      placed = key;
      call({ call: "surface_set_native_slot", args: { slot: "key", rect } }).catch(() => {
        placed = "";
      });
    };
    place();
    window.addEventListener("resize", place);
    const ro = new ResizeObserver(place);
    ro.observe(document.body);
    if (slot.current) ro.observe(slot.current);
    return () => {
      window.removeEventListener("resize", place);
      ro.disconnect();
    };
  }, []);

  const setCap = (i: number, focus: boolean) => {
    const usd = CAPS[i];
    if (usd === undefined) return;
    if (focus) refs.current[i]?.focus();
    if (usd !== cap) run(call({ call: "first_run_set_cap", args: { usd } }));
  };

  const save = () => {
    if (saving) return;
    setSaving(true);
    setSaid(null);
    call({ call: "first_run_save_key" }).then(
      (ok) => {
        setSaving(false);
        if (typeof ok === "string") setSaid(ok);
      },
      (e: unknown) => {
        setSaving(false);
        setSaid(e instanceof Error ? e.message : String(e));
      },
    );
  };

  return (
    <>
      <div class="key-field">
        <div class="key-slot" data-part="key-slot" ref={slot} style={{ height: `${SLOT_HEIGHT}px` }} />
      </div>
      <div class="caps" role="radiogroup" aria-label="Spending limit" data-part="caps">
        {CAPS.map((usd, i) => (
          <button
            key={usd}
            type="button"
            role="radio"
            class="cap"
            data-part="cap"
            ref={(el) => {
              refs.current[i] = el;
            }}
            aria-checked={usd === cap ? "true" : "false"}
            tabIndex={usd === cap ? 0 : -1}
            onClick={() => setCap(i, false)}
            onKeyDown={(e) => {
              const next = arrowTarget(e.key, i, CAPS.length, inRtl(e.currentTarget));
              if (next !== null) {
                e.preventDefault();
                setCap(next, true);
              }
            }}
          >
            {`$${usd} a month`}
          </button>
        ))}
      </div>
      <div class="key-row">
        <button type="button" class="btn" data-part="save-key" aria-disabled={saving ? "true" : undefined} onClick={save}>
          Save key
        </button>
        <p class="say" role="status" aria-live="polite" data-part="key-say">
          {said ?? (view.key_saved ? "A key is saved." : "")}
        </p>
      </div>
    </>
  );
}
