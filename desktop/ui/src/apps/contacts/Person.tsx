// One person: what Contacts knows about them, each with a Copy button.
import { useState } from "preact/hooks";
import type { ContactKind } from "../../gen/apps/ContactKind";
import type { ContactView } from "../../gen/apps/ContactView";
import { Button } from "@plutos/app/components/Button";

export const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/** "Work email", or the label it came with. */
function called(kind: ContactKind, label: string, what: string): string {
  if (kind === "own") return label;
  if (kind === "mobile") return "Mobile";
  return kind === "other" ? what : `${kind === "home" ? "Home" : "Work"} ${what.toLowerCase()}`;
}

/** Puts `text` on the clipboard, through a field, in the press that asked. */
function copy(text: string, button: HTMLElement): boolean {
  const field = document.createElement("textarea");
  field.value = text;
  field.className = "sr";
  document.body.append(field);
  field.select();
  const copied = document.execCommand("copy");
  field.remove();
  button.focus();
  return copied;
}

interface Props {
  view: ContactView;
  error: string | null;
  onEdit(): void;
  onExport(): void;
  onDelete(): void;
}

/** Everything known about somebody, each with a Copy button when `copies`. */
export function Facts({ view, copies }: { view: ContactView; copies?: boolean }) {
  const p = view.person;
  const [copied, setCopied] = useState<string | null>(null);
  const facts = [
    ...p.phones.map((e) => ({ what: called(e.kind, e.label, "Phone"), text: e.value })),
    ...p.emails.map((e) => ({ what: called(e.kind, e.label, "Email"), text: e.value })),
    ...p.addresses.map((a) => ({
      what: called(a.kind, a.label, "Address"),
      text: [a.street, [a.city, a.postcode].filter(Boolean).join(" "), a.region, a.country].filter(Boolean).join("\n"),
    })),
    ...p.links.map((e) => ({ what: called(e.kind, e.label, "Web page"), text: e.value })),
  ];
  const { day, month, year } = p.birthday;
  const work = [p.title, p.company].filter((s) => s !== "" && s !== view.name).join(", ");
  const nick = p.shown === "" ? "" : `${p.first} ${p.last}`.trim();

  return (
    <>
      {nick !== "" && (
        <p class="sub" dir="auto">
          {nick}
        </p>
      )}
      {work !== "" && (
        <p class="sub" dir="auto">
          {work}
        </p>
      )}
      <dl class="facts">
        {facts.map((f, i) => {
          const key = `${i} ${f.text}`;
          return (
            <div key={key}>
              <dt dir="auto">{f.what}</dt>
              <dd>
                <span dir="auto">{f.text}</span>
                {copies && (
                  <Button
                    aria-label={copied === key ? `Copied ${f.text}` : `Copy ${f.text}`}
                    onClick={(e) => setCopied(copy(f.text, e.currentTarget) ? key : null)}
                  >
                    {copied === key ? "Copied" : "Copy"}
                  </Button>
                )}
              </dd>
            </div>
          );
        })}
        {day > 0 && (
          <div>
            <dt>Birthday</dt>
            <dd>
              <span>{[day, MONTHS[month - 1], year].filter(Boolean).join(" ")}</span>
            </dd>
          </div>
        )}
        {p.note !== null && p.note !== "" && (
          <div>
            <dt>Note</dt>
            <dd>
              <span dir="auto">{p.note}</span>
            </dd>
          </div>
        )}
      </dl>
    </>
  );
}

export function Person({ view, error, onEdit, onExport, onDelete }: Props) {
  return (
    <section class="pane" aria-labelledby="person-name">
      <header class="bar">
        <Button id="edit" onClick={onEdit}>
          Edit
        </Button>
        <Button onClick={onExport}>Export…</Button>
        <Button onClick={onDelete}>Delete</Button>
      </header>
      {error !== null && (
        <p class="error" role="alert">
          {error}
        </p>
      )}
      <div class="scroll">
        <h2 id="person-name" tabIndex={-1} dir="auto">
          {view.name}
        </h2>
        <Facts view={view} copies />
      </div>
    </section>
  );
}
