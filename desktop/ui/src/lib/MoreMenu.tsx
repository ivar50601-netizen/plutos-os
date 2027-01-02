// The quiet "More" button of a white app: three dots, and a menu of what the
// page has no room to say. The menu is the shared one (arrow keys, Home, End;
// Escape and Tab close it). What is chosen runs after the keyboard is back on
// the button, so an action that moves it (Edit text) has the last word.
import { useEffect, useRef, useState } from "preact/hooks";
import { Menu, type MenuItem } from "@plutos/app/components/Menu";
import { LineIcon } from "./LineIcon";
import "./more.css";

interface Props {
  id: string;
  /** What the button and its menu are called. */
  label: string;
  /** The button's key for the agent (PAP). */
  papKey?: string;
  /** Something started from the menu is still running. */
  busy?: boolean;
  items: MenuItem[];
}

export function MoreMenu({ id, label, papKey, busy, items }: Props) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  // A press anywhere else closes it, and keeps the keyboard where it went.
  useEffect(() => {
    if (!open) return;
    const out = (e: PointerEvent) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("pointerdown", out);
    return () => window.removeEventListener("pointerdown", out);
  }, [open]);

  const close = () => {
    setOpen(false);
    button.current?.focus();
  };

  return (
    <div class="more-menu" ref={wrap}>
      <button
        type="button"
        class="icon-tool"
        ref={button}
        aria-label={label}
        title={label}
        data-pap-key={papKey}
        aria-haspopup="menu"
        aria-expanded={open ? "true" : "false"}
        aria-controls={open ? id : undefined}
        aria-busy={busy ? "true" : undefined}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={(e) => {
          if (e.key !== "ArrowDown" || open) return;
          e.preventDefault();
          setOpen(true);
        }}
      >
        <LineIcon name="more" />
      </button>
      {open && (
        <Menu
          id={id}
          label={label}
          start="first"
          onClose={close}
          items={items.map((it) => ({
            ...it,
            onSelect: () => {
              close();
              it.onSelect();
            },
          }))}
        />
      )}
    </div>
  );
}
