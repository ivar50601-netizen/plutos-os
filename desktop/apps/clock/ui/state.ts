// What Clock's pages know and do. The ringer keeps the alarms and timers, and the host the stopwatch
// and the cities: the page shows the last view it was sent and asks for changes. A change is there
// when the next view has it, which comes before the answer to the call or after it.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { ClockCall } from "./gen/ClockCall";
import type { ClockAlarm } from "./gen/ClockAlarm";
import type { ClockEvent } from "./gen/ClockEvent";
import type { ClockHalf } from "./gen/ClockHalf";
import type { ClockMadeReply } from "./gen/ClockMadeReply";
import type { ClockSaidReply } from "./gen/ClockSaidReply";
import type { ClockWhich } from "./gen/ClockWhich";
import type { ClockView } from "./gen/ClockView";
import { call as appCall, onAppMenu, onHostEvent } from "@plutos/app/appbridge";
import type { AppApi } from "@plutos/app";
import { focusWhenHere } from "@plutos/app/frame/keyboard";

export const ALARMS = 0;
export const STOPWATCH = 1;
export const WORLD = 2;

/** An alarm that is being changed or made. Only what the person changed is here: the rest follows the
 * alarm, whoever changes that. */
export interface AlarmBox {
  kind: "alarm";
  /** Null for a new one. */
  id: number | null;
  /** The alarm, as it last was. */
  was: ClockAlarm | null;
  /** `text` is what is typed, until it is written out as a time; `at` is the time it says, in minutes
   * since midnight, or null; `pm` is the chosen half of the day. */
  time?: { text: string | null; at: number | null; pm: boolean };
  days?: number;
  name?: string;
  on?: boolean;
}

/** A timer that is being made, as it is typed. */
export interface TimerBox {
  kind: "timer";
  hours: string;
  minutes: string;
  seconds: string;
  name: string;
}

export type Box = AlarmBox | TimerBox;

export const NEW_ALARM: AlarmBox = { kind: "alarm", id: null, was: null };
export const NEW_TIMER: TimerBox = { kind: "timer", hours: "0", minutes: "10", seconds: "0", name: "" };

const FRESH = { hour: 7, minute: 0, days: 0, name: "", on: true };

/** What an alarm's box shows. */
export function inBox({ was, time, days, name, on }: AlarmBox) {
  const a = was ?? FRESH;
  return { at: time ? time.at : a.hour * 60 + a.minute, days: days ?? a.days, name: name ?? a.name, on: on ?? a.on };
}

/** Whether closing the box would lose something. */
export function changed(box: Box): boolean {
  const before: Box = box.kind === "timer" ? NEW_TIMER : { kind: "alarm", id: box.id, was: box.was };
  const shown = (b: Box) => JSON.stringify(b.kind === "timer" ? [b.hours, b.minutes, b.seconds, b.name] : inBox(b));
  return shown(box) !== shown(before);
}

/** What is kept with the window: a hidden Clock loses its page after a while. */
interface Kept {
  page: number;
  /** What is typed in the line. */
  line: string;
  box: Box | null;
  /** What is typed to find a city. */
  city: string;
}

/** Another number for another shape: what an older Clock kept is left alone then. */
const SHAPE = 1;
const EMPTY: Kept = { page: ALARMS, line: "", box: null, city: "" };
const written = (kept: Kept) => JSON.stringify({ shape: SHAPE, ...kept });

function restore(state: string | null): Kept {
  if (state === null) return EMPTY;
  try {
    const { shape, ...kept } = JSON.parse(state) as Kept & { shape: number };
    return shape === SHAPE ? kept : EMPTY;
  } catch {
    return EMPTY;
  }
}

/** What was just taken away, standing where it was until something else is done. */
export interface Gone {
  kind: "alarm" | "timer" | "city";
  id: number;
  place: number;
  time?: string;
  name: string;
  /** "Deleted", "Stopped" or "Removed". */
  word: string;
  /** What brings it back. */
  back: ClockCall;
}

/** The last thing that can be taken back. It stays until the next change, not a few seconds. */
interface Undo {
  gone?: Gone;
  /** What was just added, and the sentence that did it. */
  added?: { kind: "ring" | "city"; id: number; said: string | null };
}

/** The calls that change an alarm, a timer or the cities. */
const CHANGES = /^clock_(say|set_alarm|switch_alarm|delete_alarm|(start|pause|resume|stop)_timer|put_back|add_city|remove_city)$/;

/** The ringer brings back what was taken away for ten minutes. */
const UNDO_MS = 10 * 60 * 1000;

const wordsOf = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** What is shown when the host doesn't even say what it has. */
const nothing = (sentence: string): ClockView => ({
  time: "",
  date: "",
  h12: false,
  ringer: "gone",
  sentence,
  warn: false,
  alarms: [],
  timers: [],
  stopwatch: { runs: false, elapsed_ms: 0, laps: [] },
  cities: [],
});

/** `list`, with what was just taken from it where it was. */
export function withGone<T extends { id: number }>(list: T[], kind: Gone["kind"], gone?: Gone): (T | Gone)[] {
  if (gone?.kind !== kind) return list;
  const rows: (T | Gone)[] = list.filter((row) => row.id !== gone.id);
  rows.splice(gone.place, 0, gone);
  return rows;
}

export function useClock(app: AppApi) {
  const [seen, setSeen] = useState<{ view: ClockView; since: number } | null>(null);
  /** The alarm the window was opened for. The host gives it once, so it is kept until it can be opened. */
  const launched = (app.launch as { alarm?: number | null } | null)?.alarm ?? null;
  const [kept, setKept] = useState(() => {
    const k = restore(app.restored);
    return launched === null ? k : { ...k, page: ALARMS };
  });
  const [undo, setUndo] = useState<Undo>({});
  const [refusal, setRefusal] = useState<{ at: string; words: string } | null>(null);
  /** The question about the half of the day for a typed hour that could be either, and the
   * sentence it is about. Nothing is set until it is answered. */
  const [which, setWhich] = useState<(ClockWhich & { text: string }) | null>(null);
  const [toOpen, setToOpen] = useState(launched);
  const [spoken, setSpoken] = useState({ count: 0, words: "" });
  /** Where a call is on its way from. */
  const asking = useRef(new Set<string>());
  /** The `data-at` that gets the keyboard as soon as it is there. When Clock opens that is the line at
   * the bottom, where an alarm can be typed at once. */
  const keyboard = useRef<string | null>(kept.page === ALARMS ? (kept.box ? "box" : "line") : kept.page === WORLD ? "city" : "page");
  /** The one that has it. */
  const holder = useRef<string | null>(null);
  /** Counts the boxes that were opened and closed: an answer closes only the box that asked. */
  const boxes = useRef(0);
  const now = useRef({ kept, view: seen?.view });
  now.current = { kept, view: seen?.view };

  const keep = (change: Partial<Kept> | ((k: Kept) => Partial<Kept>)) =>
    setKept((k) => ({ ...k, ...(typeof change === "function" ? change(k) : change) }));
  const setBox = (box: Box | null) => {
    boxes.current += 1;
    keep({ box });
  };
  const focus = (at: string) => {
    keyboard.current = at;
    keep({});
  };
  const speak = (words: string) => setSpoken(({ count }) => ({ count: count + 1, words }));

  const take = (view: ClockView) => {
    now.current = { ...now.current, view };
    setSeen({ view, since: Date.now() });
    setKept((k) => {
      const { box } = k;
      if (box?.kind !== "alarm") return k;
      const was = view.alarms.find((a) => a.id === box.id);
      return was ? { ...k, box: { ...box, was } } : k;
    });
  };

  /** Asks the host for a change. What it refuses with is said at `at`, and a second press there waits
   * for the first one's answer (`key`, when another thing asked from there needn't wait). `then` gets
   * the answer, which can come seconds later, and `move`, which gives the keyboard to a `data-at`
   * unless the person has taken it somewhere else meanwhile. */
  const ask = (at: string, call: ClockCall, then: (reply: unknown, move: (to: string) => void) => void = () => undefined, key = at) => {
    if (asking.current.has(key)) return;
    asking.current.add(key);
    setRefusal(null);
    const from = document.activeElement;
    const move = (to: string) => {
      const here = document.activeElement;
      if (here === from || !here || here === document.body) focus(to);
    };
    void appCall<ClockCall>(call)
      .then(
        (reply) => {
          // What could be taken back stays until the next change, which may bring its own.
          if (CHANGES.test(call.call)) setUndo({});
          then(reply, move);
        },
        (e: unknown) => setRefusal({ at, words: wordsOf(e) }),
      )
      .finally(() => asking.current.delete(key));
  };

  const show = (page: number) => {
    if (page === now.current.kept.page) return;
    keep({ page });
    setRefusal(null);
    keyboard.current = "page";
  };

  const open = (box: Box) => {
    const { kept: k, view } = now.current;
    show(ALARMS);
    if (view?.ringer === "gone") return;
    if (k.box && changed(k.box)) {
      const same = k.box.kind === box.kind && (box.kind === "timer" || (k.box as AlarmBox).id === box.id);
      if (!same) setRefusal({ at: "box", words: "Save or cancel this one first." });
      focus(same ? "box" : "save");
      return;
    }
    setBox(box);
    setRefusal(null);
    focus("box");
  };

  const openAlarm = (alarm: ClockAlarm) => open({ kind: "alarm", id: alarm.id, was: alarm });

  const change = (part: Partial<AlarmBox> | Partial<TimerBox>) =>
    setKept((k) => (k.box ? { ...k, box: { ...k.box, ...part } as Box } : k));

  const close = () => {
    const { box } = now.current.kept;
    if (!box) return;
    const row = box.kind === "alarm" && now.current.view?.alarms.some((a) => a.id === box.id);
    setBox(null);
    setRefusal(null);
    focus(box.kind === "timer" ? "new-timer" : row ? `alarm-${box.id}` : "new-alarm");
  };

  /** Something new is in its list, or will be in a moment: it is marked there. */
  const added = (kind: "ring" | "city", id: number, said: string | null = null) => setUndo({ added: { kind, id, said } });

  /** The answer to what a box asked closes it, unless another one is open by then. */
  const fromBox = (call: ClockCall, then: (id: number) => void) => {
    const mine = boxes.current;
    ask("box", call, (reply, move) => {
      const { id } = reply as ClockMadeReply;
      then(id);
      if (boxes.current !== mine) return;
      setBox(null);
      move(`${call.call === "clock_start_timer" ? "timer" : "alarm"}-${id}`);
    });
  };

  const save = (args: Extract<ClockCall, { call: "clock_set_alarm" }>["args"]) =>
    fromBox({ call: "clock_set_alarm", args }, (id) => {
      if (args.id === null) added("ring", id);
    });

  const startTimer = (seconds: number, name: string) =>
    fromBox({ call: "clock_start_timer", args: { seconds, name } }, (id) => added("ring", id));

  /** Does what the line says. `half` answers the question about the half of the day. */
  const say = (text: string, half?: ClockHalf) =>
    ask("line", { call: "clock_say", args: half ? { text, half } : { text } }, (reply, move) => {
      const { id, which: asked } = reply as ClockSaidReply;
      if (asked) {
        setWhich({ ...asked, text });
        move("which-am");
        return;
      }
      setWhich(null);
      setKept((k) => (k.line.trim() === text ? { ...k, line: "" } : k));
      if (id !== null) added("ring", id, text);
      if (half) move("line");
    });

  /** Takes something away, so that it can come back. */
  const remove = (at: string, call: ClockCall, gone: Gone) => {
    const mine = boxes.current;
    ask(at, call, (_, move) => {
      setUndo({ gone });
      if (at === "box" && boxes.current === mine) setBox(null);
      move("undo");
    });
  };

  const putBack = ({ kind, id, back }: Gone) => ask("undo", back, (_, move) => move(`${kind}-${id}`));

  /** Takes back what was just added, and gives the sentence that did it back to be said again. */
  const takeBack = (at: string, call: ClockCall, then: string) => {
    const said = undo.added?.said;
    ask(at, call, (_, move) => {
      if (said) setKept((k) => (k.line === "" ? { ...k, line: said } : k));
      move(said ? "line" : then);
    });
  };

  useEffect(() => {
    const menu: Record<string, () => void> = {
      "file.new_alarm": () => open(NEW_ALARM),
      "file.new_timer": () => open(NEW_TIMER),
      "view.alarms": () => show(ALARMS),
      "view.stopwatch": () => show(STOPWATCH),
      "view.world": () => show(WORLD),
    };
    const offMenu = onAppMenu((item) => menu[item]?.());
    const offHost = onHostEvent((e) => {
      const event = e as ClockEvent | { event: "tab"; data: { tab: number } } | null;
      if (event?.event === "clock") take(event.data);
      else if (event?.event === "open_alarm") {
        setToOpen(event.data.id);
        show(ALARMS);
      } else if (event?.event === "tab") show(event.data.tab);
    });
    const first = (view: ClockView) => {
      // What came as an event meanwhile is newer.
      if (!now.current.view) take(view);
    };
    appCall<ClockCall>({ call: "clock_state" }).then(
      (view) => first(view as ClockView),
      (e: unknown) => first(nothing(wordsOf(e))),
    );
    return () => {
      offMenu();
      offHost();
    };
  }, []);

  // The alarm the window was asked to open, once the ringer has said which there are: until then the
  // lists are the last ones it told, or none.
  const view = seen?.view;
  useEffect(() => {
    if (toOpen === null || view?.ringer !== "here") return;
    setToOpen(null);
    const alarm = view.alarms.find((a) => a.id === toOpen);
    if (alarm) openAlarm(alarm);
    else {
      show(ALARMS);
      // Said where it can be seen: the line is gone while a box is open.
      setRefusal({ at: now.current.kept.box ? "box" : "line", words: "That alarm isn't there any more." });
    }
  }, [toOpen, view]);

  useEffect(() => {
    void appCall({ call: "app_set_tab", args: { tab: kept.page } }).catch(() => undefined);
  }, [kept.page]);

  const state = written(kept);
  const saved = useRef(state);
  useEffect(() => {
    if (state !== saved.current) app.saveState(state);
    saved.current = state;
  }, [state]);

  useEffect(() => {
    if (!undo.gone && !undo.added) return undefined;
    const id = setTimeout(() => setUndo({}), UNDO_MS);
    return () => clearTimeout(id);
  }, [undo]);

  useLayoutEffect(() => {
    // A row that moved in its list has lost the keyboard, without a blur.
    if (document.activeElement === document.body) {
      keyboard.current ??= holder.current;
      holder.current = null;
    }
    const at = keyboard.current;
    const el = at && [...document.querySelectorAll<HTMLElement>("[data-at]")].find((x) => x.dataset.at === at);
    if (!el) return;
    keyboard.current = null;
    focusWhenHere(el);
    if (at === "box") {
      (el as HTMLInputElement).select();
      // Its buttons too, when it opens low in the list.
      el.closest(".box")?.scrollIntoView({ block: "nearest" });
    }
  });

  return {
    /** The last view, and when it came. */
    seen,
    kept,
    undo,
    refusal,
    spoken,
    keep,
    speak,
    focus,
    ask,
    show,
    open,
    openAlarm,
    change,
    close,
    added,
    save,
    startTimer,
    say,
    remove,
    putBack,
    takeBack,
    /** Words for what the page itself can't take. */
    refuse: (at: string, words: string) => setRefusal({ at, words }),
    which,
    /** The person types again: what was said about it goes. */
    unsay: (at: string) => {
      setRefusal((r) => (r?.at === at ? null : r));
      if (at === "line") setWhich(null);
    },
    isAsking: (at: string) => asking.current.has(at),
    /** Something has the keyboard now: nothing that is still to come takes it. */
    onFocus: (e: FocusEvent) => {
      keyboard.current = null;
      holder.current = (e.target as HTMLElement).dataset.at ?? null;
    },
    onBlur: () => {
      holder.current = null;
    },
  };
}

/** What every page is given, once there is a view. */
export type Clock = Omit<ReturnType<typeof useClock>, "seen"> & { view: ClockView; since: number };
