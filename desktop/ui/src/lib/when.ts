// When something was changed, the way Files and Notes write it beside a name:
// the time today, then "Yesterday", then the day of the week, and the date
// for anything older. All by the person's own clock.

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

const time = (d: Date): string => `${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`;
/** Its day as a number: one more is the next day, also when the clocks change. */
const day = (d: Date): number => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86_400_000;

/** `at` (Unix seconds) in a word or two: "9:32", "Yesterday", "Monday",
 * "2 Dec", "2 Dec 2025". A folder says "Today", not a time. */
export function near(at: number, folder = false): string {
  const d = new Date(at * 1000);
  const now = new Date();
  const ago = day(now) - day(d);
  if (ago === 0) return folder ? "Today" : time(d);
  if (ago === 1) return "Yesterday";
  if (ago > 1 && ago < 7) return DAYS[d.getDay()]!;
  const date = `${d.getDate()} ${MONTHS[d.getMonth()]}`;
  return d.getFullYear() === now.getFullYear() ? date : `${date} ${d.getFullYear()}`;
}

/** `at` (Unix seconds) in full: "17 Dec 2026, 9:32". */
export function exact(at: number): string {
  const d = new Date(at * 1000);
  return `${d.getDate()} ${MONTHS[d.getMonth()]} ${d.getFullYear()}, ${time(d)}`;
}
