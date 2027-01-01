// What Calendar's host says in its tests: Wednesday 23 December 2026, 14:32.
import type { CalendarDetails } from "../src/gen/apps/CalendarDetails";
import type { CalendarDraft } from "../src/gen/apps/CalendarDraft";
import type { CalendarItem } from "../src/gen/apps/CalendarItem";
import type { CalendarView } from "../src/gen/apps/CalendarView";

const clock = (at: number) => `${Math.floor(at / 60) % 24}:${String(at % 60).padStart(2, "0")}`;

export const timed = (title: string, day: string, start: number, end: number): CalendarItem => ({
  id: `c/${day}/${title}`,
  title,
  all_day: false,
  first: day,
  last: day,
  start,
  end,
  time: clock(start),
  when: `${clock(start)} to ${clock(end)}`,
});

const TRIP: CalendarItem = { ...timed("Trip to Goa", "2026-12-22", 0, 1440), all_day: true, last: "2026-12-24", time: "", when: "All day, until Thursday 24 December" };
export const EVENTS = [TRIP, timed("Lunch with Asha", "2026-12-23", 780, 870), timed("Physics lab", "2026-12-23", 840, 960), timed("Piano", "2026-12-23", 1080, 1110)];

const ZONE = "Asia/Kolkata";
export const VIEW: CalendarView = { today: "2026-12-23", now: 872, h12: false, zone: ZONE, events: EVENTS };

/** Piano, which began a week earlier. */
export const DRAFT: CalendarDraft = {
  title: "Piano",
  all_day: false,
  first: "2026-12-16",
  last: "2026-12-16",
  start: 1080,
  end: 1110,
  place: "Music school",
  notes: "Bring the blue book",
  repeat: "weekly",
  until: null,
  reminders: [10],
  zone: ZONE,
};
export const DETAILS: CalendarDetails = {
  when: "Wednesday 23 December, 18:00 to 18:30",
  when_h12: "Wednesday 23 December, 6:00 PM to 6:30 PM",
  repeats: "Every week",
  fixed: false,
  event: DRAFT,
  once: { ...DRAFT, first: "2026-12-23", last: "2026-12-23", repeat: "never" },
};

export const REPLIES = {
  calendar_view: VIEW,
  calendar_event: DETAILS,
  calendar_save: { id: EVENTS[3]!.id, day: "2026-12-23" },
  calendar_delete: null,
  calendar_put_back: null,
  calendar_opened: null,
  calendar_kept: null,
  calendar_keep: null,
  calendar_import: {
    message: "Add 12 events to your calendar? 2 events couldn't be read.",
    events: [
      { title: "New Year's Day", when: "Friday 1 January 2027, all day", when_h12: "Friday 1 January 2027, all day" },
      { title: "Team lunch", when: "Tuesday 5 January 2027, 12:30 to 13:30", when_h12: "Tuesday 5 January 2027, 12:30 PM to 1:30 PM" },
    ],
    more: 10,
    adds: 12,
  },
  calendar_add: { message: "Added 12 events. 2 events couldn't be read.", added: 12, day: "2027-01-05" },
  calendar_take_back: null,
};
