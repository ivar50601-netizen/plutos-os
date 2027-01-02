// The choices of the Power page's timers, and how a stored number becomes one
// of them. Screen-off and lock are stored in seconds (SP3's `idle-*` keys, 0 =
// never); sleep is stored in minutes (0 = never). A stored number that is not
// one of the choices (set from a terminal, say) is shown as "Custom: N minutes"
// (or seconds, under a minute) and is kept until the person picks something else.

export interface Choice {
  /** What the select shows. */
  label: string;
  /** What is stored: seconds or minutes, by the timer. */
  value: number;
}

const minutes = (n: number): Choice => ({
  label: n === 1 ? "1 minute" : `${n} minutes`,
  value: n,
});

const NEVER = { label: "Never", value: 0 } as const;

/** Screen off: minutes on the page, seconds in the key. */
export const SCREEN_OFF_CHOICES: Choice[] = [1, 2, 5, 10, 15, 30]
  .map((m) => ({ label: minutes(m).label, value: m * 60 }))
  .concat([NEVER]);

/**
 * Lock after the screen is off, in seconds. "Right away" is one second: 0
 * means never in the key, and one second is as near to "as the screen goes
 * off" as the idle engine can be asked.
 */
export const RIGHT_AWAY_SECONDS = 1;
export const LOCK_CHOICES: Choice[] = [
  { label: "Right away", value: RIGHT_AWAY_SECONDS },
  { label: "1 minute", value: 60 },
  { label: "5 minutes", value: 300 },
  { label: "15 minutes", value: 900 },
  NEVER,
];

/** Sleep, in minutes. */
export const SLEEP_CHOICES: Choice[] = [5, 10, 15, 30, 60, 120].map(minutes).concat([NEVER]);

/** "1.5" for 90 seconds, "2" for 120: at most one decimal. */
function minuteWords(m: number): string {
  const r = Math.round(m * 10) / 10;
  return String(r);
}

/** What a stored number outside the choices is called: seconds under a
 * minute, else minutes, and "1 minute" or "1 second" for exactly one. */
export function customLabel(value: number, unit: "seconds" | "minutes"): string {
  if (unit === "seconds" && value < 60) return `Custom: ${value} ${value === 1 ? "second" : "seconds"}`;
  const m = minuteWords(unit === "seconds" ? value / 60 : value);
  return `Custom: ${m} ${m === "1" ? "minute" : "minutes"}`;
}

export interface Option {
  label: string;
  value: number;
  custom?: boolean;
}

/** The select's options: the choices, plus the stored value when it is not one. */
export function optionsFor(
  choices: Choice[],
  stored: number | undefined,
  unit: "seconds" | "minutes",
): Option[] {
  if (stored === undefined || choices.some((c) => c.value === stored)) return choices;
  return [{ label: customLabel(stored, unit), value: stored, custom: true }, ...choices];
}
