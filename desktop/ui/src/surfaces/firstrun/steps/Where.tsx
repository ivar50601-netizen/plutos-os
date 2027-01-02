// "Where may Pikko's AI run?": two choices, each with the Control centre's
// own explanation. Choosing sends the choice; the host keeps it only once
// the assistant accepts, and the view says which one stands.
import { useRef } from "preact/hooks";
import type { AiPlaces } from "../../../gen/AiPlaces";
import { call } from "../../../lib/bridge";
import { arrowTarget, inRtl, type StepProps } from "./types";

// The board's words (Control.dc.html), the same as the Control centre's.
const NOTE_DEVICE_ONLY =
  "Everything stays on this device and works offline. Making slides and tools is slower and simpler.";
const NOTE_HYBRID = "System jobs stay on this device. Slides, documents and new tools are made in the cloud.";

const CHOICES: { value: AiPlaces; label: string; note: string }[] = [
  { value: "device_only", label: "This device only", note: NOTE_DEVICE_ONLY },
  { value: "device_and_cloud", label: "Device + cloud", note: NOTE_HYBRID },
];

export const WHERE_TITLE = "Where may Plutos's AI run?";

export function Where({ view, run }: StepProps) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const current = CHOICES.findIndex((c) => c.value === view.places);
  const pick = (i: number, focus: boolean) => {
    const c = CHOICES[i];
    if (!c) return;
    if (focus) refs.current[i]?.focus();
    if (c.value !== view.places) run(call({ call: "first_run_set_places", args: { places: c.value } }));
  };
  return (
    <div class="choices" role="radiogroup" aria-label={WHERE_TITLE} data-part="where-choices">
      {CHOICES.map((c, i) => (
        <button
          key={c.value}
          type="button"
          role="radio"
          class="choice"
          data-part="where-choice"
          ref={(el) => {
            refs.current[i] = el;
          }}
          aria-checked={c.value === view.places ? "true" : "false"}
          aria-describedby={`note-${c.value}`}
          tabIndex={c.value === view.places || (current < 0 && i === 0) ? 0 : -1}
          onClick={() => pick(i, false)}
          onKeyDown={(e) => {
            const next = arrowTarget(e.key, i, CHOICES.length, inRtl(e.currentTarget));
            if (next !== null) {
              e.preventDefault();
              pick(next, true);
            }
          }}
        >
          <span class="choice-label">{c.label}</span>
          <span class="choice-note" id={`note-${c.value}`}>
            {c.note}
          </span>
        </button>
      ))}
    </div>
  );
}
