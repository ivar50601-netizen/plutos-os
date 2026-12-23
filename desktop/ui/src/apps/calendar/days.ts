// Days as the host has them, "2026-12-23": plain functions, without a clock of their own.
import type { CalendarItem } from "../../gen/apps/CalendarItem";
import { DAYS, timeText } from "../clock/entry";

/** In minutes. */
export const DAY = 24 * 60;
const DAY_MS = DAY * 60_000;
const NOON = DAY / 2;
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

export type Kind = "month" | "week" | "day";

const read = (day: string) => Date.parse(`${day}T00:00:00Z`);
const write = (ms: number) => new Date(ms).toISOString().slice(0, 10);
const year = (day: string) => day.slice(0, 4);
const month = (day: string) => MONTHS[Number(day.slice(5, 7)) - 1] ?? "";
export const date = (day: string) => String(Number(day.slice(8)));

export const addDays = (day: string, by: number) => write(read(day) + by * DAY_MS);
/** The days from `a` to `b`. */
export const apart = (a: string, b: string) => (read(b) - read(a)) / DAY_MS;
/** Monday is 0. */
export const weekday = (day: string) => (new Date(read(day)).getUTCDay() + 6) % 7;

/** The same date `by` months later, or the last one of a shorter month. */
export function addMonths(day: string, by: number): string {
  const at = new Date(read(`${day.slice(0, 8)}01`));
  at.setUTCMonth(at.getUTCMonth() + by);
  const first = write(at.getTime());
  at.setUTCMonth(at.getUTCMonth() + 1);
  const length = apart(first, write(at.getTime()));
  return addDays(first, Math.min(Number(date(day)), length) - 1);
}

/** The days shown around `day`: whole weeks from Monday, or that day alone. */
export function shown(kind: Kind, day: string): string[] {
  if (kind === "day") return [day];
  const start = kind === "week" ? day : `${day.slice(0, 8)}01`;
  const first = addDays(start, -weekday(start));
  const weeks = kind === "week" ? 1 : Math.ceil(apart(first, addMonths(start, 1)) / 7);
  return Array.from({ length: weeks * 7 }, (_, i) => addDays(first, i));
}

export function move(kind: Kind, day: string, by: number): string {
  return kind === "month" ? addMonths(day, by) : addDays(day, kind === "week" ? 7 * by : by);
}

/** Where a key goes from `day`. */
export function moved(e: KeyboardEvent, kind: Kind, day: string): string | null {
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  const by = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7, Home: -weekday(day), End: 6 - weekday(day) }[e.key];
  if (by !== undefined) return addDays(day, by);
  if (e.key !== "PageUp" && e.key !== "PageDown") return null;
  const page = e.key === "PageUp" ? -1 : 1;
  return e.shiftKey ? addMonths(day, 12 * page) : move(kind, day, page);
}

/** "Wednesday 23 December", with the year when it isn't today's. */
export function dayText(day: string, today: string): string {
  const text = `${DAYS[weekday(day)] ?? ""} ${date(day)} ${month(day)}`;
  return year(day) === year(today) ? text : `${text} ${year(day)}`;
}

/** What is shown: "December 2026", "21 to 27 December 2026", "Wednesday 23 December 2026". */
export function title(kind: Kind, day: string): string {
  if (kind === "month") return `${month(day)} ${year(day)}`;
  if (kind === "day") return dayText(day, "");
  const [a, b] = [addDays(day, -weekday(day)), addDays(day, 6 - weekday(day))];
  const from = [date(a), month(a) === month(b) ? "" : ` ${month(a)}`, year(a) === year(b) ? "" : ` ${year(a)}`].join("");
  return `${from} to ${date(b)} ${month(b)} ${year(b)}`;
}

/** "14:30", "2:30 PM". */
export function clock(at: number, h12: boolean): string {
  const text = timeText(at % DAY, h12);
  return h12 ? `${text} ${at % DAY < NOON ? "AM" : "PM"}` : text;
}

/** When a reminder shows, `before` minutes ahead of the start: a whole day starts at its midnight. */
export function reminderText(before: number, allDay: boolean, h12: boolean): string {
  if (allDay) {
    const days = Math.ceil(before / DAY);
    const ahead = days === 0 ? "That day" : days === 1 ? "The day before" : `${days} days before`;
    return `${ahead} at ${clock(days * DAY - before, h12)}`;
  }
  if (before === 0) return "When it starts";
  const [size, unit] = ([[7 * DAY, "week"], [DAY, "day"], [60, "hour"], [1, "minute"]] as const).find(([n]) => before % n === 0) ?? [1, "minute"];
  return `${before / size} ${unit}${before === size ? "" : "s"} before`;
}

export const on = (events: CalendarItem[], day: string) => events.filter((e) => e.first <= day && day <= e.last);

/** The shortest that has room for its title. */
const SHORT = 30;

export interface Placed {
  event: CalendarItem;
  from: number;
  to: number;
  /** Which of the `lanes` beside each other it is in. */
  lane: number;
  lanes: number;
}

/** The events with a time on `day`, side by side where they overlap. */
export function placed(events: CalendarItem[], day: string): Placed[] {
  const out: Placed[] = [];
  let together: Placed[] = [];
  for (const event of on(events, day).filter((e) => !e.all_day)) {
    const from = Math.min(event.first === day ? event.start : 0, DAY - SHORT);
    const to = Math.max(event.last === day ? event.end : DAY, from + SHORT);
    if (together.every((p) => p.to <= from)) together = [];
    const taken = together.filter((p) => p.to > from).map((p) => p.lane);
    let lane = 0;
    while (taken.includes(lane)) lane++;
    const it = { event, from, to, lane, lanes: 1 };
    together.push(it);
    const lanes = Math.max(...together.map((p) => p.lane)) + 1;
    for (const p of together) p.lanes = lanes;
    out.push(it);
  }
  return out;
}
