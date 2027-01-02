// The first page: the time, the sentence about the next alarm, the timers and the alarms. The
// ringer writes that sentence, and what each row says about when it rings.
import { useEffect, useState } from "preact/hooks";
import type { ClockAlarm } from "./gen/ClockAlarm";
import { Button } from "@plutos/app/components/Button";
import { Editor } from "./Editor";
import { Figures, GoneRow, Page, RowText, Switch, UndoAdded, useAdded, Words } from "./parts";
import { Say } from "./Say";
import { type Clock, NEW_ALARM, NEW_TIMER, withGone } from "./state";
import { NewTimer, TimerRow } from "./Timers";

/** The sentence under the time, with a dot beside a warning. */
function Sentence({ clock }: { clock: Clock }) {
  const { ringer, warn, sentence } = clock.view;
  const [trying, setTrying] = useState(false);
  const gone = ringer === "gone";
  const state = gone ? "gone" : warn ? "warning" : "fine";
  // It changes with every minute, so it is read out only when it becomes another kind of sentence,
  // and after "Try again" whatever it says.
  const [was, setWas] = useState("fine");
  useEffect(() => {
    if (ringer === "asked") {
      setWas((w) => (w === "gone" ? "asked" : w));
      return;
    }
    if (state !== was) {
      setWas(state);
      clock.speak(sentence);
    }
    if (!trying) return;
    setTrying(false);
    // Its button is gone, and with it the keyboard.
    if (!gone && document.activeElement === document.body) clock.focus("line");
  }, [ringer, state]);
  return (
    <div class="sentence">
      <p>
        {state !== "fine" && <span class="dot" aria-hidden="true" />}
        {sentence}
      </p>
      {(gone || (trying && ringer === "asked")) && (
        <Button
          class="next"
          busy={!gone}
          data-pap-key="clock.try_again"
          onClick={() => {
            setTrying(true);
            clock.ask("again", { call: "clock_try_again" });
          }}
        >
          Try again
        </Button>
      )}
      <Words clock={clock} at="again" />
    </div>
  );
}

function AlarmRow({ clock, alarm }: { clock: Clock; alarm: ClockAlarm }) {
  const { id, time, when, on } = alarm;
  const at = `alarm-${id}`;
  const off = clock.view.ringer !== "here";
  const name = alarm.name || when;
  const { row, added } = useAdded(clock, "ring", id, [time, alarm.name, when].filter(Boolean).join(", "));
  return (
    <li class={["row", on ? "" : "off", added ? "added" : ""].filter(Boolean).join(" ")} ref={row}>
      <button
        type="button"
        class="row-text"
        data-at={at}
        data-pap-key={`clock.alarm.${id}`}
        aria-disabled={off ? "true" : undefined}
        onClick={() => {
          if (!off) clock.openAlarm(alarm);
        }}
      >
        <RowText time={time} name={name} more={alarm.name ? when : undefined} />
      </button>
      {added && <UndoAdded clock={clock} at={at} call={{ call: "clock_delete_alarm", args: { id } }} then="new-alarm" />}
      <Switch
        label={`${time} ${name}`}
        on={on}
        off={off}
        papKey={`clock.switch.${id}`}
        onChange={(want) => clock.ask(at, { call: "clock_switch_alarm", args: { id, on: want } })}
      />
      <Words clock={clock} at={at} />
    </li>
  );
}

export function Alarms({ clock }: { clock: Clock }) {
  const { view, undo } = clock;
  const { box } = clock.kept;
  const here = view.ringer === "here";

  // An alarm that was deleted while it is open keeps its place.
  const alarms = [...view.alarms];
  const was = box?.kind === "alarm" ? box.was : null;
  if (was && !alarms.some((a) => a.id === was.id)) {
    const later = alarms.findIndex((a) => a.hour * 60 + a.minute > was.hour * 60 + was.minute);
    alarms.splice(later < 0 ? alarms.length : later, 0, was);
  }
  const alarmRows = withGone(alarms, "alarm", undo.gone);
  const timerRows = withGone(view.timers, "timer", undo.gone);

  return (
    <Page title="Alarms" foot={box ? null : <Say clock={clock} />}>
      <Figures text={view.time} />
      <Sentence clock={clock} />
      <div class="lists">
        {timerRows.length > 0 && (
          <ul role="list" class="rows" aria-label="Timers">
            {timerRows.map((t) => ("back" in t ? <GoneRow key={t.id} clock={clock} gone={t} /> : <TimerRow key={t.id} clock={clock} timer={t} />))}
          </ul>
        )}
        {alarmRows.length > 0 && (
          <ul role="list" class="rows" aria-label="Alarms">
            {alarmRows.map((a) =>
              "back" in a ? (
                <GoneRow key={a.id} clock={clock} gone={a} />
              ) : box?.kind === "alarm" && box.id === a.id ? (
                <li key={a.id}>
                  <Editor clock={clock} box={box} />
                </li>
              ) : (
                <AlarmRow key={a.id} clock={clock} alarm={a} />
              ),
            )}
          </ul>
        )}
        {box?.kind === "alarm" && box.id === null && <Editor clock={clock} box={box} />}
        {box?.kind === "timer" && <NewTimer clock={clock} box={box} />}
        {!box && view.ringer !== "asked" && (
          <div class="new">
            <Button busy={!here} data-at="new-alarm" data-pap-key="clock.new_alarm" onClick={() => clock.open(NEW_ALARM)}>
              New alarm
            </Button>
            <Button busy={!here} data-at="new-timer" data-pap-key="clock.new_timer" onClick={() => clock.open(NEW_TIMER)}>
              New timer
            </Button>
          </div>
        )}
      </div>
    </Page>
  );
}
