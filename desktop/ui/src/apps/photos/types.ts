// What the host's Photos module answers with. Names and place texts are the
// person's own data: the page draws them as text nodes, never as markup.
import type { PhotoEdits } from "../../gen/apps/PhotoEdits";

export interface Item {
  id: number;
  w: number;
  h: number;
  taken: number | null;
  name: string;
  /** pikko://app/photos/thumb/<id>, served by the host from its cache. */
  thumb: string;
}

export interface Group {
  key: string;
  title: string;
  count: number;
  cover: number;
  cover_thumb: string;
}

export interface ScanState {
  running: boolean;
  done: number;
  total: number;
  cancelled: boolean;
}

export interface GroupsReply {
  by: "place" | "month";
  places_available: boolean;
  total: number;
  groups: Group[];
  scan: ScanState;
}

export interface ListReply {
  items: Item[];
  total: number;
  scan: ScanState;
}

export interface OpenReply {
  id: number;
  name: string;
  w: number;
  h: number;
  taken: number | null;
  place: string | null;
  size: number;
  /** pikko://app/photos/view/<id>, long edge at most 2,400 px. */
  view: string;
}

export const PAGE = 200;
/** The longest wait after the last change before one preview is asked for. */
export const PREVIEW_DEBOUNCE_MS = 300;

export const NO_EDITS: PhotoEdits = {
  rotate_quarters: 0,
  crop: null,
  brightness: 0,
  contrast: 0,
  saturation: 0,
  auto: false,
};

export const isIdentity = (e: PhotoEdits): boolean =>
  e.rotate_quarters % 4 === 0 &&
  e.crop === null &&
  e.brightness === 0 &&
  e.contrast === 0 &&
  e.saturation === 0 &&
  !e.auto;

export const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export function fmtDate(unix: number | null): string {
  if (unix === null) return "No date";
  return new Date(unix * 1000).toLocaleDateString(undefined, {
    year: "numeric",
    month: "long",
    day: "numeric",
    timeZone: "UTC",
  });
}

const MONTHS = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

/** "December 2026": the title the host gives that month's group. */
export function monthOf(unix: number): string {
  const d = new Date(unix * 1000);
  return `${MONTHS[d.getUTCMonth()]} ${d.getUTCFullYear()}`;
}

export function fmtSize(n: number): string {
  if (n < 1000) return `${n} B`;
  const units = ["KB", "MB", "GB"];
  let v = n / 1000;
  let u = 0;
  // The unit is picked by the rounded number: 999,600 bytes is 1.0 MB, never 1000 KB.
  while (Math.round(v) >= 1000 && u < units.length - 1) {
    v /= 1000;
    u += 1;
  }
  return `${v < 9.95 ? v.toFixed(1) : Math.round(v)} ${units[u]}`;
}
