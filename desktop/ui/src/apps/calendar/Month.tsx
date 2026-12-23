// A month: the large one with its events, and the small one that a day of the form is chosen in.
import type { ComponentChildren } from "preact";
import type { CalendarItem } from "../../gen/apps/CalendarItem";
import { Button } from "@plutos/app/components/Button";
import { DAYS } from "../clock/entry";
import { date, dayText, type Kind, moved, on, shown, title } from "./days";

/** What has room in a day. */
const LINES = 3;

interface Props {
  day: string;
  today: string;
  /** What `data-at` calls a day. */
  at: string;
  /** None: the small one. */
  events?: CalendarItem[];
  onMove(day: string): void;
  onPick(day: string): void;
  onEnter(day: string): void;
  onNew?(day: string): void;
  onEvent?(event: CalendarItem, day: string): void;
}

/** "Wednesday 23 December, today, 2 events". */
export function dayName(day: string, today: string, events: number): string {
  const has = events === 0 ? "" : events === 1 ? ", 1 event" : `, ${events} events`;
  return `${dayText(day, today)}${day === today ? ", today" : ""}${has}`;
}

/** Turns the page, with what is between the two arrows. */
export function Turn({ kind, onTurn, children }: { kind: Kind; onTurn(by: number): void; children?: ComponentChildren }) {
  const arrow = (path: string) => (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d={path} />
    </svg>
  );
  return (
    <div class="turn">
      <Button aria-label={`Previous ${kind}`} onClick={() => onTurn(-1)}>
        {arrow("M15 5l-7 7 7 7")}
      </Button>
      {children}
      <Button aria-label={`Next ${kind}`} onClick={() => onTurn(1)}>
        {arrow("M9 5l7 7-7 7")}
      </Button>
    </div>
  );
}

function Lines({ day, events, onEvent }: { day: string; events: CalendarItem[]; onEvent?(event: CalendarItem, day: string): void }) {
  const fit = events.length > LINES ? LINES - 1 : LINES;
  return (
    // The day's name says how many there are, and its list has them.
    <div aria-hidden="true">
      {events.slice(0, fit).map((e) => (
        <button
          key={e.id}
          type="button"
          class={e.all_day ? "chip whole" : "chip"}
          tabIndex={-1}
          onMouseDown={(click) => click.preventDefault()}
          onClick={(click) => {
            click.stopPropagation();
            onEvent?.(e, day);
          }}
        >
          {e.first === day && e.time && <span class="chip-time">{e.time}</span>}
          <span dir="auto">{e.title}</span>
        </button>
      ))}
      {events.length > fit && <span class="more">+{events.length - fit} more</span>}
    </div>
  );
}

export function Month({ day, today, at, events, onMove, onPick, onEnter, onNew, onEvent }: Props) {
  const days = shown("month", day);
  const weeks = days.filter((_, i) => i % 7 === 0).map((_, i) => days.slice(i * 7, i * 7 + 7));
  const onKey = (e: KeyboardEvent) => {
    const to = moved(e, "month", day);
    if (to) onMove(to);
    else if (e.key === "Enter" || e.key === " ") onEnter(day);
    else return;
    e.preventDefault();
  };
  return (
    <table class={events ? "month" : "month small"} role="grid" aria-label={title("month", day)} onKeyDown={onKey}>
      <thead>
        <tr>
          {DAYS.map((name) => (
            <th key={name} scope="col" aria-label={name}>
              {name.slice(0, events ? 3 : 2)}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {weeks.map((week) => (
          <tr key={week[0]}>
            {week.map((d) => {
              const here = on(events ?? [], d);
              const chosen = d === day;
              return (
                <td
                  key={d}
                  role="gridcell"
                  class={d.slice(0, 7) === day.slice(0, 7) ? undefined : "other"}
                  aria-selected={chosen ? "true" : "false"}
                  onClick={() => onPick(d)}
                  onDblClick={() => onNew?.(d)}
                >
                  <button
                    type="button"
                    class="date"
                    data-at={`${at} ${d}`}
                    tabIndex={chosen ? 0 : -1}
                    aria-label={dayName(d, today, here.length)}
                    aria-current={d === today ? "date" : undefined}
                  >
                    {date(d)}
                  </button>
                  {here.length > 0 && <Lines day={d} events={here} onEvent={onEvent} />}
                </td>
              );
            })}
          </tr>
        ))}
      </tbody>
    </table>
  );
}
