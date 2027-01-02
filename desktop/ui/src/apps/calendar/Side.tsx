// What is beside the days: the chosen day's events, or one of them.
import { useState } from "preact/hooks";
import type { CalendarDetails } from "../../gen/apps/CalendarDetails";
import type { CalendarItem } from "../../gen/apps/CalendarItem";
import { Button } from "@plutos/app/components/Button";
import { dayText, reminderText } from "./days";

interface DayProps {
  day: string;
  today: string;
  events: CalendarItem[];
  onEvent(event: CalendarItem, day: string): void;
  go(at: string): void;
}

export function DayList({ day, today, events, onEvent, go }: DayProps) {
  const onKey = (e: KeyboardEvent, i: number) => {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown" && e.key !== "Escape") return;
    e.preventDefault();
    const to = e.key === "Escape" ? -1 : i + (e.key === "ArrowDown" ? 1 : -1);
    if (to < 0) go(`day ${day}`);
    else if (events[to]) go(`${day} ${events[to].id}`);
  };
  return (
    <section class="side" aria-labelledby="side">
      <h2 id="side">
        {day === today && "Today, "}
        {dayText(day, today)}
      </h2>
      {events.length === 0 && <p class="hint">Nothing on this day.</p>}
      <ul>
        {events.map((e, i) => (
          <li key={e.id}>
            <button type="button" class="row" data-at={`${day} ${e.id}`} onClick={() => onEvent(e, day)} onKeyDown={(key) => onKey(key, i)}>
              <span class="row-title" dir="auto">
                {e.title}
              </span>
              <span class="row-when">{e.when}</span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

interface DetailsProps {
  details: CalendarDetails;
  h12: boolean;
  onChange(once: boolean): void;
  onDelete(once: boolean): void;
  onClose(): void;
  go(at: string): void;
}

export function Details({ details, h12, onChange, onDelete, onClose, go }: DetailsProps) {
  const [asked, setAsked] = useState<"Change" | "Delete" | null>(null);
  const { event, once, when, when_h12, repeats, fixed } = details;
  const act = { Change: onChange, Delete: onDelete };
  const risk = asked === "Delete" ? "delete" : undefined;
  const start = (what: "Change" | "Delete") => {
    if (!once) return act[what](false);
    setAsked(what);
    go("one");
  };
  return (
    <section class="side" aria-labelledby="side">
      <h2 id="side" tabIndex={-1} data-at="event" dir="auto">
        {event.title || "No title"}
      </h2>
      <p>{h12 ? when_h12 : when}</p>
      {repeats && <p class="hint">{repeats}</p>}
      {fixed && <p class="hint">It repeats in a way Calendar can't show yet. Only its first time is shown, and it can't be changed here.</p>}
      {event.place && <p dir="auto">{event.place}</p>}
      {event.reminders.map((before, i) => (
        <p key={i} class="hint">
          Reminder: {reminderText(before, event.all_day, h12)}
        </p>
      ))}
      {event.notes && (
        <p class="notes" dir="auto">
          {event.notes}
        </p>
      )}
      {asked ? (
        <div role="group" aria-labelledby="asked">
          <p id="asked">{asked} only this one, or every one?</p>
          <div class="actions">
            <Button data-at="one" data-pap-risk={risk} onClick={() => act[asked](true)}>
              Only this one
            </Button>
            <Button data-pap-risk={risk} onClick={() => act[asked](false)}>
              Every one
            </Button>
            <Button
              onClick={() => {
                setAsked(null);
                go("event");
              }}
            >
              Cancel
            </Button>
          </div>
        </div>
      ) : (
        <div class="actions">
          {!fixed && (
            <Button primary onClick={() => start("Change")}>
              Change
            </Button>
          )}
          <Button onClick={() => start("Delete")}>Delete</Button>
          <Button onClick={onClose}>Close</Button>
        </div>
      )}
    </section>
  );
}
