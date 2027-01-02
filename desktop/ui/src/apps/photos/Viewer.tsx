// The viewer: one photo, large. Arrows (keys or buttons) go to the next and
// previous photo in the group, + and - zoom, Info shows the date and place
// text, Rotate and Edit open the editor, Delete moves the photo to the Bin.
// Nothing here changes the original file. A name or place is drawn as text.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { appCall } from "@plutos/app/appbridge";
import { Editor } from "./Editor";
import type { Pages } from "./Library";
import { fmtDate, fmtSize, type OpenReply, words } from "./types";

const ZOOMS = [1, 1.5, 2, 3, 4];

interface Props {
  index: number;
  pages: Pages;
  onIndex(i: number): void;
  onClose(): void;
  /** The photo is in the Bin; the library should forget it. */
  onDeleted(name: string): void;
  onSaved(name: string): void;
}

/** Where the photo numbered `id` is among the loaded pages, looking out from `near`; null if it isn't there. */
function placeOf(pages: Pages, id: number, near: number): number | null {
  for (let d = 1; near - d >= 0 || near + d < pages.total; d++) {
    if (pages.get(near + d)?.id === id) return near + d;
    if (pages.get(near - d)?.id === id) return near - d;
  }
  return null;
}

export function Viewer({ index, pages, onIndex, onClose, onDeleted, onSaved }: Props) {
  const total = pages.total;
  // The photo shown is held by its number as well as its place. When the list changes
  // under it (a saved copy is listed before it, newest first), the viewer follows the
  // photo to its new place instead of showing, or editing, the one that took its place.
  const shown = useRef<{ index: number; id: number } | null>(null);
  const atIndex = pages.get(index);
  const was = shown.current;
  const follow = atIndex && was && was.index === index && was.id !== atIndex.id ? placeOf(pages, was.id, index) : null;
  const it = follow === null ? atIndex : pages.get(follow);
  if (it) shown.current = { index: follow ?? index, id: it.id };
  useEffect(() => {
    if (follow !== null) onIndex(follow);
  }, [follow]);
  const id = it?.id;
  const [, tick] = useState(0);
  const [open, setOpen] = useState<OpenReply | null>(null);
  const [zoom, setZoom] = useState(0);
  const [info, setInfo] = useState(false);
  const [editing, setEditing] = useState<null | { quarters: number }>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const stage = useRef<HTMLDivElement>(null);
  /** Whether the viewer has moved to another photo: only then is a photo said. */
  const moved = useRef(false);
  /** What a screen reader is told: the photo's name and place, once each time it changes. */
  const [said, setSaid] = useState("");
  const frame = useRef<HTMLDivElement>(null);
  /** The frame's size, and the picture's own: a zoomed photo is drawn larger, not scaled,
   * so that scrolling reaches every edge of it (a transform grows it past the top and left too). */
  const [room, setRoom] = useState({ w: 0, h: 0 });
  const [natural, setNatural] = useState<{ w: number; h: number } | null>(null);
  /** The point of the photo in the middle of the view, as a share of its width and height. */
  const middle = useRef({ x: 0.5, y: 0.5 });
  /** Where the viewer itself last scrolled the frame to: that scroll moves no middle. */
  const placed = useRef<{ left: number; top: number } | null>(null);

  // Walking past the first 200 photos: bring in the page this one is on.
  useEffect(() => {
    if (it === undefined) pages.ensure(index).then(() => tick((n) => n + 1));
  }, [index, it === undefined]);

  // Another photo starts at no zoom, before any key pressed after the move is handled
  // (a layout effect runs before the next event; a plain effect could run after a +).
  useLayoutEffect(() => {
    if (id === undefined) return;
    setZoom(0);
    setNatural(null);
    if (moved.current && it) setSaid(`${it.name}, ${index + 1} of ${total.toLocaleString()}`);
  }, [id]);

  useEffect(() => {
    if (id === undefined) return;
    let live = true;
    setOpen(null);
    setProblem(null);
    appCall({ call: "photos_open", args: { id } }).then(
      (r) => live && setOpen(r as OpenReply),
      (e: unknown) => live && setProblem(words(e)),
    );
    return () => {
      live = false;
    };
  }, [id]);

  const go = (d: number) => {
    const next = index + d;
    if (next >= 0 && next < total) {
      moved.current = true;
      onIndex(next);
    }
  };

  const remove = () => {
    if (!open || busy) return;
    setBusy(true);
    appCall({ call: "photos_delete", args: { id: open.id } }).then(
      () => {
        setBusy(false);
        onDeleted(open.name);
      },
      (e: unknown) => {
        setBusy(false);
        setProblem(words(e));
      },
    );
  };

  // The keys always act on the photo drawn last: the listener stays, and calls the handler
  // of the latest draw (one added again after each draw missed a press that came first).
  const onKey = useRef<(e: KeyboardEvent) => void>(() => undefined);
  onKey.current = (e: KeyboardEvent) => {
    if (editing) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target as HTMLElement | null;
    if (t && (t.tagName === "INPUT" || t.tagName === "SELECT" || t.tagName === "TEXTAREA")) return;
    if (e.key === "ArrowRight") go(1);
    else if (e.key === "ArrowLeft") go(-1);
    else if (e.key === "Escape") onClose();
    else if (e.key === "+" || e.key === "=") setZoom((z) => Math.min(ZOOMS.length - 1, z + 1));
    else if (e.key === "-") setZoom((z) => Math.max(0, z - 1));
    else if (e.key === "0") setZoom(0);
    else if (e.key === "i") setInfo((v) => !v);
    else if (e.key === "e" && open) setEditing({ quarters: 0 });
    else if (e.key === "Delete") remove();
    else return;
    e.preventDefault();
  };
  useEffect(() => {
    const listen = (e: KeyboardEvent) => onKey.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  // The frame is measured whole (with any scroll bars), so a scroll bar never changes the fit.
  useLayoutEffect(() => {
    const el = frame.current;
    if (!el) return;
    const measure = () => setRoom((r) => (r.w === el.offsetWidth && r.h === el.offsetHeight ? r : { w: el.offsetWidth, h: el.offsetHeight }));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [editing === null]);

  // After a zoom, the same point of the photo is in the middle of the view.
  useLayoutEffect(() => {
    const el = frame.current;
    if (!el) return;
    if (zoom === 0) middle.current = { x: 0.5, y: 0.5 };
    el.scrollLeft = middle.current.x * el.scrollWidth - el.clientWidth / 2;
    el.scrollTop = middle.current.y * el.scrollHeight - el.clientHeight / 2;
    // As the frame keeps them (whole pixels, within its bounds).
    placed.current = { left: el.scrollLeft, top: el.scrollTop };
  }, [zoom, room, natural]);

  // Only a scroll the person makes moves the middle: the one above would put its rounding
  // back into it, and one that lands after the next zoom would measure the old size.
  const onScroll = () => {
    const el = frame.current;
    if (!el || zoom === 0) return;
    const p = placed.current;
    if (p && p.left === el.scrollLeft && p.top === el.scrollTop) return;
    placed.current = null;
    middle.current = { x: (el.scrollLeft + el.clientWidth / 2) / el.scrollWidth, y: (el.scrollTop + el.clientHeight / 2) / el.scrollHeight };
  };

  if (editing && open) {
    return (
      <Editor
        photo={open}
        startQuarters={editing.quarters}
        onClose={() => setEditing(null)}
        onSaved={onSaved}
      />
    );
  }

  const scale = ZOOMS[zoom] ?? 1;
  // Fitted as at no zoom (never larger than the picture itself), then made `scale` times larger.
  const fit = natural && room.w > 0 ? Math.min(1, room.w / natural.w, room.h / natural.h) * scale : null;
  const size = fit !== null && scale > 1 ? { width: `${natural!.w * fit}px`, height: `${natural!.h * fit}px`, maxWidth: "none", maxHeight: "none" } : {};
  return (
    <div class="ph-viewer">
      <div class="ph-bar">
        <button type="button" class="ph-key" onClick={onClose}>
          Back to library
        </button>
        <span class="ph-name" dir="auto">
          {open?.name ?? it?.name ?? ""}
        </span>
        <span class="ph-count">
          {index + 1} of {total.toLocaleString()}
        </span>
        {/* A screen reader hears the name and place once a move has shown another photo. */}
        <span class="ph-said" aria-live="polite" dir="auto">
          {said}
        </span>
        <button type="button" class="ph-key" aria-label="Zoom out" disabled={zoom === 0} onClick={() => setZoom(zoom - 1)}>
          −
        </button>
        <button type="button" class="ph-key" aria-label="Zoom in" disabled={zoom === ZOOMS.length - 1} onClick={() => setZoom(zoom + 1)}>
          +
        </button>
        <button type="button" class="ph-key" disabled={!open} onClick={() => setEditing({ quarters: 1 })}>
          Rotate
        </button>
        <button type="button" class="ph-key" aria-pressed={info} onClick={() => setInfo(!info)}>
          Info
        </button>
        <button type="button" class="ph-key" disabled={!open} onClick={() => setEditing({ quarters: 0 })}>
          Edit
        </button>
        <button type="button" class="ph-key" disabled={!open || busy} onClick={remove}>
          Delete
        </button>
      </div>
      {problem ? (
        <p class="ph-notice" data-bad="true" role="alert">
          {problem}
        </p>
      ) : null}
      <div class="ph-stage" ref={stage}>
        <button type="button" class="ph-arrow left" aria-label="Previous photo" disabled={index === 0} onClick={() => go(-1)}>
          ‹
        </button>
        <div class="ph-frame" ref={frame} onScroll={onScroll}>
          {open ? (
            <img
              class="ph-view"
              src={open.view}
              alt={open.name}
              style={{ ...size, cursor: scale > 1 ? "zoom-out" : "zoom-in" }}
              onLoad={(e) => {
                const img = e.currentTarget as HTMLImageElement;
                setNatural({ w: img.naturalWidth, h: img.naturalHeight });
              }}
              onClick={() => setZoom(zoom === 0 ? 2 : 0)}
            />
          ) : problem ? null : (
            <p class="ph-hint">Opening…</p>
          )}
        </div>
        <button
          type="button"
          class="ph-arrow right"
          aria-label="Next photo"
          disabled={index >= total - 1}
          onClick={() => go(1)}
        >
          ›
        </button>
        {info && open ? (
          <dl class="ph-info" aria-label="About this photo">
            <dt>Name</dt>
            <dd dir="auto">{open.name}</dd>
            <dt>Date</dt>
            <dd>{fmtDate(open.taken)}</dd>
            <dt>Place</dt>
            <dd dir="auto">{open.place ?? "No place"}</dd>
            <dt>Size</dt>
            <dd>
              {open.w} × {open.h}, {fmtSize(open.size)}
            </dd>
          </dl>
        ) : null}
      </div>
    </div>
  );
}
