// People who may be the same person, to merge into one.
import { useState } from "preact/hooks";
import type { ContactsSame } from "../../gen/apps/ContactsSame";
import { Button } from "@plutos/app/components/Button";

interface Props {
  groups: ContactsSame[];
  error: string | null;
  onMerge(ids: string[]): void;
  onClose(): void;
}

export function Duplicates({ groups, error, onMerge, onClose }: Props) {
  /** Who was left out. */
  const [out, setOut] = useState<ReadonlySet<string>>(new Set());
  const flip = (id: string) => {
    const next = new Set(out);
    if (!next.delete(id)) next.add(id);
    setOut(next);
  };
  return (
    <section class="pane" aria-labelledby="same-title">
      <header class="bar">
        <h2 id="same-title" tabIndex={-1}>
          Duplicates
        </h2>
        <Button onClick={onClose}>Done</Button>
      </header>
      {error !== null && (
        <p class="error" role="alert">
          {error}
        </p>
      )}
      <div class="scroll">
        <p class="hint">
          {groups.length === 0
            ? "No duplicates. Everyone is here once."
            : "Each group may be one person. Merging keeps every number, address and note, and takes the name, job and birthday from the first person who has one."}
        </p>
        {groups.map((g) => {
          const ids = g.people.filter((p) => !out.has(p.id)).map((p) => p.id);
          return (
            <fieldset key={g.people.map((p) => p.id).join()} class="same">
              <legend>{g.because}</legend>
              {g.people.map((p) => (
                <label key={p.id} class="pick">
                  <input type="checkbox" checked={!out.has(p.id)} onChange={() => flip(p.id)} />
                  <span>
                    <span class="row-title" dir="auto">
                      {p.name}
                    </span>
                    <span class="row-line" dir="auto">
                      {p.line}
                    </span>
                  </span>
                </label>
              ))}
              <Button onClick={(e) => e.detail < 2 && onMerge(ids)}>{ids.length < 2 ? "Merge" : `Merge these ${ids.length} people`}</Button>
            </fieldset>
          );
        })}
      </div>
    </section>
  );
}
