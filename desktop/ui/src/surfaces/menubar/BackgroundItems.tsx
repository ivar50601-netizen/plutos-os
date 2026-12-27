// Apps running in the background, in the menu bar: the player that is
// playing or paused (a music note), then the tray icons other apps keep
// (Nextcloud, Telegram, a VPN client), and a "»" button for the ones that
// don't fit. Nothing is hidden silently: what the bar has no room for is
// listed under "»", and an item that needs attention stays in the bar.
//
// The host sends everything in one `background` event (the player and the
// tray items, already made plain and short). Every text is outside text and
// goes in as a text node; an icon is a picture the host serves under
// `bgicon/` (anything else is not loaded). Clicks go back as `background_*`
// calls naming only an item's id, never an app or a path.
//
// Room: measured here, in the bar. At most four items sit inline; fewer
// when the screen is narrow or the front app's menus are long. The popover
// (the player's controls, an item's menu, the overflow list) is this
// component's own: it asks the host for room below the bar while open and
// gives it back when it closes.
//
// Keys: each item is a button in the bar's tab order; Left and Right move
// between them; Enter or Space clicks; Down, the Menu key or Shift+F10 opens
// an item's menu; inside a popover Up and Down move, Escape closes and
// gives focus back to the item.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ComponentChildren } from "preact";
import "./background.css";
import { letterTile } from "@plutos/app/components/AppIcon";
import { call, on } from "../../lib/bridge";
import type { BackgroundView } from "../../gen/BackgroundView";
import type { MediaAction } from "../../gen/MediaAction";
import type { MediaView } from "../../gen/MediaView";
import type { Rect } from "../../gen/Rect";
import type { TrayMenuRow } from "../../gen/TrayMenuRow";
import type { TrayView } from "../../gen/TrayView";

const BAR_HEIGHT = 32;
/** Items inline at most (the "»" button is extra). */
export const MAX_INLINE = 4;
/** One bar button and the gap after it, in px (see background.css). */
const SLOT = 34;
/** Room left free at the right of the front app's menus. */
const SAFETY = 24;
const MAX_TRAY = 16;
const NOTICE_MS = 5000;
const NONE: BackgroundView = { media: null, tray: [] };
/** The only icon addresses the page loads (what the host serves). */
const ICON_ADDRESS = /^bgicon\/[0-9a-f]{16}\.(png|svg)$/;

type Entry = { key: string; media: MediaView; tray?: undefined } | { key: string; tray: TrayView; media?: undefined };

type Popover =
  | { kind: "media" }
  | { kind: "overflow" }
  | { kind: "menu"; id: string; label: string; rows: TrayMenuRow[] }
  | { kind: "notice"; text: string };

interface Open {
  /** The key of the button it drops from ("more" for the "»" button). */
  anchor: string;
  popover: Popover;
}

/** What a call came back with: its value, or the host's refusal in words. */
type Outcome = { ok: unknown } | { err: string };
function settle(p: Promise<unknown>): Promise<Outcome> {
  return p.then(
    (ok) => ({ ok }),
    (e: unknown) => ({ err: e instanceof Error ? e.message : String(e) }),
  );
}

/** How many of `n` items sit inline in `room` px, and whether "»" shows. */
export function inlineCount(n: number, room: number): { inline: number; overflow: boolean } {
  const fit = Math.max(0, Math.floor(room / SLOT));
  if (n <= Math.min(MAX_INLINE, fit)) return { inline: n, overflow: false };
  // Everything doesn't fit: one slot goes to "»".
  return { inline: Math.max(0, Math.min(MAX_INLINE, fit - 1, n)), overflow: true };
}

/** The accessible name of an item. */
export function entryLabel(e: Entry): string {
  if (e.media) {
    const state = e.media.state === "playing" ? "playing" : "paused";
    return e.media.title ? `Music, ${state}: ${e.media.title}` : `Music, ${state}`;
  }
  return e.tray.attention ? `${e.tray.title}, needs attention` : e.tray.title;
}

function Glyph({ d, size = 16, fill = false }: { d: string; size?: number; fill?: boolean }) {
  return (
    <svg
      class="icon"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill={fill ? "currentColor" : "none"}
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d={d} />
    </svg>
  );
}

const NOTE = "M9 18V6l10-2v12M9 18a3 3 0 1 1-3-3 3 3 0 0 1 3 3zM19 16a3 3 0 1 1-3-3 3 3 0 0 1 3 3z";
const PREV = "M7 5v14M19 5L9 12l10 7z";
const NEXT = "M17 5v14M5 5l10 7-10 7z";
const PLAY = "M7 4l13 8-13 8z";
const PAUSE = "M8 5v14M16 5v14";
const MORE = "M6 6l6 6-6 6M13 6l6 6-6 6";

/** An item's picture: the host's icon when it is one it serves, else the
 * title's first letter. */
function Face({ title, icon }: { title: string; icon: string | null }) {
  const [broken, setBroken] = useState(false);
  useEffect(() => setBroken(false), [icon]);
  if (icon && ICON_ADDRESS.test(icon) && !broken) {
    return <img class="bg-icon" src={icon} alt="" width={16} height={16} onError={() => setBroken(true)} />;
  }
  // A whole letter, vowel signs and all: நிலா is நி, not ந.
  const { letter } = letterTile(title.trim());
  return (
    <span class="bg-letter" aria-hidden="true">
      {letter}
    </span>
  );
}

export function BackgroundItems() {
  const [bg, setBg] = useState<BackgroundView>(NONE);
  const [open, setOpen] = useState<Open | null>(null);
  const [room, setRoom] = useState(MAX_INLINE * SLOT);
  const wrapRef = useRef<HTMLDivElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const buttons = useRef<Record<string, HTMLButtonElement | null>>({});
  const grown = useRef(false);
  const noticeTimer = useRef<number | undefined>(undefined);

  useEffect(() => on("background", setBg), []);

  const entries: Entry[] = [
    ...(bg.media ? [{ key: "media", media: bg.media } as Entry] : []),
    ...bg.tray.slice(0, MAX_TRAY).map((t) => ({ key: t.id, tray: t }) as Entry),
  ];
  const { inline, overflow } = inlineCount(entries.length, room);
  // Items needing attention stay in the bar before the rest do.
  const rank = (e: Entry) => (e.tray?.attention ? 0 : e.media ? 1 : 2);
  const shownKeys = new Set(
    entries
      .map((e, i) => ({ e, i }))
      .sort((a, b) => rank(a.e) - rank(b.e) || a.i - b.i)
      .slice(0, inline)
      .map((x) => x.e.key),
  );
  const shown = entries.filter((e) => shownKeys.has(e.key));
  const hidden = entries.filter((e) => !shownKeys.has(e.key));
  const hiddenAttention = hidden.some((e) => e.tray?.attention);

  // Room: what the bar has between the front app's menus and the other
  // items at its right end, measured (the menus may be long, the screen
  // narrow). Measured again when either changes size.
  useLayoutEffect(() => {
    const wrap = wrapRef.current;
    const right = wrap?.parentElement;
    const bar = right?.parentElement;
    const left = bar?.querySelector<HTMLElement>(".side.left");
    if (!wrap || !right || !bar || !left) return;
    const measure = () => {
      const leftBox = left.getBoundingClientRect();
      const last = left.lastElementChild?.getBoundingClientRect();
      const menus = left.querySelector<HTMLElement>(".appmenus");
      // The left side's own width (it stretches); the menus may be clipped
      // and want more than they have.
      const clipped = menus ? Math.max(0, menus.scrollWidth - menus.clientWidth) : 0;
      const wanted = (last ? last.right - leftBox.left : leftBox.width) + clipped;
      let others = 0;
      for (const c of Array.from(right.children)) {
        if (c !== wrap) others += c.getBoundingClientRect().width + 2;
      }
      const free = bar.clientWidth - 14 - 16 - wanted - others - SAFETY;
      setRoom(Math.max(0, Math.floor(free)));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(bar);
    ro.observe(left);
    for (const c of Array.from(right.children)) if (c !== wrap) ro.observe(c);
    // The left side stretches, so its size says nothing about what is in it:
    // another app's menus, or longer ones.
    const mo = new MutationObserver(measure);
    mo.observe(left, { childList: true, characterData: true, subtree: true });
    window.addEventListener("resize", measure);
    return () => {
      ro.disconnect();
      mo.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [entries.length, bg]);

  // An item that goes away closes what was open for it.
  useLayoutEffect(() => {
    if (!open) return;
    const keys = new Set(entries.map((e) => e.key));
    const gone =
      (open.popover.kind === "media" && !bg.media) ||
      (open.popover.kind === "menu" && !keys.has(open.popover.id)) ||
      (open.popover.kind === "overflow" && hidden.length === 0);
    if (gone) setOpen(null);
  }, [bg, hidden.length]);

  // Room and clicks for the popover while it is open; the bar alone after.
  useLayoutEffect(() => {
    const el = popRef.current;
    if (open && el) {
      const anchor = buttons.current[open.anchor];
      const a = anchor?.getBoundingClientRect();
      // Under its button, kept on the screen.
      const width = el.offsetWidth;
      const left = Math.max(6, Math.min((a?.left ?? 0) + (a?.width ?? 0) / 2 - width / 2, window.innerWidth - width - 8));
      el.style.left = `${Math.floor(left)}px`;
      const r = el.getBoundingClientRect();
      const barRect: Rect = { x: 0, y: 0, width: window.innerWidth, height: BAR_HEIGHT };
      const popRect: Rect = {
        x: Math.floor(r.left),
        y: Math.floor(r.top),
        width: Math.ceil(r.width),
        height: Math.ceil(r.height),
      };
      grown.current = true;
      void call({ call: "surface_request_height", args: { px: Math.ceil(r.bottom) + 16 } }).catch(() => undefined);
      void call({ call: "surface_set_input_rects", args: { rects: [barRect, popRect] } }).catch(() => undefined);
    } else if (grown.current && !open) {
      grown.current = false;
      const barRect: Rect = { x: 0, y: 0, width: window.innerWidth, height: BAR_HEIGHT };
      void call({ call: "surface_set_input_rects", args: { rects: [barRect] } }).catch(() => undefined);
      void call({ call: "surface_request_height", args: { px: BAR_HEIGHT } }).catch(() => undefined);
    }
  }, [open]);

  // A click anywhere else, Escape, or the surface losing focus closes it.
  useLayoutEffect(() => {
    if (!open) return;
    const anchorKey = open.anchor;
    const outside = (e: PointerEvent) => {
      const t = e.target as Node;
      if (popRef.current?.contains(t)) return;
      // Its own button toggles it (the click handler closes it).
      if (buttons.current[anchorKey]?.contains(t)) return;
      setOpen(null);
    };
    const blur = () => setOpen(null);
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setOpen(null);
        buttons.current[anchorKey]?.focus();
      }
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    window.addEventListener("blur", blur);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape);
      window.removeEventListener("blur", blur);
    };
  }, [open]);

  // Focus moves into a popover as soon as it is drawn.
  useLayoutEffect(() => {
    if (!open || open.popover.kind === "notice") return;
    popRef.current?.querySelector<HTMLElement>("[data-nav]:not([aria-disabled='true'])")?.focus();
  }, [open?.popover.kind, open && open.popover.kind === "menu" ? open.popover.id : ""]);

  const notice = (anchor: string, text: string) => {
    window.clearTimeout(noticeTimer.current);
    setOpen({ anchor, popover: { kind: "notice", text } });
    noticeTimer.current = window.setTimeout(() => setOpen((o) => (o?.popover.kind === "notice" ? null : o)), NOTICE_MS);
  };

  const press = async (action: MediaAction, anchor: string) => {
    const r = await settle(call({ call: "background_media", args: { action } }));
    if ("err" in r) notice(anchor, r.err);
    else if (action === "open") setOpen(null);
  };

  /** Shows an item's menu under `anchor`. */
  const showMenu = async (t: TrayView, anchor: string) => {
    const r = await settle(call({ call: "background_tray_menu", args: { id: t.id } }));
    if ("err" in r) return notice(anchor, r.err);
    const rows = (r.ok as { rows?: TrayMenuRow[] } | null)?.rows ?? [];
    // The app shows its own menu, or has none to show.
    if (rows.length === 0) return setOpen(null);
    setOpen({ anchor, popover: { kind: "menu", id: t.id, label: t.title, rows } });
  };

  /** A click on a tray item: the app's own action, or its menu. */
  const click = async (t: TrayView, anchor: string) => {
    const r = await settle(call({ call: "background_tray_activate", args: { id: t.id } }));
    if ("err" in r) return notice(anchor, r.err);
    if ((r.ok as { menu?: boolean } | null)?.menu === true) await showMenu(t, anchor);
    else setOpen(null);
  };

  const choose = async (t: { id: string }, row: TrayMenuRow, anchor: string) => {
    setOpen(null);
    const r = await settle(call({ call: "background_tray_choose", args: { id: t.id, row: row.id } }));
    if ("err" in r) notice(anchor, r.err);
  };

  const toggle = (anchor: string, popover: Popover) =>
    setOpen((o) => (o?.anchor === anchor && o.popover.kind === popover.kind ? null : { anchor, popover }));

  /** Left and Right move between the items; Down opens an item's menu. */
  const onKey = (e: KeyboardEvent, e2: Entry | "more") => {
    const list = Array.from(wrapRef.current?.querySelectorAll<HTMLButtonElement>("button.bg-item") ?? []);
    const at = list.findIndex((b) => b === e.currentTarget);
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      e.preventDefault();
      list[at + (e.key === "ArrowRight" ? 1 : -1)]?.focus();
    } else if (e.key === "ArrowDown" || e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
      e.preventDefault();
      if (e2 === "more") toggle("more", { kind: "overflow" });
      else if (e2.media) toggle("media", { kind: "media" });
      else void showMenu(e2.tray, e2.key);
    }
  };

  if (entries.length === 0 && !open) return null;

  const itemButton = (e: Entry) => {
    const label = entryLabel(e);
    const expanded = open?.anchor === e.key && open.popover.kind !== "notice";
    return (
      <button
        key={e.key}
        type="button"
        class="mb bg-item"
        data-part={e.media ? "bg-media" : "bg-tray"}
        data-item={e.key}
        ref={(el) => {
          buttons.current[e.key] = el;
        }}
        aria-label={label}
        title={e.tray?.tooltip || label}
        aria-haspopup={e.media || e.tray.has_menu ? "menu" : undefined}
        aria-expanded={expanded ? "true" : "false"}
        onClick={() => (e.media ? toggle(e.key, { kind: "media" }) : void click(e.tray, e.key))}
        onContextMenu={(ev: MouseEvent) => {
          ev.preventDefault();
          if (e.media) toggle(e.key, { kind: "media" });
          else void showMenu(e.tray, e.key);
        }}
        onKeyDown={(ev: KeyboardEvent) => onKey(ev, e)}
      >
        {e.media ? <Glyph d={NOTE} /> : <Face title={e.tray.title} icon={e.tray.icon} />}
        {e.tray?.attention && <span class="bg-dot" data-part="bg-attention" aria-hidden="true" />}
      </button>
    );
  };

  const pop = open && (
    <div
      class="bg-popover"
      data-part="bg-popover"
      ref={popRef}
      // Keys inside it: Up, Down, Home, End; Tab closes.
      onKeyDown={(ev: KeyboardEvent) => {
        const items = Array.from(popRef.current?.querySelectorAll<HTMLElement>("[data-nav]:not([aria-disabled='true'])") ?? []);
        const at = items.findIndex((b) => b === document.activeElement);
        let to = -1;
        if (ev.key === "ArrowDown") to = (at + 1) % items.length;
        else if (ev.key === "ArrowUp") to = (at <= 0 ? items.length : at) - 1;
        else if (ev.key === "Home") to = 0;
        else if (ev.key === "End") to = items.length - 1;
        else if (ev.key === "Tab") {
          const anchor = open.anchor;
          setOpen(null);
          buttons.current[anchor]?.focus();
          ev.preventDefault();
          return;
        } else if (open.popover.kind === "media" && (ev.key === "ArrowLeft" || ev.key === "ArrowRight")) {
          to = (at + (ev.key === "ArrowRight" ? 1 : -1) + items.length) % items.length;
        } else return;
        ev.preventDefault();
        ev.stopPropagation();
        items[to]?.focus();
      }}
    >
      {open.popover.kind === "notice" ? (
        <p class="bg-notice" role="alert">
          {open.popover.text}
        </p>
      ) : open.popover.kind === "media" && bg.media ? (
        <MediaCard media={bg.media} onPress={(a) => void press(a, open.anchor)} />
      ) : open.popover.kind === "overflow" ? (
        <div class="bg-list" role="menu" aria-label="More background items">
          {hidden.map((e) => (
            <button
              key={e.key}
              type="button"
              role="menuitem"
              class="bg-row"
              data-nav=""
              data-item={e.key}
              tabIndex={-1}
              onClick={() => {
                // Its own popover, under the "»" button it was listed from.
                if (e.media) setOpen({ anchor: "more", popover: { kind: "media" } });
                else void click(e.tray, "more");
              }}
            >
              {e.media ? <Glyph d={NOTE} /> : <Face title={e.tray.title} icon={e.tray.icon} />}
              <span class="bg-row-label" dir="auto">
                {e.media ? (e.media.title || e.media.app) : e.tray.title}
              </span>
              {e.tray?.attention && <span class="bg-dot inline" aria-label="needs attention" role="img" />}
            </button>
          ))}
        </div>
      ) : open.popover.kind === "menu" ? (
        <TrayMenu
          label={open.popover.label}
          rows={open.popover.rows}
          onChoose={(row) => void choose({ id: (open.popover as { id: string }).id }, row, open.anchor)}
        />
      ) : null}
    </div>
  );

  return (
    <>
      <div class="bg-items" data-part="bg-items" ref={wrapRef}>
        {shown.map(itemButton)}
        {overflow && (
          <button
            type="button"
            class="mb bg-item bg-more"
            data-part="bg-more"
            ref={(el) => {
              buttons.current.more = el;
            }}
            aria-label={`${hidden.length} more background ${hidden.length === 1 ? "item" : "items"}${hiddenAttention ? ", one needs attention" : ""}`}
            aria-haspopup="menu"
            aria-expanded={open?.anchor === "more" && open.popover.kind === "overflow" ? "true" : "false"}
            onClick={() => toggle("more", { kind: "overflow" })}
            onKeyDown={(ev: KeyboardEvent) => onKey(ev, "more")}
          >
            <Glyph d={MORE} />
            {hiddenAttention && <span class="bg-dot" data-part="bg-attention" aria-hidden="true" />}
          </button>
        )}
      </div>
      {pop}
    </>
  );
}

function MediaCard({ media, onPress }: { media: MediaView; onPress(a: MediaAction): void }) {
  const playing = media.state === "playing";
  const canToggle = playing ? media.can_pause : media.can_play;
  const control = (action: MediaAction, label: string, d: string, fill: boolean) => (
    <button type="button" class="bg-ctl" data-nav="" data-action={action} aria-label={label} onClick={() => onPress(action)}>
      <Glyph d={d} size={20} fill={fill} />
    </button>
  );
  return (
    <div class="bg-media" role="group" aria-label="Now playing">
      <div class="bg-media-head">
        <Face title={media.app} icon={media.icon} />
        <span class="bg-app" dir="auto">
          {media.app}
        </span>
      </div>
      <p class="bg-track" dir="auto">
        {media.title || "Unknown track"}
      </p>
      {media.artist && (
        <p class="bg-artist" dir="auto">
          {media.artist}
        </p>
      )}
      <div class="bg-controls">
        {media.can_previous && control("previous", "Previous track", PREV, true)}
        {canToggle && control("play_pause", playing ? "Pause" : "Play", playing ? PAUSE : PLAY, true)}
        {media.can_next && control("next", "Next track", NEXT, true)}
      </div>
      {media.can_open && (
        <button type="button" class="bg-open" data-nav="" data-action="open" onClick={() => onPress("open")}>
          {`Open ${media.app}`}
        </button>
      )}
    </div>
  );
}

function TrayMenu({ label, rows, onChoose }: { label: string; rows: TrayMenuRow[]; onChoose(row: TrayMenuRow): void }): ComponentChildren {
  return (
    <div class="bg-list" role="menu" aria-label={label}>
      {rows.map((r, i) => {
        if (r.separator) return <div key={`s${i}`} class="bg-sep" role="separator" />;
        const indent = { paddingLeft: `${12 + r.depth * 14}px` };
        if (r.heading) {
          return (
            <div key={`h${r.id}`} class="bg-heading" role="presentation" style={indent} dir="auto">
              {r.label}
            </div>
          );
        }
        return (
          <button
            key={r.id}
            type="button"
            role={r.checked === null ? "menuitem" : "menuitemcheckbox"}
            aria-checked={r.checked === null ? undefined : r.checked ? "true" : "false"}
            aria-disabled={r.enabled ? undefined : "true"}
            class="bg-row"
            data-nav=""
            data-row={r.id}
            tabIndex={-1}
            style={indent}
            onClick={() => {
              if (r.enabled) onChoose(r);
            }}
          >
            <span class="bg-row-label" dir="auto">
              {r.checked ? `✓ ${r.label}` : r.label}
            </span>
          </button>
        );
      })}
    </div>
  );
}
