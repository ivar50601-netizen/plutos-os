// The box an alarm is changed or made in, where its row is.
import { useLayoutEffect, useRef, useState } from "preact/hooks";
import { Button } from "@plutos/app/components/Button";
import { Segmented } from "@plutos/app/components/Segmented";
import { DAYS, inHour, MAX_NAME, readTime, step, timeText } from "./entry";
import { ems, Switch, Words } from "./parts";
import { type AlarmBox, changed, type Clock, inBox } from "./state";

const NOON = 12 * 60;

/** Without a day of the week. Which day that is comes from the ringer. */
function once(date: string | null | undefined): string {
  if (!date) return "Rings once.";
  return `Rings once, ${date === "Today" || date === "Tomorrow" ? date.toLowerCase() : `on ${date}`}.`;
}

export function Editor({ clock, box }: { clock: Clock; box: AlarmBox }) {
  const { h12, alarms } = clock.view;
  const { at, days, name, on } = inBox(box);
  const [wrong, setWrong] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  /** What the arrow keys just changed stays selected. */
  const part = useRef<"hour" | "minute" | null>(null);

  const typed = box.time?.text ?? null;
  const text = typed ?? (at === null ? "" : timeText(at, h12));
  // The half that was chosen, whatever half-typed times say.
  const pm = typed === null ? (at ?? 0) >= NOON : (box.time?.pm ?? false);
  const there = alarms.some((a) => a.id === box.id);
  const deleted = box.id !== null && !there && !clock.isAsking("box");

  const change = (it: Partial<AlarmBox>) => {
    // Who gives an alarm another time or other days wants it to ring, unless they said otherwise.
    const rings = box.on === undefined && ("time" in it || "days" in it);
    clock.change(rings ? { ...it, on: true } : it);
    clock.unsay("box");
  };
  const setTime = (to: number) => change({ time: { text: null, at: to, pm: to >= NOON } });

  /** Writes out what was typed, once the person is done with it. */
  const tidy = () => {
    if (typed === null) return;
    if (at === null) setWrong(true);
    else setTime(at);
  };

  const onTimeKey = (e: KeyboardEvent) => {
    const by = e.key === "ArrowUp" ? 1 : e.key === "ArrowDown" ? -1 : 0;
    if (by === 0 || at === null) return;
    e.preventDefault();
    const hour = inHour(text, field.current?.selectionStart ?? 0);
    const to = step(at, hour ? by * 60 : by);
    part.current = hour ? "hour" : "minute";
    setTime(to);
    clock.speak(timeText(to, h12) + (h12 ? (to >= NOON ? " PM" : " AM") : ""));
  };
  useLayoutEffect(() => {
    const colon = text.indexOf(":");
    if (part.current === "hour") field.current?.setSelectionRange(0, colon);
    else if (part.current === "minute") field.current?.setSelectionRange(colon + 1, text.length);
    part.current = null;
  });

  let words: string | undefined;
  if (wrong && at === null) words = "That isn't a time. Try 7:30.";
  else if (clock.refusal?.at === "hear") words = clock.refusal.words;
  else if (deleted && clock.refusal?.at !== "box") words = "This alarm was deleted. Save makes it again.";

  const save = () => {
    if (at === null) {
      setWrong(true);
      clock.focus("box");
    } else if (there && !changed(box)) {
      clock.close();
    } else {
      clock.save({ id: there ? box.id : null, hour: Math.floor(at / 60), minute: at % 60, days, name: name.trim(), on });
    }
  };

  const remove = () => {
    const place = alarms.findIndex((a) => a.id === box.id);
    const alarm = alarms[place];
    if (!alarm) return;
    const { id, time } = alarm;
    clock.remove(
      "box",
      { call: "clock_delete_alarm", args: { id } },
      { kind: "alarm", id, place, time, name: alarm.name || alarm.when, word: "Deleted", back: { call: "clock_put_back", args: { id } } },
    );
  };

  return (
    <form
      class="box"
      aria-label={box.id === null ? "New alarm" : "Change this alarm"}
      onSubmit={(e) => {
        e.preventDefault();
        save();
      }}
    >
      <div class="box-line">
        <input
          type="text"
          class="box-time"
          inputMode="numeric"
          autocomplete="off"
          spellcheck={false}
          data-at="box"
          data-pap-key="clock.alarm.time"
          aria-label="Time"
          aria-invalid={wrong && at === null ? "true" : undefined}
          maxLength={10}
          ref={field}
          value={text}
          style={{ width: `${Math.max(2.4, ems(text))}em` }}
          onInput={(e) => {
            const now = e.currentTarget.value;
            change({ time: { text: now, at: readTime(now, h12, pm), pm } });
            setWrong(false);
          }}
          onKeyDown={onTimeKey}
          onBlur={tidy}
        />
        <div class="box-end">
          {h12 && (
            <Segmented
              label="AM or PM"
              options={[
                { value: "am", label: "AM" },
                { value: "pm", label: "PM" },
              ]}
              value={(at === null ? pm : at >= NOON) ? "pm" : "am"}
              onChange={(half) => {
                if (at === null) change({ time: { text, at, pm: half === "pm" } });
                else setTime((at % NOON) + (half === "pm" ? NOON : 0));
              }}
              papKey="clock.alarm.half"
            />
          )}
          <Switch label="Alarm" on={on} papKey="clock.alarm.on" onChange={(want) => change({ on: want })} />
        </div>
      </div>
      <input
        type="text"
        class="field"
        data-pap-key="clock.alarm.name"
        aria-label="Name"
        placeholder="Name"
        autocomplete="off"
        maxLength={MAX_NAME}
        value={name}
        onInput={(e) => change({ name: e.currentTarget.value })}
      />
      <div class="choices" role="group" aria-label="Days">
        {DAYS.map((day, i) => (
          <button
            key={day}
            type="button"
            aria-label={day}
            aria-pressed={days & (1 << i) ? "true" : "false"}
            data-pap-key={`clock.alarm.day.${day.toLowerCase()}`}
            onClick={() => change({ days: days ^ (1 << i) })}
          >
            {day.slice(0, 3)}
          </button>
        ))}
      </div>
      {/* The ringer names the day while it is still to come; another time may ring on another. */}
      {days === 0 && <p class="note">{once(there && box.was && at === box.was.hour * 60 + box.was.minute ? box.was.date : null)}</p>}
      <p class="note">Rings while you're signed in, even when the screen is locked.</p>
      <div class="actions">
        <Button primary submit data-at="save" data-pap-key="clock.alarm.save">
          Save
        </Button>
        <Button data-pap-key="clock.alarm.hear" onClick={() => clock.ask("hear", { call: "clock_hear" })}>
          Hear it
        </Button>
        {there && (
          // The assistant never deletes an alarm.
          <Button data-pap-key="clock.alarm.delete" data-pap-see-only="" onClick={remove}>
            Delete
          </Button>
        )}
        {(!there || changed(box)) && (
          <Button data-pap-key="clock.cancel" onClick={clock.close}>
            Cancel
          </Button>
        )}
      </div>
      <Words clock={clock} at="box" words={words} />
    </form>
  );
}
