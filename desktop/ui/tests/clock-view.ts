// What Clock shows in its drawings, for its tests.
import type { ClockView } from "../../apps/clock/ui/gen/ClockView";
import type { MockClock } from "./harness";

const VIEW: ClockView = {
  time: "21:48",
  date: "Thursday 17 December",
  h12: false,
  ringer: "here",
  sentence: "Next alarm in 9 hours 12 minutes. Keep the lid open.",
  warn: false,
  alarms: [
    { id: 1, hour: 7, minute: 0, time: "7:00", when: "Weekdays", days: 0b001_1111, date: null, name: "Wake up", on: true },
    { id: 2, hour: 8, minute: 30, time: "8:30", when: "Saturday and Sunday", days: 0b110_0000, date: null, name: "Yoga", on: true },
    { id: 3, hour: 13, minute: 45, time: "13:45", when: "Tomorrow", days: 0, date: "Tomorrow", name: "Call the bank", on: true },
    { id: 4, hour: 17, minute: 0, time: "17:00", when: "Monday and Thursday", days: 0b000_1001, date: null, name: "Water the plants", on: false },
  ],
  timers: [{ id: 5, name: "Rice", label: "10 minute timer", when: "Ready at 21:56", paused: false, length_s: 600, left_ms: 462_000 }],
  stopwatch: { runs: true, elapsed_ms: 67_400, laps: [22_300, 24_100] },
  cities: [
    { id: 11, name: "London", time: "16:18", apart: "5 hours 30 minutes behind you" },
    { id: 12, name: "New York", time: "11:18", apart: "10 hours 30 minutes behind you" },
    { id: 13, name: "Sydney", time: "3:18", apart: "Tomorrow, 5 hours 30 minutes ahead of you" },
  ],
};

const PLACES = [
  { id: 11, name: "London", country: "United Kingdom" },
  { id: 12, name: "New York", country: "United States" },
  { id: 14, name: "London", country: "Canada" },
  { id: 15, name: "Lisbon", country: "Portugal" },
  { id: 16, name: "Lima", country: "Peru" },
];

/** The drawings' Clock, but for `change`. */
export const clockWith = (change: Partial<ClockView> = {}): MockClock => structuredClone({ view: { ...VIEW, ...change }, places: PLACES });

/** The same on a 12-hour clock. */
export const twelve = (change: Partial<ClockView> = {}): MockClock =>
  clockWith({
    h12: true,
    time: "9:48 PM",
    alarms: VIEW.alarms.map((a) => ({ ...a, time: `${a.hour % 12 || 12}:${String(a.minute).padStart(2, "0")} ${a.hour < 12 ? "AM" : "PM"}` })),
    cities: VIEW.cities.map((c, i) => ({ ...c, time: ["4:18 PM", "11:18 AM", "3:18 AM"][i] ?? c.time })),
    ...change,
  });
