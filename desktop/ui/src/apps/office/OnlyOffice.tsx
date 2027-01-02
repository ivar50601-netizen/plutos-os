// "Edit in OnlyOffice": the hand-off Docs, Sheets and Slides share, an item
// under More and the question it asks under the bar.
//
// The page names a step (check, open, install) and nothing else; the host
// module picks the file, the programs and their arguments. The item is not
// there at all where OnlyOffice isn't offered (not an x86_64 computer). A
// click first says what will happen ("This opens a copy"); only then is the
// document saved and a copy opened. If OnlyOffice isn't installed, the host
// says so and the page asks; Install only opens the App store on OnlyOffice's
// page, where the normal install and its dock approval run. Everything the
// host says is shown as text.
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import type { HandoffStep } from "../../gen/apps/HandoffStep";
import { type BarItem, focusBar, focusOnce } from "./EditorBar";

export const OPENS_A_COPY =
  "This opens a copy in OnlyOffice. Changes you make there are not saved back to your document.";
export const INSTALL_QUESTION = "Heavy editing uses OnlyOffice. It's about 400 MB. Install it?";

interface Props {
  /** Runs one hand-off step on the host (`<app>_edit_in_only_office`). */
  run(step: HandoffStep): Promise<unknown>;
  /** Saves first when needed; false means the person cancelled or it failed. */
  beforeOpen(): Promise<boolean>;
  disabled?: boolean;
  /** Says something in the app's own notice line. */
  onNotice(text: string, bad: boolean): void;
  /** Turns a host error into words. */
  words(e: unknown): string;
}

type Stage = "idle" | "confirm" | "install";

/** The question in the row under the bar; the keyboard is on its first answer. */
function Question(p: { label: string; text: string; yes: string; no: string; onYes(): void; onNo(): void }) {
  return (
    <div
      class="edstrip"
      role="group"
      aria-label={p.label}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          p.onNo();
        }
      }}
    >
      <span class="edstrip-text">{p.text}</span>
      <button type="button" ref={focusOnce} onClick={p.onYes}>
        {p.yes}
      </button>
      <button type="button" onClick={p.onNo}>
        {p.no}
      </button>
    </div>
  );
}

/** The item for More (none where OnlyOffice isn't offered), and the question when there is one. */
export function useOnlyOffice(p: Props): { items: BarItem[]; question: ComponentChildren } {
  const [available, setAvailable] = useState(false);
  const [stage, setStage] = useState<Stage>("idle");
  const [question, setQuestion] = useState(INSTALL_QUESTION);

  useEffect(() => {
    let live = true;
    p.run("check")
      .then((r) => {
        if (live) setAvailable((r as { available?: boolean }).available === true);
      })
      .catch(() => {
        if (live) setAvailable(false);
      });
    return () => {
      live = false;
    };
  }, []);

  const open = async () => {
    setStage("idle");
    try {
      if (!(await p.beforeOpen())) return;
      const r = (await p.run("open")) as { state?: string; text?: string };
      if (r.state === "not_installed") {
        setQuestion(typeof r.text === "string" && r.text ? r.text : INSTALL_QUESTION);
        setStage("install");
      } else {
        p.onNotice("Opened a copy in OnlyOffice.", false);
      }
    } catch (e) {
      p.onNotice(p.words(e), true);
    }
  };

  const install = async () => {
    setStage("idle");
    try {
      await p.run("install");
      p.onNotice("The App store is open on OnlyOffice. Install it there.", false);
    } catch (e) {
      p.onNotice(p.words(e), true);
    }
  };

  const no = () => {
    setStage("idle");
    focusBar();
  };
  return {
    items: available && !p.disabled ? [{ label: "Edit in OnlyOffice", run: () => setStage("confirm") }] : [],
    question:
      stage === "confirm" ? (
        <Question key="copy" label="Edit in OnlyOffice" text={OPENS_A_COPY} yes="Open a copy" no="Cancel" onYes={() => void open()} onNo={no} />
      ) : stage === "install" ? (
        <Question key="install" label="Install OnlyOffice" text={question} yes="Install" no="Not now" onYes={() => void install()} onNo={no} />
      ) : null,
  };
}
