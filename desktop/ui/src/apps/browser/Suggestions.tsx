// What the address bar suggests while a person types (Task 45c). Every line
// comes from the host's browser_suggest, which reads this computer's history
// and bookmarks only: nothing is sent anywhere while typing.
import { useEffect, useRef, useState } from "preact/hooks";
import type { Suggestion } from "../../gen/apps/Suggestion";
import { appCall } from "@plutos/app/appbridge";

export const SUGGESTIONS_ID = "browser-suggestions";
export const optionId = (i: number, list: string = SUGGESTIONS_ID) => `${list}-${i}`;

/** Asks the host for suggestions as `text` changes; a late answer to older
 * text is dropped. Empty text has none. */
export function useSuggestions(text: string | null): Suggestion[] {
  const [items, setItems] = useState<Suggestion[]>([]);
  const asked = useRef(0);
  useEffect(() => {
    const n = ++asked.current;
    if (text === null || !text.trim()) {
      setItems([]);
      return;
    }
    appCall({ call: "browser_suggest", args: { text } }).then(
      (r) => {
        if (n === asked.current) setItems(Array.isArray(r) ? (r as Suggestion[]) : []);
      },
      () => {
        if (n === asked.current) setItems([]);
      },
    );
  }, [text]);
  return items;
}

/** What the address bar sends to open a suggestion: the page's address, or
 * the words after "?" so they are always searched for. */
export function inputOf(s: Suggestion): string {
  return s.kind === "open" ? s.url : `? ${s.words}`;
}

function shortUrl(url: string): string {
  return url.replace(/^https?:\/\//, "").replace(/\/$/, "");
}

export function Suggestions({
  id = SUGGESTIONS_ID,
  items,
  active,
  onPick,
}: {
  /** The list's id: the address bar's, or the new tab page's. */
  id?: string;
  items: Suggestion[];
  active: number;
  onPick: (s: Suggestion) => void;
}) {
  if (items.length === 0) return null;
  return (
    <ul class="browser-suggestions" id={id} role="listbox" aria-label="Suggestions">
      {items.map((s, i) => (
        <li
          key={`${s.kind}:${s.kind === "open" ? s.url : s.words}`}
          id={optionId(i, id)}
          role="option"
          class={`browser-suggestion ${s.kind}`}
          aria-selected={i === active}
          // Keep the focus in the address bar.
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onPick(s)}
        >
          {s.kind === "search" ? (
            <span class="browser-suggestion-title">Search for “{s.words}”</span>
          ) : (
            <>
              <span class="browser-suggestion-title">{s.title || shortUrl(s.url)}</span>
              <span class="browser-suggestion-url">{shortUrl(s.url)}</span>
            </>
          )}
        </li>
      ))}
    </ul>
  );
}
