// The address bar: shows where the front page is and opens what is typed
// (an address, or words to search for: the host decides, Task 45c). While
// the person edits, a new state never overwrites what they type; Escape
// puts the page's own address back. The lock says how safe the connection
// is, in plain words (Task 45b). Suggestions come from the host's
// browser_suggest, which reads this computer's history and bookmarks only.
// The key icon (Task 45i) shows when the person focused a password field on
// a site with saved sign-ins; it opens the fill window, which only the
// person can use.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { Security } from "../../gen/apps/Security";
import type { Suggestion } from "../../gen/apps/Suggestion";
import type { TabView } from "../../gen/apps/TabView";
import { appCall } from "@plutos/app/appbridge";
import { SUGGESTIONS_ID, Suggestions, inputOf, optionId, useSuggestions } from "./Suggestions";

const LOCK = "M6.5 9V7a3.5 3.5 0 0 1 7 0v2M5.5 9h9v7h-9z";
const WARN = "M10 3.5 17 16H3zM10 8.5v3.5M10 14v.01";
const FIND = "M9 4a5 5 0 1 0 0 10A5 5 0 0 0 9 4zM12.7 12.7 16.5 16.5";
const KEY = "M12.5 8.5a3 3 0 1 0-2.9 3H11l1 1h1.5v1.5H15V16h1.5v-2.2l-3.1-3.1a3 3 0 0 0-.9-2.2z";

const SECURITY: Record<Security, { label: string; text: string | null; d: string }> = {
  secure: { label: "Secure connection", text: null, d: LOCK },
  not_secure: { label: "Not secure", text: "Not secure", d: WARN },
  error: { label: "Not safe: this site's certificate isn't valid", text: "Not safe", d: WARN },
};

export function SecurityBadge({ security }: { security: Security }) {
  const s = SECURITY[security] ?? SECURITY.not_secure;
  return (
    <span class="br-security" data-security={security} data-testid="security" role="img" aria-label={s.label} title={s.label}>
      <svg class="br-icon" viewBox="0 0 20 20" aria-hidden="true" focusable="false">
        <path d={s.d} />
      </svg>
      {s.text ? <span aria-hidden="true">{s.text}</span> : null}
    </span>
  );
}

/** The key icon: opens the fill window for the site's saved sign-ins. */
export function SignInKey() {
  return (
    <button
      type="button"
      class="br-key br-sign-in"
      aria-label="Saved sign-ins"
      title="Saved sign-ins"
      onClick={() => appCall({ call: "browser_key" }).catch(() => undefined)}
    >
      <svg class="br-icon" viewBox="0 0 20 20" aria-hidden="true" focusable="false">
        <path d={KEY} />
      </svg>
    </button>
  );
}

export function AddressBar({
  tab,
  disabled,
  focusAsk,
  keyOffered,
}: {
  tab: TabView | null;
  disabled: boolean;
  focusAsk: number;
  keyOffered: boolean;
}) {
  const url = tab?.url ?? "";
  const input = useRef<HTMLInputElement>(null);
  // True when the press that is about to give the bar its focus is a mouse press.
  const pressFocus = useRef(false);
  const pressedAt = useRef({ x: 0, y: 0, click: false });
  // The release of a press that gave the bar its focus, wherever it lands. A click
  // (left button, hardly moved) selects the address, because the caret would
  // otherwise collapse the focus selection and typing would be appended to the
  // address; a drag keeps its own selection. Any release ends the press.
  const release = useRef((e: MouseEvent) => {
    pressFocus.current = false;
    const p = pressedAt.current;
    if (!p.click || Math.hypot(e.clientX - p.x, e.clientY - p.y) > 3) return;
    e.preventDefault();
    input.current?.select();
  }).current;
  useEffect(() => () => window.removeEventListener("mouseup", release, true), [release]);
  // What is being typed; null while the bar shows the page's address. The text
  // belongs to the tab it was typed in: another tab in front drops it. While the
  // bar has the focus it also survives the page's own address changing (a
  // redirect, a #hash, pushState), as "a new state never overwrites what they
  // type" says; a bar nobody is typing in follows the page.
  const tabId = tab?.id ?? null;
  const [typed, setTyped] = useState<{ tab: number | null; url: string; text: string } | null>(null);
  const focused = () => input.current !== null && input.current === document.activeElement;
  const draft = typed && typed.tab === tabId && (typed.url === url || focused()) ? typed.text : null;
  const setDraft = (text: string | null) => setTyped(text === null ? null : { tab: tabId, url, text });
  // The tab in front now, for answers that arrive later.
  const front = useRef(tabId);
  front.current = tabId;
  const text = draft ?? url;
  const [problem, setProblem] = useState<string | null>(null);
  const items = useSuggestions(draft);
  const [active, setActive] = useState(-1);
  const open = draft !== null && items.length > 0;

  useLayoutEffect(() => setActive(-1), [items]);

  // `draft` is null for text typed in another tab or over another address; this
  // also forgets it, so coming back doesn't bring it back. A focused bar keeps
  // its text and moves it to the page's new address.
  useLayoutEffect(() => {
    setTyped((t) => (!t || t.tab !== tabId ? null : t.url === url ? t : focused() ? { ...t, url } : null));
    setProblem(null);
    setActive(-1);
  }, [tabId, url]);

  // A new window waits for an address; the window's own keys (Ctrl+L) ask
  // for the bar too.
  useEffect(() => {
    if (disabled) return;
    if (url === "" || focusAsk > 0) {
      input.current?.focus();
      input.current?.select();
    }
    // Only on start and on each ask, not on every new address: `url` is
    // left out of the list on purpose.
  }, [disabled, focusAsk]);

  const go = (what: string) => {
    const typed = what.trim();
    if (typed === "") return;
    setProblem(null);
    setActive(-1);
    const from = tabId;
    appCall({ call: "browser_navigate", args: { input: typed } }).then(
      () => {
        // Only the tab it was typed in is cleared, or blurred.
        setTyped((t) => (t && t.tab === from ? null : t));
        if (front.current === from) input.current?.blur();
      },
      // A refusal for another tab's text says nothing about this tab.
      (e: unknown) => {
        if (front.current === from) setProblem(e instanceof Error ? e.message : String(e));
      },
    );
  };
  const pick = (s: Suggestion) => go(inputOf(s));
  const back = () => {
    setDraft(null);
    setProblem(null);
    setActive(-1);
  };

  return (
    <div class="br-address">
      <div class="br-field" data-problem={problem ? "" : undefined}>
        {url !== "" && tab ? (
          <SecurityBadge security={tab.security} />
        ) : (
          <svg class="br-icon br-find" viewBox="0 0 20 20" aria-hidden="true" focusable="false">
            <path d={FIND} />
          </svg>
        )}
        <input
          ref={input}
          type="text"
          inputMode="url"
          class="br-input"
          role="combobox"
          aria-label="Address"
          data-pap-key="browser.address"
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={open ? SUGGESTIONS_ID : undefined}
          aria-activedescendant={open && active >= 0 ? optionId(active) : undefined}
          aria-keyshortcuts="Control+L"
          placeholder="Search or type an address"
          spellcheck={false}
          autoComplete="off"
          autoCapitalize="off"
          dir="ltr"
          disabled={disabled}
          value={text}
          onFocus={() => {
            // Keyboard focus selects the address. A mouse press that gives the focus
            // doesn't: its release does (a click), or the drag selects for itself.
            const byMouse = pressFocus.current;
            pressFocus.current = false;
            if (!byMouse) input.current?.select();
          }}
          onMouseDown={(e) => {
            if (e.currentTarget === document.activeElement) return;
            pressFocus.current = true;
            pressedAt.current = { x: e.clientX, y: e.clientY, click: e.button === 0 };
            // The release can land anywhere, outside the bar too.
            window.addEventListener("mouseup", release, { capture: true, once: true });
          }}
          onInput={(e) => {
            setDraft(e.currentTarget.value);
            setProblem(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              if (!open) return;
              e.preventDefault();
              const n = items.length;
              setActive((a) => (e.key === "ArrowDown" ? (a + 1) % n : a <= 0 ? n - 1 : a - 1));
            } else if (e.key === "Enter") {
              e.preventDefault();
              const s = open && active >= 0 ? items[active] : undefined;
              if (s) pick(s);
              else go(text);
            } else if (e.key === "Escape") {
              e.preventDefault();
              back();
            }
          }}
          onBlur={() => {
            pressFocus.current = false;
            if (draft === url) setDraft(null);
          }}
        />
        {keyOffered && !disabled ? <SignInKey /> : null}
      </div>
      {open && <Suggestions items={items} active={active} onPick={pick} />}
      {problem ? (
        <p class="br-problem" role="alert">
          {problem}
        </p>
      ) : null}
    </div>
  );
}
