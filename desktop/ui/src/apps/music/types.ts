// What the host's Music module answers with. Song titles, artists and albums are the
// person's own tag text: the page draws them as text nodes, never as markup.
import type { MixName } from "../../gen/apps/MixName";
import type { Repeat } from "../../gen/apps/Repeat";

export interface Song {
  id: number;
  title: string;
  artist: string;
  album: string;
  /** Whole seconds. */
  duration: number;
  /** pikko://app/music/art/<id>: the song's embedded picture, when it has one. */
  art: string;
}

export interface ScanState {
  running: boolean;
  seen: number;
  cancelled: boolean;
}

export interface MixTile {
  name: MixName;
  title: string;
  count: number;
  note: string;
}

export interface MixesReply {
  mixes: MixTile[];
  scan: ScanState;
}

export interface SearchReply {
  items: Song[];
  total: number;
  scan: ScanState;
}

export interface PlayerState {
  status: "playing" | "paused" | "stopped";
  now: Song | null;
  position: number;
  volume: number;
  shuffle: boolean;
  repeat: Repeat;
  index: number;
  queue: Song[];
  queue_total: number;
  scan: ScanState;
}

export const NO_PLAYER: PlayerState = {
  status: "stopped",
  now: null,
  position: 0,
  volume: 100,
  shuffle: false,
  repeat: "off",
  index: 0,
  queue: [],
  queue_total: 0,
  scan: { running: false, seen: 0, cancelled: false },
};

export const MAX_QUERY = 100;
export const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** 83 -> "1:23", 3725 -> "1:02:05". */
export function clock(s: number): string {
  const t = Math.max(0, Math.floor(s));
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const sec = String(t % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

/** What a screen reader says for the seek slider: "1 minute 23 seconds of 3 minutes 45 seconds";
 * 3725 -> "1 hour 2 minutes 5 seconds", as the screen shows 1:02:05. */
export function spoken(s: number): string {
  const t = Math.max(0, Math.floor(s));
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const sec = t % 60;
  const part = (n: number, unit: string) => `${n} ${unit}${n === 1 ? "" : "s"}`;
  if (t === 0) return part(0, "second");
  const parts: string[] = [];
  if (h > 0) parts.push(part(h, "hour"));
  if (m > 0) parts.push(part(m, "minute"));
  if (sec > 0) parts.push(part(sec, "second"));
  return parts.join(" ");
}

export const NEXT_REPEAT: Record<Repeat, Repeat> = { off: "all", all: "one", one: "off" };
export const REPEAT_WORDS: Record<Repeat, string> = { off: "Repeat off", all: "Repeat all", one: "Repeat one" };
