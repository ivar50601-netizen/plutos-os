// The one toolbar Docs, Sheets and Slides share: the file's name, the editor's
// own small tools, then Export (a menu), Ask Plutos, Save (the one blue
// button) and More. Everything an editor does that has no place in the row is
// under More, so nothing is lost.
//
// The whole bar is one tab stop (role="toolbar"): the arrow keys move along
// it, Home and End jump, Esc goes back to the text, the grid or the slide.
// Every control has a name, and the agent's keys (data-pap-key) are the same
// in every language.
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { Menu, type MenuItem } from "@plutos/app/components/Menu";
import { word } from "./words";
import "./editorbar.css";

const ICONS = {
  undo: "M9 7L5 11l4 4M5 11h9a5 5 0 0 1 0 9h-2",
  redo: "M15 7l4 4-4 4M19 11h-9a5 5 0 0 0 0 9h2",
  left: "M5 6h14M5 11h9M5 16h12",
  center: "M5 6h14M8 11h8M6 16h12",
  right: "M5 6h14M10 11h9M7 16h12",
  justify: "M5 6h14M5 11h14M5 16h14",
  list: "M9 6h11M9 12h11M9 18h11M5 6h.01M5 12h.01M5 18h.01",
  table: "M4 6h16v12H4zM4 12h16M10 6v12",
  picture: "M4 6h16v12H4zM4 16l5-5 4 4 3-3 4 4",
  chart: "M5 19V9M11 19V5M17 19v-7M3 19h18",
  sum: "M17 6H7l6 6-6 6h10",
  play: "M8 5l11 7-11 7z",
  more: "M6 12h.01M12 12h.01M18 12h.01",
} as const;

export type IconName = keyof typeof ICONS;

/** Decorative: the control around it carries the name. */
export function BarIcon({ name }: { name: IconName }) {
  return (
    <svg class={`edbar-icon icon-${name}`} viewBox="0 0 24 24" aria-hidden="true">
      <path d={ICONS[name]} />
    </svg>
  );
}

export interface BarItem {
  label: string;
  papKey?: string;
  separatorBefore?: boolean;
  /** One of several choices; true for the one in use now. */
  checked?: boolean;
  /** What it is set to now, shown at the item's end. */
  now?: string;
  run?(): void;
  /** Choices of its own: they take the menu's place until one is picked. */
  items?: BarItem[];
}

/** Pressing a tool with the mouse leaves the text's selection and focus alone. */
const keep = (e: MouseEvent) => e.preventDefault();

/** A small button in the bar: an icon or a letter, and always a name. */
export function BarKey(p: {
  label: string;
  /** Pressed or not, for a tool that stays on. */
  on?: boolean;
  off?: boolean;
  papKey?: string;
  /** With words beside the icon, on a soft fill (Present). */
  words?: boolean;
  /** In a small toolbar of its own: whether Tab stops here. */
  stop?: boolean;
  onPress(): void;
  children: ComponentChildren;
}) {
  return (
    <button
      type="button"
      class={p.words ? "edbar-words soft" : "edbar-key"}
      data-pap-key={p.papKey}
      aria-label={p.words ? undefined : p.label}
      title={p.words ? undefined : p.label}
      aria-pressed={p.on}
      aria-disabled={p.off ? "true" : undefined}
      tabIndex={p.stop === undefined ? undefined : p.stop ? 0 : -1}
      onMouseDown={keep}
      onClick={() => {
        if (!p.off) p.onPress();
      }}
    >
      {p.children}
    </button>
  );
}

/** A choice in the bar that shows what is chosen ("Heading 1 ▾"). */
export function BarPick(p: {
  label: string;
  value: string;
  options: readonly { value: string; label: string }[];
  disabled?: boolean;
  onPick(value: string): void;
}) {
  return (
    <span class="edbar-pick">
      <select aria-label={p.label} value={p.value} disabled={p.disabled} onChange={(e) => p.onPick(e.currentTarget.value)}>
        {p.options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <svg viewBox="0 0 10 6" aria-hidden="true">
        <path d="M1 1l4 4 4-4" />
      </svg>
    </span>
  );
}

/** The thin line between two groups of tools. */
export const BarLine = () => <span class="edbar-line" aria-hidden="true" />;

/** A button that drops a menu. */
export function BarMenu(p: {
  label: string;
  papKey?: string;
  off?: boolean;
  look: "key" | "words";
  /** Which edge of the button the menu lines up with. */
  edge?: "start" | "end";
  items: BarItem[];
  children?: ComponentChildren;
}) {
  const [open, setOpen] = useState(false);
  /** The item whose own choices show, by its words. */
  const [inner, setInner] = useState<string | null>(null);
  const wrap = useRef<HTMLSpanElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  const close = () => {
    setOpen(false);
    setInner(null);
  };
  // A press anywhere else closes it.
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!(e.target instanceof Node) || !wrap.current?.contains(e.target)) close();
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);

  const toMenu = (it: BarItem): MenuItem => ({
    label: it.label,
    papKey: it.papKey,
    separatorBefore: it.separatorBefore,
    checked: it.checked,
    hint: it.items ? (it.now ?? "") : undefined,
    onSelect: () => {
      if (it.items) {
        setInner(it.label);
        return;
      }
      close();
      // The item goes with its menu; what it does may move the focus on.
      button.current?.focus();
      it.run?.();
    },
  });
  const choices = p.items.find((it) => it.label === inner)?.items;
  const shown = choices
    ? [...choices.map(toMenu), { label: "Back", separatorBefore: true, onSelect: () => setInner(null) }]
    : p.items.map(toMenu);
  const id = `edbar-menu-${p.label.toLowerCase().replace(/\s+/g, "-")}`;

  return (
    <span class={p.edge === "end" ? "edbar-drop end" : "edbar-drop"} ref={wrap}>
      <button
        type="button"
        ref={button}
        class={p.look === "words" ? "edbar-words" : "edbar-key"}
        data-pap-key={p.papKey}
        aria-label={p.look === "key" ? p.label : undefined}
        title={p.look === "key" ? p.label : undefined}
        aria-haspopup="menu"
        aria-expanded={open ? "true" : "false"}
        aria-controls={open ? id : undefined}
        aria-disabled={p.off ? "true" : undefined}
        onMouseDown={keep}
        onClick={() => {
          if (open) close();
          else if (!p.off) setOpen(true);
        }}
      >
        {p.children ?? p.label}
      </button>
      {open && (
        <Menu
          key={inner ?? ""}
          id={id}
          label={choices ? (inner ?? p.label) : p.label}
          start="first"
          items={shown}
          onClose={(key) => {
            if (key === "Escape" && choices) {
              setInner(null);
              return;
            }
            close();
            button.current?.focus();
          }}
        />
      )}
    </span>
  );
}

interface Props {
  /** What the bar is for: "Document", "Workbook" or "Deck". */
  label: string;
  /** The file's name. */
  name: string;
  /** The editor's own tools. */
  children?: ComponentChildren;
  exports: BarItem[];
  /** Left out where the editor has nothing to ask yet. */
  ask?: { on: boolean; toggle(): void };
  more: BarItem[];
  onSave(): void;
  /** Saving, or nothing is open: Save and Export wait. */
  off: boolean;
  /** Esc in the bar: the keyboard goes back to what is being edited. */
  onLeave(): void;
}

export function EditorBar(p: Props) {
  const bar = useRef<HTMLDivElement>(null);
  /** The control Tab stops at: the last one used, or the first when none was. */
  const stop = useRef<HTMLElement | null>(null);

  const controls = () =>
    Array.from(bar.current?.querySelectorAll<HTMLElement>("button, select:not([disabled])") ?? []).filter((el) => !el.closest('[role="menu"]'));
  const settle = () => {
    const all = controls();
    // One that has gone is forgotten; tools may come after the bar does.
    const at = stop.current && all.includes(stop.current) ? stop.current : all[0];
    for (const el of all) el.tabIndex = el === at ? 0 : -1;
  };
  // After every drawing: a tool may have come or gone.
  useEffect(settle);

  const onKeyDown = (e: KeyboardEvent) => {
    const from = e.target as HTMLElement;
    if (from.closest('[role="menu"]') || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "Escape") {
      e.preventDefault();
      p.onLeave();
      return;
    }
    const all = controls();
    const at = all.indexOf(from);
    const rtl = bar.current !== null && getComputedStyle(bar.current).direction === "rtl";
    const moves: Record<string, number> = { ArrowRight: rtl ? at - 1 : at + 1, ArrowLeft: rtl ? at + 1 : at - 1, Home: 0, End: all.length - 1 };
    const go = moves[e.key];
    if (go === undefined || all.length === 0) return;
    e.preventDefault();
    all[(go + all.length) % all.length]?.focus();
  };

  return (
    <div class="edbar">
      <h1 class="edbar-name" title={p.name}>
        {p.name}
      </h1>
      <div
        class="edbar-controls"
        role="toolbar"
        aria-label={p.label}
        ref={bar}
        onKeyDown={onKeyDown}
        onFocusCapture={(e) => {
          const el = e.target as HTMLElement;
          if (!controls().includes(el)) return;
          stop.current = el;
          settle();
        }}
      >
        <div class="edbar-tools">{p.children}</div>
        <div class="edbar-acts">
          <BarMenu label={word("export")} papKey="export.menu" look="words" edge="end" off={p.off} items={p.exports} />
          {p.ask && (
            <button type="button" class="edbar-words ask" aria-pressed={p.ask.on} onClick={p.ask.toggle}>
              Ask Plutos
            </button>
          )}
          <button
            type="button"
            class="edbar-words save"
            data-pap-key="save"
            aria-disabled={p.off ? "true" : undefined}
            onClick={() => {
              if (!p.off) p.onSave();
            }}
          >
            {word("save")}
          </button>
          <BarMenu label="More" papKey="more" look="key" edge="end" items={p.more}>
            <BarIcon name="more" />
          </BarMenu>
        </div>
      </div>
    </div>
  );
}

/** Puts the keyboard on the bar (Esc in the editor). */
export const focusBar = (): void => document.querySelector<HTMLElement>('.edbar-controls [tabindex="0"]')?.focus();

/** A ref that puts the keyboard on what it is given, as it appears. */
export const focusOnce = (el: HTMLElement | null): void => el?.focus();
