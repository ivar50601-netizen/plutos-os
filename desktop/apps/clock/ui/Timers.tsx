// The timers that run, and the box a new one is made in.
import type { ClockTimer } from "./gen/ClockTimer";
import { Button } from "@plutos/app/components/Button";
import { leftText, MAX_NAME, MAX_TIMER_S } from "./entry";
import { ems, UndoAdded, useAdded, useNext, Words } from "./parts";
import type { Clock, TimerBox } from "./state";

export function TimerRow({ clock, timer }: { clock: Clock; timer: ClockTimer }) {
  const { id, paused, when, label, length_s } = timer;
  const at = `timer-${id}`;
  const off = clock.view.ringer !== "here";
  const left = paused ? timer.left_ms : Math.max(0, timer.left_ms - Math.max(0, Date.now() - clock.since));
  useNext(paused || left === 0 ? null : left % 1000 || 1000);

  const name = timer.name || label;
  const { row, added } = useAdded(clock, "ring", id, `${name}, ${when}`);
  const stop = { call: "clock_stop_timer", args: { id } } as const;
  // It rings: there is nothing to come back to.
  const onStop = () =>
    left === 0
      ? clock.ask(at, stop, (_, move) => move("new-timer"))
      : clock.remove(at, stop, {
          kind: "timer",
          id,
          place: clock.view.timers.indexOf(timer),
          name,
          word: "Stopped",
          back: { call: "clock_put_back", args: { id } },
        });
  return (
    <li class={added ? "timer added" : "timer"} ref={row}>
      <div class="timer-line">
        <span class="row-words">
          <span class="row-name" dir="auto">
            {name}
          </span>{" "}
          <span class="row-more">{when}</span>
        </span>
        <div class="timer-end">
          {added && <UndoAdded clock={clock} at={at} call={stop} then="new-timer" />}
          {left > 0 && (
            <Button
              busy={off}
              data-at={at}
              data-pap-key={`clock.timer.${id}.pause`}
              aria-label={`${paused ? "Resume" : "Pause"} ${name}`}
              onClick={() => clock.ask(at, { call: paused ? "clock_resume_timer" : "clock_pause_timer", args: { id } })}
            >
              {paused ? "Resume" : "Pause"}
            </Button>
          )}
          <Button busy={off} data-at={left > 0 ? undefined : at} data-pap-key={`clock.timer.${id}.stop`} aria-label={`Stop ${name}`} onClick={onStop}>
            Stop
          </Button>
          <span class="left" role="timer">
            {leftText(left)}
          </span>
        </div>
      </div>
      <div class="bar" aria-hidden="true">
        <div style={{ translate: `${-100 * Math.min(1, left / (length_s * 1000))}% 0` }} />
      </div>
      <Words clock={clock} at={at} />
    </li>
  );
}

/** The lengths that are offered, in minutes. */
const LENGTHS = [1, 5, 10, 15, 30, 60];

const PARTS = [
  { part: "hours", label: "Hours", unit: "h", max: 24, one: "hour" },
  { part: "minutes", label: "Minutes", unit: "min", max: 59, one: "minute" },
  { part: "seconds", label: "Seconds", unit: "s", max: 59, one: "second" },
] as const;

export function NewTimer({ clock, box }: { clock: Clock; box: TimerBox }) {
  const seconds = Number(box.hours) * 3600 + Number(box.minutes) * 60 + Number(box.seconds);
  const change = (part: Partial<TimerBox>) => {
    clock.change(part);
    clock.unsay("box");
  };
  const start = () => {
    if (seconds > 0 && seconds <= MAX_TIMER_S) clock.startTimer(seconds, box.name.trim());
    else {
      clock.refuse("box", seconds > 0 ? "A timer can be 24 hours at most." : "How long? Type it or choose one.");
      clock.focus("box");
    }
  };
  return (
    <form
      class="box"
      aria-label="New timer"
      onSubmit={(e) => {
        e.preventDefault();
        start();
      }}
    >
      <div class="box-line">
        {PARTS.map(({ part, label, unit, max, one }) => (
          <label key={part} class="length">
            <input
              type="text"
              class="box-time"
              inputMode="numeric"
              autocomplete="off"
              data-at={part === "minutes" ? "box" : undefined}
              data-pap-key={`clock.timer.${part}`}
              aria-label={label}
              maxLength={4}
              value={box[part]}
              style={{ width: `${Math.max(0.63, ems(box[part])) + 0.06}em` }}
              onInput={(e) => {
                // A key that isn't a digit does nothing, so what is typed is always a number.
                e.currentTarget.value = e.currentTarget.value.replace(/\D/g, "");
                change({ [part]: e.currentTarget.value });
              }}
              onClick={(e) => e.currentTarget.select()}
              onKeyDown={(e) => {
                const by = e.key === "ArrowUp" ? 1 : e.key === "ArrowDown" ? -1 : 0;
                if (by === 0) return;
                e.preventDefault();
                // Up stops at the largest that is offered, unless more was typed; down at nothing.
                const n = Number(box[part]);
                const to = by > 0 ? Math.min(Math.max(n, max), n + 1) : Math.max(0, n - 1);
                change({ [part]: String(to) });
                clock.speak(`${to} ${to === 1 ? one : label.toLowerCase()}`);
              }}
            />{" "}
            <span aria-hidden="true">{unit}</span>
          </label>
        ))}
      </div>
      <div class="choices lengths" role="group" aria-label="How long">
        {LENGTHS.map((m) => (
          <button
            key={m}
            type="button"
            aria-pressed={seconds === m * 60 ? "true" : "false"}
            data-pap-key={`clock.timer.length.${m}`}
            onClick={() => change({ hours: String(Math.floor(m / 60)), minutes: String(m % 60), seconds: "0" })}
          >
            {m} min
          </button>
        ))}
      </div>
      <input
        type="text"
        class="field"
        data-pap-key="clock.timer.name"
        aria-label="Name"
        placeholder="Name"
        autocomplete="off"
        maxLength={MAX_NAME}
        value={box.name}
        onInput={(e) => change({ name: e.currentTarget.value })}
      />
      <div class="actions">
        <Button primary submit data-at="save" data-pap-key="clock.timer.start">
          Start
        </Button>
        <Button data-pap-key="clock.cancel" onClick={clock.close}>
          Cancel
        </Button>
      </div>
      <Words clock={clock} at="box" />
    </form>
  );
}
