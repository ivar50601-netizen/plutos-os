// A menu that drops from a button (WAI-ARIA menu button pattern): opens with
// focus on its first (or last) item; Up/Down move and wrap, Home/End jump,
// Escape or Tab close it and give focus back to the button.
import { Fragment, type ComponentChildren } from "preact";
import { useLayoutEffect, useRef } from "preact/hooks";

export interface MenuItem {
  label: string;
  /** Items next to each other with the same group are drawn under one
   * heading (a role="group" with that name). */
  group?: string;
  /** A shortcut that really is bound, shown at the item's end (spoken as
   * the item's `aria-keyshortcuts`, not as part of its name). */
  hint?: string;
  keys?: string;
  /** A line is drawn above this item (a separator between sections). */
  separatorBefore?: boolean;
  /** The item's key for the agent (PAP), while the menu is open. */
  papKey?: string;
  /** One of several choices (true: the one in use now), said as a radio item. */
  checked?: boolean;
  onSelect(): void;
}

interface Props {
  id: string;
  label: string;
  items: MenuItem[];
  /** Which item has focus when it opens. */
  start: "first" | "last";
  /** It is closing: its exit plays and it takes no clicks. */
  leaving?: boolean;
  /** Closes the menu (with the key that closed it); the caller returns
   * focus to its button. */
  onClose(key?: "Escape" | "Tab"): void;
}

export function Menu({ id, label, items, start, leaving, onClose }: Props) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);

  const focusAt = (i: number) => {
    const n = items.length;
    refs.current[((i % n) + n) % n]?.focus();
  };

  // Focus moves in as soon as it is drawn (a key pressed right after the
  // click already lands in the menu).
  useLayoutEffect(() => {
    // Only when it opens.
    focusAt(start === "first" ? 0 : items.length - 1);
  }, []);

  const onKeyDown = (e: KeyboardEvent) => {
    const at = refs.current.findIndex((r) => r === document.activeElement);
    switch (e.key) {
      case "ArrowDown":
        focusAt(at + 1);
        break;
      case "ArrowUp":
        focusAt(at < 0 ? -1 : at - 1);
        break;
      case "Home":
        focusAt(0);
        break;
      case "End":
        focusAt(items.length - 1);
        break;
      case "Escape":
      case "Tab":
        onClose(e.key);
        break;
      default:
        return;
    }
    e.preventDefault();
    e.stopPropagation();
  };

  const button = (item: MenuItem, i: number) => (
    <Fragment key={item.label}>
      {item.separatorBefore && i > 0 && <div class="menu-sep" role="separator" />}
      <button
        type="button"
        role={item.checked === undefined ? "menuitem" : "menuitemradio"}
        aria-checked={item.checked}
        class="menu-item"
        tabIndex={-1}
        aria-keyshortcuts={item.keys}
        data-pap-key={item.papKey}
        ref={(el) => {
          refs.current[i] = el;
        }}
        onClick={() => item.onSelect()}
      >
        {item.hint === undefined ? (
          item.label
        ) : (
          <>
            <span class="menu-label" dir="auto">
              {item.label}
            </span>
            <span class="menu-key" aria-hidden="true">
              {item.hint}
            </span>
          </>
        )}
      </button>
    </Fragment>
  );

  // Runs of items with the same group go under one heading; focus still
  // moves through all the items in order (the index is the item's own).
  const parts: ComponentChildren[] = [];
  let i = 0;
  while (i < items.length) {
    const item = items[i];
    if (item === undefined) break;
    if (item.group === undefined) {
      parts.push(button(item, i));
      i += 1;
      continue;
    }
    const group = item.group;
    const first = i;
    while (i < items.length && items[i]?.group === group) i += 1;
    parts.push(
      <div key={`group-${group}-${first}`} role="group" aria-label={group} class="menu-group">
        <div class="menu-heading" aria-hidden="true">
          {group}
        </div>
        {items.slice(first, i).map((it, k) => button(it, first + k))}
      </div>,
    );
  }

  return (
    <div class={leaving ? "menu leaving" : "menu"} inert={leaving} role="menu" id={id} aria-label={label} onKeyDown={onKeyDown}>
      {parts}
    </div>
  );
}
