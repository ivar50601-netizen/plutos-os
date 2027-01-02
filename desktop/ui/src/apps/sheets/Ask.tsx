// The assistant's panel for Sheets. The assistant's suggestion is a list of
// cell edits, already checked by the module; they are shown as a diff (what
// the cell holds now, what it would hold) with where they were worked out,
// and nothing changes until "Apply". With no model, the card shows the
// assistant's plain refusal. Everything is shown as text.
import { useState } from "preact/hooks";
import type { Where } from "../../gen/Where";
import { WHERE_TAG } from "@plutos/app/components/Card";
import { cellRef, type Edit } from "./types";

export const MAX_INSTRUCTION = 1000;

export type AskResult =
  | { kind: "idle" }
  | { kind: "working" }
  | { kind: "suggestion"; edits: Edit[]; where: Where | null; dropped: number; truncated: boolean }
  | { kind: "refused"; message: string }
  | { kind: "error"; message: string };

interface Props {
  result: AskResult;
  onAsk(instruction: string): void;
  onApply(): void;
  onDismiss(): void;
  onClose(): void;
}

export function AskPanel(p: Props) {
  const [instruction, setInstruction] = useState("");
  const working = p.result.kind === "working";
  const r = p.result;
  return (
    <aside class="side-panel" aria-label="Ask the assistant">
      <div class="side-head">
        <h2>Assistant</h2>
        <button type="button" class="quiet" onClick={p.onClose}>
          Close
        </button>
      </div>
      <section class="side-section">
        <label class="field-label" for="ask-instruction">
          What should I change in this sheet?
        </label>
        <textarea
          id="ask-instruction"
          rows={3}
          maxLength={MAX_INSTRUCTION}
          placeholder="For example: add a total column"
          value={instruction}
          onInput={(e) => setInstruction((e.target as HTMLTextAreaElement).value)}
        />
        <button
          type="button"
          class="primary"
          aria-disabled={working || instruction.trim() === "" ? "true" : undefined}
          onClick={() => {
            if (!working && instruction.trim() !== "") p.onAsk(instruction.trim());
          }}
        >
          {working ? "Working…" : "Ask"}
        </button>
        <p class="hint">The sheet's cells are sent to the assistant only when you press Ask.</p>

        {r.kind === "suggestion" && (
          <div class="suggestion" role="group" aria-label="Suggested changes">
            <div class="suggestion-top">
              <span class="hint">{r.edits.length === 1 ? "1 change" : `${r.edits.length} changes`}</span>
              {r.where && (
                <span class={`where ${r.where}`} data-part="where">
                  {WHERE_TAG[r.where]}
                </span>
              )}
            </div>
            <ul class="diff" aria-label="Changes">
              {r.edits.map((e) => (
                <li key={`${e.row},${e.col}`}>
                  <span class="at">{cellRef(e.row, e.col)}</span>
                  <del>{e.before === "" ? "(empty)" : e.before}</del>
                  <ins>{e.input === "" ? "(empty)" : e.input}</ins>
                </li>
              ))}
            </ul>
            {r.dropped > 0 && <p class="hint">{r.dropped === 1 ? "1 suggested change couldn't be used and was left out." : `${r.dropped} suggested changes couldn't be used and were left out.`}</p>}
            {r.truncated && <p class="hint">Only the first part of a large sheet was sent.</p>}
            <div class="suggestion-actions">
              <button type="button" class="primary" onClick={p.onApply}>
                Apply
              </button>
              <button type="button" class="quiet" onClick={p.onDismiss}>
                Not now
              </button>
            </div>
          </div>
        )}
        {r.kind === "refused" && (
          <div class="suggestion refusal" role="group" aria-label="The assistant's answer">
            <p class="suggestion-text">{r.message}</p>
            <div class="suggestion-actions">
              <button type="button" class="quiet" onClick={p.onDismiss}>
                OK
              </button>
            </div>
          </div>
        )}
        {r.kind === "error" && (
          <p class="problem" role="alert">
            {r.message}
          </p>
        )}
      </section>
    </aside>
  );
}
