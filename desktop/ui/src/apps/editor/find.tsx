import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { EditorFound } from "../../gen/apps/EditorFound";
import type { EditorReplaced } from "../../gen/apps/EditorReplaced";
import { appCall } from "@plutos/app/appbridge";
import type { Surface } from "./surface";
import type { Sync } from "./sync";

/** How long after a change to the text it is searched again. */
const AGAIN_MS = 250;
/** The host takes no more (MAX_EDITOR_FIND_CHARS in app-bridge). */
const MAX_FIND = 1_000;

export interface Query {
  needle: string;
  with: string;
  match_case: boolean;
  whole_word: boolean;
}

/** What the editor asks of an open find bar. */
export interface Finder {
  step(by: 1 | -1): void;
  changed(): void;
  focus(): void;
}

interface Props {
  surface: Surface;
  sync: Sync;
  replacing: boolean;
  /** The last search, for the next time the bar opens. */
  last: { current: Query };
  finder: { current: Finder | null };
  onReplacing(on: boolean): void;
  onReplaced(): void;
  onClose(): void;
}

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));
const matches = (n: number): string => (n === 1 ? "1 match" : `${n.toLocaleString("en")} matches`);

export function FindBar({ surface, sync, replacing, last, finder, onReplacing, onReplaced, onClose }: Props) {
  const [q, setQ] = useState<Query>(() => {
    const chosen = surface.slice(...surface.ends());
    return chosen === "" || chosen.includes("\n") || chosen.length > 200 ? last.current : { ...last.current, needle: chosen };
  });
  const [count, setCount] = useState<number | null>(null);
  const [said, setSaid] = useState("");
  const box = useRef<HTMLInputElement>(null);
  const start = useRef(surface.ends()[0]);
  const asked = useRef(0);
  const timer = useRef(0);
  last.current = q;

  const search = async (go: boolean): Promise<void> => {
    const n = ++asked.current;
    if (q.needle === "") {
      surface.setFound([]);
      setCount(null);
      return;
    }
    try {
      await sync.idle();
      const { rev } = surface;
      if (n !== asked.current) return;
      const { needle, match_case, whole_word } = q;
      const r = (await appCall({ call: "editor_find", args: { needle, match_case, whole_word } })) as EditorFound;
      if (n !== asked.current) return;
      if (rev !== surface.rev) {
        void search(go);
        return;
      }
      surface.setFound(r.at);
      setCount(r.count);
      if (!go) return;
      if (r.count > 0) {
        surface.select(start.current);
        surface.step(1);
      }
      setSaid("");
    } catch (e) {
      setSaid(words(e));
    }
  };

  const step = (by: 1 | -1): void => {
    surface.step(by);
    start.current = surface.ends()[0];
    setSaid("");
  };

  const replace = (): void => {
    if (surface.match() >= 0) surface.edit(...surface.ends(), q.with);
    step(1);
  };

  const replaceAll = async (): Promise<void> => {
    if (q.needle === "") return;
    try {
      await sync.idle();
      const { rev } = surface;
      const r = (await appCall({ call: "editor_replace_all", args: q })) as EditorReplaced;
      if (rev !== surface.rev) {
        sync.anew();
        setSaid("The text changed, so nothing was replaced. Try again.");
        return;
      }
      if (r.count > 0) {
        surface.swap(r.text);
        sync.reset(r.text.length);
        onReplaced();
      }
      await search(false);
      setSaid(r.count === 0 ? "No matches" : `Replaced ${matches(r.count)}`);
    } catch (e) {
      setSaid(words(e));
    }
  };

  useEffect(() => void search(true), [q.needle, q.match_case, q.whole_word]);
  useLayoutEffect(() => {
    box.current?.focus();
    box.current?.select();
    return () => {
      asked.current = -1;
      window.clearTimeout(timer.current);
      surface.setFound([]);
    };
  }, []);

  const bar: Finder = {
    step,
    changed() {
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => void now.current.search(false), AGAIN_MS);
    },
    focus() {
      box.current?.focus();
      box.current?.select();
    },
  };
  const now = useRef({ search });
  now.current = { search };
  finder.current = bar;
  useEffect(() => () => void (finder.current = null), []);

  const at = surface.match();
  const status = said !== "" ? said : count === null ? "" : count === 0 ? "No matches" : at < 0 ? matches(count) : `${(at + 1).toLocaleString("en")} of ${count.toLocaleString("en")}`;

  const option = (key: "match_case" | "whole_word", label: string, keys: string) => (
    <button
      type="button"
      class="quiet"
      aria-pressed={q[key]}
      aria-keyshortcuts={keys}
      title={`${label} (${keys})`}
      onClick={() => setQ({ ...q, [key]: !q[key] })}
    >
      {label}
    </button>
  );

  return (
    <form
      class="find"
      role="search"
      onSubmit={(e) => {
        e.preventDefault();
        step(1);
      }}
      onKeyDown={(e) => {
        if (e.isComposing) return;
        if (e.key === "Escape") {
          e.preventDefault();
          onClose();
        }
        const key = e.altKey && !e.ctrlKey ? e.key.toLowerCase() : "";
        if (key === "c" || key === "w") {
          e.preventDefault();
          const name = key === "c" ? "match_case" : "whole_word";
          setQ({ ...q, [name]: !q[name] });
        }
      }}
    >
      <div class="find-row">
        <input
          ref={box}
          type="text"
          aria-label="Find"
          placeholder="Find"
          autocomplete="off"
          spellcheck={false}
          maxLength={MAX_FIND}
          value={q.needle}
          onInput={(e) => setQ({ ...q, needle: e.currentTarget.value })}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || !e.shiftKey || e.isComposing) return;
            e.preventDefault();
            step(-1);
          }}
        />
        <span class="count" role="status">
          {status}
        </span>
        {option("match_case", "Match case", "Alt+C")}
        {option("whole_word", "Whole word", "Alt+W")}
        <button type="button" class="key" aria-label="Previous match" onClick={() => step(-1)}>
          Previous
        </button>
        <button type="submit" class="key" aria-label="Next match">
          Next
        </button>
        <button type="button" class="quiet" aria-expanded={replacing} onClick={() => onReplacing(!replacing)}>
          Replace
        </button>
        <button type="button" class="quiet" onClick={onClose}>
          Close
        </button>
      </div>
      {replacing && (
        <div class="find-row">
          <input
            type="text"
            aria-label="Replace with"
            placeholder="Replace with"
            autocomplete="off"
            spellcheck={false}
            maxLength={MAX_FIND}
            value={q.with}
            onInput={(e) => setQ({ ...q, with: e.currentTarget.value })}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.isComposing) return;
              e.preventDefault();
              replace();
            }}
          />
          <button type="button" class="key" onClick={replace}>
            Replace this one
          </button>
          <button type="button" class="key" onClick={() => void replaceAll()}>
            Replace all
          </button>
        </div>
      )}
    </form>
  );
}
