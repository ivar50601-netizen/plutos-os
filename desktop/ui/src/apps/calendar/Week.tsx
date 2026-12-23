// A week, or one day, by the hour.
import { useLayoutEffect, useRef } from "preact/hooks";
import type { CalendarItem } from "../../gen/apps/CalendarItem";
import { DAYS } from "../clock/entry";
import { clock, date, DAY, dayText, type Kind, moved, on, placed, weekday } from "./days";
import { dayName } from "./Month";

const HOURS = Array.from({ length: 24 }, (_, hour) => hour);
/** What is in sight at first, when there is nothing earlier. */
const MORNING = 8 * 60;

interface Props {
  kind: Kind;
  days: string[];
  day: string;
  today: string;
  now: number;
  h12: boolean;
  events: CalendarItem[];
  /** The events are those of these days. */
  ready: boolean;
  onMove(day: string): void;
  onNew(day: string, start?: number): void;
  onEvent(event: CalendarItem, day: string): void;
  go(at: string): void;
}

export function Week({ kind, days, day, today, now, h12, events, ready, onMove, onNew, onEvent, go }: Props) {
  const root = useRef<HTMLDivElement>(null);
  const hours = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const el = hours.current;
    if (!el || !ready) return;
    const starts = days.flatMap((d) => placed(events, d).map((p) => p.from));
    const first = days.includes(today) ? now - 60 : Math.min(MORNING, ...starts);
    el.scrollTop = (el.scrollHeight * first) / DAY;
  }, [days[0], days.length, ready]);

  const onKey = (e: KeyboardEvent) => {
    const el = e.target as HTMLElement;
    if (el === hours.current) return;
    const here = el.dataset.day ?? day;
    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      const rows = [...(root.current?.querySelectorAll<HTMLElement>("[data-day]") ?? [])].filter((row) => row.dataset.day === here);
      const to = rows.indexOf(el) + (e.key === "ArrowDown" ? 1 : -1);
      if (to < 0) go(`day ${here}`);
      else rows[to]?.focus();
    } else {
      const to = moved(e, kind, here);
      if (!to) return;
      onMove(to);
    }
    e.preventDefault();
  };

  const button = (event: CalendarItem, d: string) => ({
    type: "button" as const,
    "data-at": `${d} ${event.id}`,
    "data-day": d,
    tabIndex: d === day ? 0 : -1,
    "aria-label": `${event.title}, ${event.when}`,
    onClick: () => onEvent(event, d),
  });
  const whole = days.map((d) => on(events, d).filter((e) => e.all_day));

  return (
    <div class="week" ref={root} style={{ "--days": String(days.length) }} onKeyDown={onKey}>
      <div class="heads" role="group" aria-label="Days">
        {days.map((d) => (
          <button
            key={d}
            type="button"
            class="head"
            data-at={`day ${d}`}
            tabIndex={d === day ? 0 : -1}
            aria-label={dayName(d, today, on(events, d).length)}
            aria-current={d === today ? "date" : undefined}
            aria-pressed={d === day ? "true" : "false"}
            onClick={() => onMove(d)}
          >
            {(DAYS[weekday(d)] ?? "").slice(0, 3)} <span class="date">{date(d)}</span>
          </button>
        ))}
      </div>
      {whole.some((all) => all.length > 0) && (
        <div class="wholes">
          <span aria-hidden="true">All day</span>
          {days.map((d, i) => (
            <div key={d} role={whole[i]?.length ? "group" : undefined} aria-label={whole[i]?.length ? `${dayText(d, today)}, all day` : undefined}>
              {whole[i]?.map((e) => (
                <button key={e.id} {...button(e, d)} class="chip whole">
                  <span dir="auto">{e.title}</span>
                </button>
              ))}
            </div>
          ))}
        </div>
      )}
      <div class="hours" ref={hours} role="group" aria-label="Hours" tabIndex={0}>
        <div aria-hidden="true">
          {HOURS.map((hour) => (
            <span key={hour}>{hour === 0 ? "" : clock(hour * 60, h12).replace(":00 ", " ")}</span>
          ))}
        </div>
        {days.map((d) => (
          <div
            key={d}
            class="column"
            role="group"
            aria-label={dayText(d, today)}
            onClick={(e) => {
              if (e.target !== e.currentTarget) return;
              onNew(d, Math.floor((e.offsetY / e.currentTarget.clientHeight) * 48) * 30);
            }}
          >
            {placed(events, d).map(({ event, from, to, lane, lanes }) => (
              <button
                key={event.id}
                {...button(event, d)}
                class="block"
                style={{
                  "--from": String(from / 60),
                  "--long": String((to - from) / 60),
                  "--lane": String(lane),
                  "--lanes": String(lanes),
                  "--lines": String(Math.floor((to - from) / 23)),
                }}
              >
                <span>
                  <span dir="auto">{event.title}</span> {event.first === d && <span class="chip-time">{event.time}</span>}
                </span>
              </button>
            ))}
            {d === today && <div class="now" style={{ "--from": String(now / 60) }} />}
          </div>
        ))}
      </div>
    </div>
  );
}
