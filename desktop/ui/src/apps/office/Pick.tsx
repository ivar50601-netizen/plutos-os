// A choice from a short list that shows what is chosen ("Heading 1 ▾"): what
// a <select> is, drawn by the page. The editors have no <select>, because an
// editor's whole page goes when its tab closes, and WebKitGTK 2.52 can end
// the web process then: its accessibility code still asks the gone page's
// <option>s whether they show (AccessibilityMenuListOption::isVisible).
//
// It is the ARIA select-only combobox: the keyboard stays on the button, and
// aria-activedescendant says which choice it is at. Up, Down, Enter, Space or
// a letter open it; then the arrows, Home, End and typed letters move, Enter
// or Space takes the choice, and Esc, Tab or a press elsewhere change nothing.
import { useEffect, useId, useLayoutEffect, useRef, useState } from "preact/hooks";
import "./pick.css";

/** Letters typed closer together than this are one word. */
const TYPED_MS = 700;

export interface Choice {
  value: string;
  label: string;
}

export function Pick(p: {
  label: string;
  value: string;
  options: readonly Choice[];
  disabled?: boolean;
  onPick(value: string): void;
}) {
  /** The choice the keyboard is at; null while closed. */
  const [at, setAt] = useState<number | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const typed = useRef({ word: "", when: 0 });
  const id = useId();

  const chosen = p.options.findIndex((o) => o.value === p.value);
  const last = p.options.length - 1;
  const open = at !== null && !p.disabled;
  const close = () => {
    setAt(null);
    // The next time starts a new word.
    typed.current = { word: "", when: 0 };
  };
  const take = (o: Choice | undefined) => {
    close();
    if (o && o.value !== p.value) p.onPick(o.value);
  };

  useLayoutEffect(() => {
    if (open) list.current?.children[at]?.scrollIntoView({ block: "nearest" });
  }, [open, at]);

  // The assistant sets it by a choice's value or words (set_value), as it
  // does a <select>. One it doesn't have is left unanswered: refused.
  useEffect(() => {
    const el = button.current;
    const set = (e: Event) => {
      const want = (e as CustomEvent<string>).detail;
      const o = p.options.find((c) => c.value === want) ?? p.options.find((c) => c.label === want);
      if (!o) return;
      e.preventDefault();
      take(o);
    };
    el?.addEventListener("pap-set-value", set);
    return () => el?.removeEventListener("pap-set-value", set);
  });

  /** Where the letters typed so far lead, or null. */
  const lookUp = (letter: string, when: number): number | null => {
    const t = typed.current;
    const word = (when - t.when < TYPED_MS ? t.word : "") + letter.toLocaleLowerCase();
    typed.current = { word, when };
    // The same letter again goes on to the next choice that starts with it.
    const again = [...word].every((c) => c === word[0]);
    const find = again ? word[0]! : word;
    const from = (at ?? chosen) + (again ? 1 : 0);
    for (let i = 0; i <= last; i++) {
      const n = (Math.max(from, 0) + i) % (last + 1);
      if (p.options[n]!.label.toLocaleLowerCase().startsWith(find)) return n;
    }
    return null;
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey || e.isComposing) return;
    const now = Math.max(chosen, 0);
    const letter = [...e.key].length === 1 && !e.altKey;
    // A space inside a word being typed ("Heading 2") is part of it.
    const inWord = e.key === " " && typed.current.word !== "" && e.timeStamp - typed.current.when < TYPED_MS;
    if (letter && (e.key !== " " || inWord)) {
      setAt(lookUp(e.key, e.timeStamp) ?? at ?? now);
    } else if (!open) {
      if (!["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) return;
      setAt(now);
    } else {
      switch (e.key) {
        case "ArrowDown":
          setAt(Math.min(at + 1, last));
          break;
        case "ArrowUp":
          setAt(Math.max(at - 1, 0));
          break;
        case "Home":
          setAt(0);
          break;
        case "End":
          setAt(last);
          break;
        case "Enter":
        case " ":
          take(p.options[at]);
          break;
        case "Escape":
          close();
          break;
        case "Tab":
          // The focus goes on by itself.
          close();
          return;
        case "ArrowLeft":
        case "ArrowRight":
          break;
        default:
          return;
      }
    }
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <span class="pick">
      <button
        type="button"
        ref={button}
        class="pick-now"
        role="combobox"
        aria-label={p.label}
        aria-haspopup="listbox"
        aria-expanded={open ? "true" : "false"}
        aria-controls={open ? `${id}-list` : undefined}
        aria-activedescendant={open ? `${id}-${at}` : undefined}
        data-pap-settable
        disabled={p.disabled}
        onKeyDown={onKeyDown}
        onBlur={close}
        onClick={() => {
          button.current?.focus();
          if (open) close();
          else setAt(Math.max(chosen, 0));
        }}
      >
        <span class="pick-words">{p.options[chosen]?.label ?? ""}</span>
        <svg viewBox="0 0 10 6" aria-hidden="true">
          <path d="M1 1l4 4 4-4" />
        </svg>
      </button>
      {open && (
        // A press in the list leaves the keyboard on the button.
        <div class="pick-list" role="listbox" id={`${id}-list`} aria-label={p.label} ref={list} onMouseDown={(e) => e.preventDefault()}>
          {p.options.map((o, i) => (
            <div
              key={o.value}
              id={`${id}-${i}`}
              role="option"
              aria-selected={i === chosen ? "true" : "false"}
              class={i === at ? "pick-item at" : "pick-item"}
              onPointerMove={() => setAt(i)}
              onClick={() => take(o)}
            >
              {o.label}
            </div>
          ))}
        </div>
      )}
    </span>
  );
}
