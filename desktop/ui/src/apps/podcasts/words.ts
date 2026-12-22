export const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

const two = (n: number): string => String(n).padStart(2, "0");

/** "0:07", "12:03", "1:02:03". */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  return h > 0 ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

const some = (n: number, one: string): string => `${n} ${one}${n === 1 ? "" : "s"}`;

/** "1 hour 2 minutes 3 seconds", for a screen reader. */
export function spoken(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const parts = [
    [Math.floor(s / 3600), "hour"],
    [Math.floor(s / 60) % 60, "minute"],
    [s % 60, "second"],
  ] as const;
  const said = parts.filter(([n]) => n > 0).map(([n, one]) => some(n, one));
  return said.length > 0 ? said.join(" ") : "0 seconds";
}

/** "45 min", "1 h 5 min", and never nothing. */
export function minutes(seconds: number): string {
  const m = Math.max(1, Math.round(seconds / 60));
  if (m < 60) return `${m} min`;
  return m % 60 === 0 ? `${m / 60} h` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** "Today", "Yesterday", "14 January", "14 January 2025". */
export function day(unix: number, now = new Date()): string {
  const d = new Date(unix * 1000);
  const start = (t: Date) => new Date(t.getFullYear(), t.getMonth(), t.getDate()).getTime();
  const ago = Math.round((start(now) - start(d)) / 86_400_000);
  if (ago === 0) return "Today";
  if (ago === 1) return "Yesterday";
  const year = d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" as const };
  return d.toLocaleDateString([], { day: "numeric", month: "long", ...year });
}

/** What came of opening a list of shows. */
export function imported(r: { added: number; already: number; skipped: number }): string {
  const parts = [r.added === 0 ? "No show was added." : `${some(r.added, "show")} added.`];
  if (r.already > 0) parts.push(`You already follow ${r.already === 1 ? "1 of them" : `${r.already} of them`}.`);
  if (r.skipped > 0) parts.push(r.skipped === 1 ? "1 line isn't a show." : `${r.skipped} lines aren't shows.`);
  return parts.join(" ");
}
