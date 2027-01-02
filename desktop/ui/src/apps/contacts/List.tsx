// The people found, by name. One tab stop: the arrow keys go from one to the next.
import { useEffect, useRef, useState } from "preact/hooks";
import type { ContactRow } from "../../gen/apps/ContactRow";

interface Props {
  people: ContactRow[];
  /** Who is shown beside the list. */
  shown: string | null;
  onOpen(id: string): void;
}

export function List({ people, shown, onOpen }: Props) {
  const list = useRef<HTMLUListElement>(null);
  const [at, setAt] = useState<string | null>(null);
  const has = (id: string | null) => people.some((p) => p.id === id);
  const stop = has(at) ? at : has(shown) ? shown : people[0]?.id;

  useEffect(() => {
    list.current?.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" });
  }, [people, shown]);

  const onKeyDown = (e: KeyboardEvent) => {
    const rows = [...(list.current?.querySelectorAll("button") ?? [])];
    const i = rows.indexOf(document.activeElement as HTMLButtonElement);
    const keys: Record<string, number> = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: rows.length - 1 };
    const to = keys[e.key];
    if (to === undefined) return;
    e.preventDefault();
    rows[to]?.focus();
  };

  return (
    <ul ref={list} class="list" aria-label="People" onKeyDown={onKeyDown}>
      {people.map((p) => (
        <li key={p.id}>
          <button
            type="button"
            class="row"
            tabIndex={p.id === stop ? 0 : -1}
            aria-current={p.id === shown ? "true" : undefined}
            onFocus={() => setAt(p.id)}
            onClick={() => onOpen(p.id)}
          >
            <span class="row-title" dir="auto">
              {p.name}
            </span>
            <span class="row-line" dir="auto">
              {p.line}
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}
