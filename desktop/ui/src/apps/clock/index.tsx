// Clock: alarms and timers, the stopwatch, and
// the time in other cities. The bar above the page, with the names of the three pages, is the
// window's own: the host is told which page shows, and tells which one was chosen there.
import { useEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { ClockMadeReply } from "../../gen/apps/ClockMadeReply";
import { followContrast } from "../../lib/a11y";
import { appCall, onHostEvent } from "../../lib/appbridge";
import { registerVerb, type VerbResult } from "../../lib/pap/verbs";
import { type AppApi, startApp } from "../_shell";
import { done, refused, startPap } from "../_shell/pap";
import { Alarms } from "./Alarms";
import "./clock.css";
import { MAX_TIMER_S, readDays, readTime } from "./entry";
import { ALARMS, NEW_ALARM, STOPWATCH, useClock } from "./state";
import { Stopwatch } from "./Stopwatch";
import { World } from "./World";

function Clock({ app }: { app: AppApi }) {
  const { seen, ...clock } = useClock(app);

  /** What the assistant asks for. A new alarm or timer is marked in its list, but the page and the
   * keyboard stay where the person has them. */
  const ring = async (call: AppCall): Promise<VerbResult> => {
    try {
      const made = (await appCall(call)) as ClockMadeReply | null;
      if (made) clock.added("ring", made.id);
      return done();
    } catch (e) {
      return refused(e instanceof Error ? e.message : String(e));
    }
  };
  const setAlarm = async (time: string, on: string, name: string): Promise<VerbResult> => {
    const at = readTime(time, false, false);
    const days = readDays(on);
    if (at === null) return refused("That isn't a time. Give it as 7:30 or 19:30.");
    if (days === null) return refused("Those aren't days. Give them as “once”, “weekdays”, “every day” or “mon, thu”.");
    return ring({ call: "clock_set_alarm", args: { id: null, hour: Math.floor(at / 60), minute: at % 60, days, name: name.trim(), on: true } });
  };
  const startTimer = async (minutes: number, name: string): Promise<VerbResult> => {
    const seconds = Math.round(minutes * 60);
    if (!(seconds > 0 && seconds <= MAX_TIMER_S)) return refused("A timer can be 24 hours at most, and not nothing.");
    return ring({ call: "clock_start_timer", args: { seconds, name: name.trim() } });
  };
  const switchAlarm = async (id: number, on: boolean): Promise<VerbResult> =>
    seen?.view.alarms.some((a) => a.id === id)
      ? ring({ call: "clock_switch_alarm", args: { id, on } })
      : refused("There is no such alarm. Its number is in its key: clock.alarm.<number>.");

  const verbs = useRef({ setAlarm, startTimer, switchAlarm });
  verbs.current = { setAlarm, startTimer, switchAlarm };
  useEffect(() => {
    startPap();
    const off = [
      registerVerb(
        {
          id: "clock.set_alarm",
          label: "Set alarm",
          params: [
            { name: "time", kind: "string" },
            { name: "days", kind: "string" },
            { name: "name", kind: "string" },
          ],
          risk: "change",
          undo: "none",
        },
        (p) => verbs.current.setAlarm(p.time as string, p.days as string, p.name as string),
      ),
      registerVerb(
        {
          id: "clock.start_timer",
          label: "Start timer",
          params: [
            { name: "minutes", kind: "number" },
            { name: "name", kind: "string" },
          ],
          risk: "change",
          undo: "none",
        },
        (p) => verbs.current.startTimer(p.minutes as number, p.name as string),
      ),
      registerVerb(
        {
          id: "clock.switch_alarm",
          label: "Switch alarm",
          params: [
            { name: "alarm", kind: "number" },
            { name: "on", kind: "boolean" },
          ],
          risk: "change",
          undo: "none",
        },
        (p) => verbs.current.switchAlarm(p.alarm as number, p.on as boolean),
      ),
    ];
    return () => off.forEach((stop) => stop());
    // Once: a verb reads the latest state through the ref.
  }, []);

  /** The keyboard moves with Tab, so where it is has to be seen. */
  const [tabbing, setTabbing] = useState(false);
  const { page, box } = clock.kept;
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Tab") setTabbing(true);
    if (e.key === "Escape" && box && page === ALARMS) clock.close();
    else if (e.key === "n" && (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey) clock.open(NEW_ALARM);
    else return;
    e.preventDefault();
  };
  const keys = useRef(onKey);
  keys.current = onKey;
  useEffect(() => {
    const listen = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  if (!seen) return null;
  const Shown = page === ALARMS ? Alarms : page === STOPWATCH ? Stopwatch : World;
  const classes = ["clock", seen.view.h12 ? "h12" : "", tabbing ? "tabbing" : ""].filter(Boolean).join(" ");
  return (
    <main class={classes} onFocusCapture={clock.onFocus} onBlurCapture={clock.onBlur} onPointerDown={() => setTabbing(false)}>
      <Shown clock={{ ...clock, ...seen }} />
      <p class="sr-only" role="status">
        <span key={clock.spoken.count}>{clock.spoken.words}</span>
      </p>
    </main>
  );
}

// The host says {"event":"contrast","data":{"high":true}} when the page is ready, and at each change.
const contrast = followContrast();
onHostEvent((e) => {
  const event = e as { event?: unknown; data?: { high?: unknown } } | null;
  if (event?.event === "contrast") contrast(event.data?.high === true);
});
startApp((app) => <Clock app={app} />);
