// The form an event is made or changed in.
import { useLayoutEffect, useRef, useState } from "preact/hooks";
import type { CalendarDraft } from "../../gen/apps/CalendarDraft";
import type { CalendarRepeat } from "../../gen/apps/CalendarRepeat";
import { Button } from "@plutos/app/components/Button";
import { inHour, readTime, step } from "../clock/entry";
import { Switch } from "../clock/parts";
import { addDays, addMonths, apart, clock, DAY, dayText, reminderText, title } from "./days";
import { Month, Turn } from "./Month";

/** As much as the host takes (desktop/app-bridge/src/calendar.rs). */
const MAX = { title: 500, place: 1000, notes: 12_000 };

const REPEATS: [CalendarRepeat, string][] = [
  ["never", "Doesn't repeat"],
  ["daily", "Every day"],
  ["weekdays", "Every weekday"],
  ["weekly", "Every week"],
  ["two_weeks", "Every 2 weeks"],
  ["monthly", "Every month"],
  ["yearly", "Every year"],
];
/** The reminders to choose from, in minutes before the start. */
const TIMED = [0, 5, 10, 15, 30, 60, 120, DAY, 7 * DAY];
const WHOLE = [DAY - 18 * 60, DAY - 9 * 60, 2 * DAY - 9 * 60, 7 * DAY - 9 * 60];

export interface Editing {
  /** Which form: it stays the same one when what it says is saved. */
  n: number;
  id: string | null;
  /** Only one of those it repeats. */
  once: boolean;
  /** How it repeats, in words. */
  repeats: string;
  draft: CalendarDraft;
  was: CalendarDraft;
}

/** A new event, an hour long. */
export function fresh(day: string, start: number, zone: string): CalendarDraft {
  return {
    title: "",
    all_day: false,
    first: day,
    last: day,
    start,
    end: Math.min(start + 60, DAY),
    place: "",
    notes: "",
    repeat: "never",
    until: null,
    reminders: [10],
    zone,
  };
}

interface TimeProps {
  name: string;
  label: string;
  value: number;
  h12: boolean;
  bad: boolean;
  /** Null: what is typed isn't a time. */
  onTime(at: number | null): void;
}

function TimeField({ name, label, value, h12, bad, onTime }: TimeProps) {
  const [typed, setTyped] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  /** Where an arrow key found the caret: it stays there. */
  const caret = useRef<number | null>(null);
  const text = typed ?? clock(value, h12);
  useLayoutEffect(() => {
    if (caret.current !== null) field.current?.setSelectionRange(caret.current, caret.current);
    caret.current = null;
  });
  return (
    <input
      type="text"
      class="field time"
      autocomplete="off"
      spellcheck={false}
      maxLength={10}
      data-at={name}
      aria-label={label}
      aria-invalid={bad ? "true" : undefined}
      ref={field}
      value={text}
      onInput={(e) => {
        const now = e.currentTarget.value;
        setTyped(now);
        onTime(readTime(now, h12, value % DAY >= DAY / 2));
      }}
      onKeyDown={(e) => {
        const by = e.key === "ArrowUp" ? 1 : e.key === "ArrowDown" ? -1 : 0;
        if (by === 0 || bad) return;
        e.preventDefault();
        caret.current = e.currentTarget.selectionStart ?? 0;
        setTyped(null);
        onTime(step(value % DAY, by * (inHour(text, caret.current) ? 60 : 5)));
      }}
      onBlur={() => {
        if (!bad) setTyped(null);
      }}
    />
  );
}

interface DayProps {
  name: string;
  label: string;
  /** Null: `none` is shown. */
  value: string | null;
  none?: string;
  today: string;
  /** Where the choice starts when there is none. */
  near: string;
  open: boolean;
  onOpen(name: string | null): void;
  onDay(day: string): void;
  go(at: string): void;
}

function DayField({ name, label, value, none, today, near, open, onOpen, onDay, go }: DayProps) {
  const [at, setAt] = useState(near);
  const text = value === null ? (none ?? "") : dayText(value, today);
  const short = value === null ? text : text.replace(/[A-Z][a-z]+/g, (word) => word.slice(0, 3));
  const close = () => {
    onOpen(null);
    go(name);
  };
  const choose = (day: string) => {
    onDay(day);
    close();
  };
  return (
    <>
      <button
        type="button"
        class="field"
        data-at={name}
        aria-label={`${label}: ${text}`}
        aria-expanded={open ? "true" : "false"}
        onClick={() => {
          if (open) return close();
          setAt(value ?? near);
          onOpen(name);
          go(`pick ${value ?? near}`);
        }}
      >
        {short}
      </button>
      {open && (
        <div
          class="picker"
          role="group"
          aria-label={`${label}: choose a day`}
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            e.preventDefault();
            e.stopPropagation();
            close();
          }}
        >
          <div class="picker-top">
            <span aria-live="polite">{title("month", at)}</span>
            <Turn kind="month" onTurn={(by) => setAt(addMonths(at, by))} />
          </div>
          <Month
            at="pick"
            day={at}
            today={today}
            onMove={(day) => {
              setAt(day);
              go(`pick ${day}`);
            }}
            onPick={choose}
            onEnter={choose}
          />
        </div>
      )}
    </>
  );
}

interface Props {
  form: Editing;
  today: string;
  h12: boolean;
  /** Where the computer is now. */
  zone: string;
  /** What the host refused. */
  error: string;
  onChange(draft: CalendarDraft): void;
  onSave(): void;
  onClose(): void;
  go(at: string): void;
}

export function Form({ form, today, h12, zone, error, onChange, onSave, onClose, go }: Props) {
  const { id, once, repeats, draft, was } = form;
  const [picking, setPicking] = useState<string | null>(null);
  /** The fields with something in them that isn't a time. */
  const [bad, setBad] = useState<string[]>([]);
  /** Whether the person is done with the field that was typed in. */
  const [left, setLeft] = useState(false);
  const set = (to: Partial<CalendarDraft>) => onChange({ ...draft, ...to });

  const startsAt = (first: string, start: number) => {
    const length = apart(draft.first, draft.last) * DAY + draft.end - draft.start;
    if (length < 0) return set({ first, start });
    // The end moves along. One at midnight is still on the day before.
    const days = Math.max(0, Math.ceil((start + length) / DAY) - 1);
    set({ first, start, last: addDays(first, days), end: start + length - days * DAY });
  };
  const endsAt = (end: number) => set({ end: end === 0 && draft.start > 0 && draft.first === draft.last ? DAY : end });
  const typedTime = (name: string, at: number | null, then: (at: number) => void) => {
    setLeft(false);
    setBad([...bad.filter((b) => b !== name), ...(at === null ? [name] : [])]);
    if (at !== null) then(at);
  };
  const wholeDay = (all_day: boolean) => {
    const times = !all_day && draft.start === 0 && draft.end === DAY ? { start: 9 * 60, end: 10 * 60 } : {};
    setBad([]);
    set({ all_day, ...times, reminders: draft.reminders.length === 0 ? [] : [all_day ? DAY - 9 * 60 : 10] });
  };

  const tooLong = draft.notes.length > MAX.notes;
  const wrong = bad[0] ?? (tooLong ? "notes" : null);
  const submit = (e: Event) => {
    e.preventDefault();
    setLeft(true);
    if (wrong) go(wrong);
    else onSave();
  };
  const words = !left || !wrong ? error : wrong === "notes" ? "These notes are too long for Calendar. Make them shorter." : "That isn't a time. Try 7:30.";

  const reminders = [[], ...(draft.all_day ? WHOLE : TIMED).map((before) => [before])];
  const its = JSON.stringify(was.reminders);
  if (was.all_day === draft.all_day && !reminders.some((r) => JSON.stringify(r) === its)) reminders.push(was.reminders);
  const days = { today, onOpen: setPicking, go };

  return (
    <form
      class="side form"
      aria-labelledby="side"
      onSubmit={submit}
      onFocusOut={(e) => {
        // Words that came up in the middle of a click on Save would move it away.
        if (!(e.relatedTarget as Element | null)?.closest(".foot")) setLeft(true);
      }}
    >
      <div class="fields">
        <h2 id="side">{id === null ? "New event" : once ? "Change only this one" : repeats ? "Change every one" : "Change event"}</h2>
        {!once && repeats && <p class="hint">This is the first one. The others follow it.</p>}
        <input
          type="text"
          class="field"
          data-at="title"
          aria-label="Title"
          placeholder="Title"
          autocomplete="off"
          maxLength={MAX.title}
          value={draft.title}
          onInput={(e) => set({ title: e.currentTarget.value })}
        />
        <div class="line">
          <span>All day</span>
          <Switch label="All day" on={draft.all_day} onChange={wholeDay} />
        </div>
        <div class="line">
          <span>Starts</span>
          <div>
            <DayField {...days} name="first" label="Starts on" value={draft.first} near={draft.first} open={picking === "first"} onDay={(first) => startsAt(first, draft.start)} />
            {!draft.all_day && (
              <TimeField name="start" label="Starts at" value={draft.start} h12={h12} bad={bad.includes("start")} onTime={(at) => typedTime("start", at, (start) => startsAt(draft.first, start))} />
            )}
          </div>
        </div>
        <div class="line">
          <span>Ends</span>
          <div>
            <DayField {...days} name="last" label="Ends on" value={draft.last} near={draft.last} open={picking === "last"} onDay={(last) => set({ last })} />
            {!draft.all_day && <TimeField name="end" label="Ends at" value={draft.end} h12={h12} bad={bad.includes("end")} onTime={(at) => typedTime("end", at, endsAt)} />}
          </div>
        </div>
        {!draft.all_day && draft.zone !== "" && draft.zone !== zone && <p class="hint">These times are in the time zone {draft.zone}.</p>}
        {!once && (
          <div class="line">
            <label for="repeats">Repeats</label>
            <select
              id="repeats"
              class="field"
              value={draft.repeat}
              onChange={(e) => {
                const repeat = e.currentTarget.value as CalendarRepeat;
                set({ repeat, until: repeat === "never" ? null : draft.until });
              }}
            >
              {[...REPEATS, ...(was.repeat === "other" ? [["other", repeats] as const] : [])].map(([value, text]) => (
                <option key={value} value={value}>
                  {text}
                </option>
              ))}
            </select>
          </div>
        )}
        {!once && draft.repeat !== "never" && (
          <div class="line">
            <span>Until</span>
            <div>
              <DayField {...days} name="until" label="Repeats until" value={draft.until} none="No last day" near={draft.last} open={picking === "until"} onDay={(until) => set({ until })} />
              {draft.until !== null && (
                <Button
                  aria-label="Remove the last day"
                  onClick={() => {
                    set({ until: null });
                    go("until");
                  }}
                >
                  Remove
                </Button>
              )}
            </div>
          </div>
        )}
        <div class="line">
          <label for="reminder">Reminder</label>
          <select id="reminder" class="field" value={JSON.stringify(draft.reminders)} onChange={(e) => set({ reminders: JSON.parse(e.currentTarget.value) as number[] })}>
            {reminders.map((all) => (
              <option key={JSON.stringify(all)} value={JSON.stringify(all)}>
                {all.length === 0 ? "None" : all.map((before) => reminderText(before, draft.all_day, h12)).join(", ")}
              </option>
            ))}
          </select>
        </div>
        <input
          type="text"
          class="field"
          aria-label="Place"
          placeholder="Place"
          autocomplete="off"
          maxLength={MAX.place}
          value={draft.place}
          onInput={(e) => set({ place: e.currentTarget.value })}
        />
        <textarea class="field" data-at="notes" aria-label="Notes" placeholder="Notes" rows={4} value={draft.notes} onInput={(e) => set({ notes: e.currentTarget.value })} />
      </div>
      <div class="foot">
        <p class="error" role="alert">
          {words}
        </p>
        <div class="actions">
          <Button primary submit>
            Save
          </Button>
          <Button onClick={onClose}>Cancel</Button>
        </div>
      </div>
    </form>
  );
}
