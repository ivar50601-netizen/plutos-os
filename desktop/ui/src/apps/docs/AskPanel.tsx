// The side panel: ask the assistant to rewrite the selected text, and make a
// new document from a description. Everything the assistant says is shown as
// text. A suggestion carries where it was worked out (on this device or in the
// cloud) and changes nothing until the person presses "Use it"; "Not now"
// throws it away. With no model, the card shows the assistant's plain words.
import { useRef, useState } from "preact/hooks";
import type { Where } from "../../gen/Where";
import { WHERE_TAG } from "@plutos/app/components/Card";

/** The most characters of an instruction or description (the host's limits). */
export const MAX_INSTRUCTION = 1000;
export const MAX_PROMPT = 4000;
export const MAX_SOURCES = 5;

/** The text the suggestion would replace, as it was when the person asked. */
export interface Range {
  from: number;
  to: number;
  text: string;
}

export type AskResult =
  | { kind: "idle" }
  | { kind: "working" }
  | { kind: "suggestion"; text: string; where: Where | null; range: Range }
  | { kind: "refused"; message: string }
  | { kind: "error"; message: string };

export interface Source {
  token: string;
  name: string;
}

export type MakeState =
  | { kind: "idle" }
  | { kind: "working" }
  | { kind: "waiting"; message: string }
  | { kind: "error"; message: string };

interface Props {
  /** The selected text's length in characters (0 when nothing is selected). */
  selected: number;
  result: AskResult;
  make: MakeState;
  sources: Source[];
  onAsk(instruction: string): void;
  onUse(): void;
  onDismiss(): void;
  onPick(): void;
  onUnpick(token: string): void;
  onMake(prompt: string): void;
  onClose(): void;
}

export function AskPanel(p: Props) {
  const [instruction, setInstruction] = useState("");
  const [prompt, setPrompt] = useState("");
  const first = useRef<HTMLTextAreaElement>(null);
  const working = p.result.kind === "working";
  const making = p.make.kind === "working" || p.make.kind === "waiting";

  return (
    <aside class="ask-panel" aria-label="Ask the assistant">
      <div class="ask-head">
        <h2>Assistant</h2>
        <button type="button" class="quiet" onClick={p.onClose}>
          Close
        </button>
      </div>

      <section class="ask-section" aria-labelledby="ask-rewrite">
        <h3 id="ask-rewrite">Change the selected text</h3>
        <p class="hint" data-part="selection">
          {p.selected > 0 ? `${p.selected} ${p.selected === 1 ? "character" : "characters"} selected.` : "Select some text in the document first."}
        </p>
        <label class="field-label" for="ask-instruction">
          What should I change?
        </label>
        <textarea
          id="ask-instruction"
          ref={first}
          rows={3}
          maxLength={MAX_INSTRUCTION}
          placeholder="For example: make this shorter and friendlier"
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

        {p.result.kind === "suggestion" && (
          <div class="suggestion" role="group" aria-label="Suggestion">
            <div class="suggestion-top">
              <span class="hint">Suggestion</span>
              {p.result.where && (
                <span class={`where ${p.result.where}`} data-part="where">
                  {WHERE_TAG[p.result.where]}
                </span>
              )}
            </div>
            <p class="suggestion-text">{p.result.text}</p>
            <div class="suggestion-actions">
              <button type="button" class="primary" onClick={p.onUse}>
                Use it
              </button>
              <button type="button" class="quiet" onClick={p.onDismiss}>
                Not now
              </button>
            </div>
          </div>
        )}
        {p.result.kind === "refused" && (
          <div class="suggestion refusal" role="group" aria-label="The assistant's answer">
            <p class="suggestion-text">{p.result.message}</p>
            <div class="suggestion-actions">
              <button type="button" class="quiet" onClick={p.onDismiss}>
                OK
              </button>
            </div>
          </div>
        )}
        {p.result.kind === "error" && (
          <p class="problem" role="alert">
            {p.result.message}
          </p>
        )}
      </section>

      <section class="ask-section" aria-labelledby="ask-make">
        <h3 id="ask-make">New document from a description</h3>
        <label class="field-label" for="ask-prompt">
          What should it be about?
        </label>
        <textarea
          id="ask-prompt"
          rows={4}
          maxLength={MAX_PROMPT}
          placeholder="For example: a one-page letter asking for a refund"
          value={prompt}
          onInput={(e) => setPrompt((e.target as HTMLTextAreaElement).value)}
        />
        <ul class="sources" aria-label="Files to use">
          {p.sources.map((s) => (
            <li key={s.token}>
              <span class="source-name">{s.name}</span>
              <button type="button" class="quiet" aria-label={`Remove ${s.name}`} onClick={() => p.onUnpick(s.token)}>
                ✕
              </button>
            </li>
          ))}
        </ul>
        <div class="suggestion-actions">
          <button
            type="button"
            class="quiet"
            aria-disabled={p.sources.length >= MAX_SOURCES ? "true" : undefined}
            onClick={() => {
              if (p.sources.length < MAX_SOURCES) p.onPick();
            }}
          >
            Add a file
          </button>
          <button
            type="button"
            class="primary"
            aria-disabled={making || prompt.trim() === "" ? "true" : undefined}
            onClick={() => {
              if (!making && prompt.trim() !== "") p.onMake(prompt.trim());
            }}
          >
            {making ? "Working…" : "Make it"}
          </button>
        </div>
        <p class="hint">Sending files to the cloud asks first, on your dock.</p>
        {p.make.kind === "waiting" && (
          <p class="hint" role="status">
            {p.make.message}
          </p>
        )}
        {p.make.kind === "error" && (
          <p class="problem" role="alert">
            {p.make.message}
          </p>
        )}
      </section>
    </aside>
  );
}
