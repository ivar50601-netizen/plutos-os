// Who is in a file, before anybody is added.
import type { ContactsPreview } from "../../gen/apps/ContactsPreview";
import { Button } from "@plutos/app/components/Button";
import { Facts } from "./Person";

interface Props {
  file: ContactsPreview;
  error: string | null;
  onAdd(): void;
  onCancel(): void;
}

export function Preview({ file, error, onAdd, onCancel }: Props) {
  const { one, people } = file;
  const warning = (name: string) => (
    <p class="known" dir="auto">
      You already have somebody called {name}, with other details. Add makes a second one.
    </p>
  );
  return (
    <section class="pane" aria-labelledby="file-title">
      <header class="bar">
        <h2 id="file-title" tabIndex={-1} dir="auto">
          {one ? `Add ${one.name}?` : `Add ${file.adds} people?`}
        </h2>
        <Button onClick={onCancel}>Cancel</Button>
        <Button primary onClick={onAdd}>
          Add
        </Button>
      </header>
      <p class="hint" dir="auto">
        {`From ${file.from}. Nothing is added until you press Add. ${file.message}`.trim()}
      </p>
      {error !== null && (
        <p class="error" role="alert">
          {error}
        </p>
      )}
      <div class="scroll">
        {one ? (
          <>
            {people[0]?.known && warning(one.name)}
            <Facts view={one} />
          </>
        ) : (
          <ul class="found" aria-label="People in the file">
            {people.map((p, i) => (
              <li key={i}>
                <span class="row-title" dir="auto">
                  {p.name}
                </span>
                <span class="row-line" dir="auto">
                  {p.line}
                </span>
                {p.known && warning(p.name)}
              </li>
            ))}
            {file.more > 0 && <li>And {file.more} more</li>}
          </ul>
        )}
      </div>
    </section>
  );
}
