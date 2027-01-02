// What is typed into Clock's fields, and how its numbers are written: plain functions, without a
// clock of their own. What an alarm's row and the sentence about it say comes from the ringer.

/** As much as the host takes (desktop/app-bridge/src/clock.rs). */
export const MAX_SENTENCE = 200;
export const MAX_NAME = 60;
export const MAX_TIMER_S = 24 * 60 * 60;

/** In the order of their bits. */
export const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

const DAY = 24 * 60;
const two = (n: number) => String(n).padStart(2, "0");

/** A time of the day, in minutes since midnight, as a field shows it: "19:30", or on a 12-hour clock
 * "7:30", with AM or PM beside the field. */
export function timeText(at: number, h12: boolean): string {
  const hour = Math.floor(at / 60);
  return `${h12 ? hour % 12 || 12 : hour}:${two(at % 60)}`;
}

const TIME = /^(\d{1,2})(?:[:. ]?(\d\d))?\s*(?:([ap])(?:\.?m\.?)?)?$/i;

/** The time that was typed, in minutes since midnight: "7", "730", "7:30", "7.30", "19:30", "7:30 pm".
 * Null when it isn't one, or could be two, as "7:5" could. On a 12-hour clock an hour up to 12 is in
 * the half that is chosen beside the field, unless it says so itself. */
export function readTime(typed: string, h12: boolean, pm: boolean): number | null {
  const m = TIME.exec(typed.trim());
  if (!m) return null;
  const hour = Number(m[1]);
  const minute = Number(m[2] ?? 0);
  const chosen = h12 && hour >= 1 && hour <= 12 ? (pm ? "p" : "a") : "";
  const half = m[3]?.toLowerCase() ?? chosen;
  if (minute > 59 || hour > (half ? 12 : 23) || (half && hour === 0)) return null;
  return (half ? (hour % 12) + (half === "p" ? 12 : 0) : hour) * 60 + minute;
}

/** Whether the caret stands in the hour of a typed time: the arrow keys change what it stands in. */
export function inHour(text: string, caret: number): boolean {
  const m = TIME.exec(text);
  return !m?.[2] || caret <= (m[1] ?? "").length;
}

/** `at`, `by` minutes later or earlier, round midnight. */
export const step = (at: number, by: number) => (at + by + DAY) % DAY;

function clockText(seconds: number): string {
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  return h > 0 ? `${h}:${two(m)}:${two(s)}` : `${m}:${two(s)}`;
}

/** What is left of a timer, with the second that runs counted whole, so "0:00" is when it rings. */
export const leftText = (ms: number) => clockText(Math.ceil(ms / 1000));

/** A stopwatch's time, to the tenth that is over: "1:07.4". */
export const watchText = (ms: number) => `${clockText(Math.floor(ms / 1000))}.${Math.floor(ms / 100) % 10}`;

const SETS = new Map([
  ["", 0],
  ["once", 0],
  ["every day", 0b111_1111],
  ["weekdays", 0b001_1111],
  ["weekends", 0b110_0000],
]);

/** The days the assistant names, as bits: "once", "weekdays", "mon, thu". Null when one isn't a day. */
export function readDays(said: string): number | null {
  const text = said.trim().toLowerCase();
  const set = SETS.get(text);
  if (set !== undefined) return set;
  let days = 0;
  for (const word of text.split(/[\s,]+/).filter((w) => w !== "" && w !== "and")) {
    const day = DAYS.findIndex((d) => word.length >= 3 && d.toLowerCase().startsWith(word.replace(/s$/, "")));
    if (day < 0) return null;
    days |= 1 << day;
  }
  return days;
}
