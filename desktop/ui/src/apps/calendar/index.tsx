// Calendar: the month, the week or the day, and beside it the chosen day's events, one of them, or a form.
import { useEffect, useLayoutEffect, useReducer, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { CalendarDetails } from "../../gen/apps/CalendarDetails";
import type { CalendarImported } from "../../gen/apps/CalendarImported";
import type { CalendarItem } from "../../gen/apps/CalendarItem";
import type { CalendarKept } from "../../gen/apps/CalendarKept";
import type { CalendarPreview } from "../../gen/apps/CalendarPreview";
import type { CalendarSaved } from "../../gen/apps/CalendarSaved";
import type { CalendarView } from "../../gen/apps/CalendarView";
import { followContrast } from "../../lib/a11y";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { Icon } from "@plutos/app/components/Icon";
import { Segmented } from "@plutos/app/components/Segmented";
import { type AppApi, startApp } from "@plutos/app";
import "./calendar.css";
import { DAY, type Kind, move, on, shown, title } from "./days";
import { type Editing, Form, fresh } from "./Form";
import { Month, Turn } from "./Month";
import { DayList, Details } from "./Side";
import { Week } from "./Week";

const NOTE_MS = 10_000;
/** What is typed is on the disk at most this much later. */
const KEEP_MS = 300;

/** What comes back with the window. */
interface Kept {
  kind: Kind;
  /** Null: today, whichever day that is. */
  day: string | null;
}

interface Open {
  id: string;
  at: string;
  details: CalendarDetails;
}

interface Note {
  words: string;
  /** Takes back what was done. Where the keyboard goes then, or null when it couldn't. */
  undo?: () => Promise<string | null>;
  /** Until it is closed. */
  stays?: boolean;
  /** A file shown before anything of it is added: its events, and Add. */
  preview?: CalendarPreview;
}

function restore(state: string | null): Kept {
  const kept: Kept = { kind: "month", day: null };
  try {
    return { ...kept, ...(JSON.parse(state ?? "{}") as Partial<Kept>) };
  } catch {
    return kept;
  }
}

const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);
const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** The page's own today, until the host has said which day it is. */
function guess(): string {
  const now = new Date();
  return new Date(now.getTime() - now.getTimezoneOffset() * 60_000).toISOString().slice(0, 10);
}

function Calendar({ app }: { app: AppApi }) {
  const [kept, setKept] = useState(() => restore(app.restored));
  const [seen, setSeen] = useState<(CalendarView & { from: string }) | null>(null);
  const [form, setForm] = useState<Editing | null>(null);
  const [open, setOpen] = useState<Open | null>(null);
  const [note, setNote] = useState<Note | null>(null);
  const [error, setError] = useState("");
  const [lost, setLost] = useState("");
  const [spoken, setSpoken] = useState("");
  const [round, again] = useReducer<number, void>((n) => n + 1, 0);
  const [, draw] = useReducer<number, void>((n) => n + 1, 0);

  const { kind } = kept;
  const today = seen?.today ?? guess();
  const day = kept.day ?? today;
  const days = shown(kind, day);
  const from = days[0] ?? day;
  const keep = (to: Partial<Kept>) => setKept((k) => ({ ...k, ...to }));
  useEffect(() => app.saveState(JSON.stringify(kept)), [kept]);

  /** What is on the page now, for answers that come later. */
  const now = useRef<{ form: Editing | null; open: Open | null }>({ form: null, open: null });
  const look = (to: Open | null) => {
    now.current.open = to;
    setOpen(to);
  };
  const forms = useRef(0);
  const later = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const onDisk = useRef(false);
  const keepForm = () => {
    clearTimeout(later.current);
    later.current = undefined;
    const { form } = now.current;
    const typed = form && !same(form.draft, form.was) ? { id: form.id, once: form.once, draft: form.draft } : null;
    if (!typed && !onDisk.current) return;
    onDisk.current = typed !== null;
    appCall({ call: "calendar_keep", args: { form: typed } }).catch((e: unknown) => {
      if (now.current.form) setError(words(e));
    });
  };
  const fill = (to: Editing | null) => {
    now.current.form = to;
    setForm(to);
    if (to) later.current ??= setTimeout(keepForm, KEEP_MS);
    else keepForm();
  };

  /** What gets the keyboard, by its `data-at`, as soon as it is there. */
  const wanted = useRef<string | null>(null);
  const go = (at: string) => {
    wanted.current = at;
    draw();
  };
  useLayoutEffect(() => {
    if (wanted.current === null) return;
    const el = [...document.querySelectorAll<HTMLElement>("[data-at]")].find((e) => e.dataset.at === wanted.current);
    if (!el) return;
    wanted.current = null;
    el.focus();
  });
  const forget = () => {
    wanted.current = null;
  };

  // ---- what is shown

  useEffect(() => {
    let old = false;
    appCall({ call: "calendar_view", args: { from, days: days.length } }).then(
      (got) => {
        if (old) return;
        setSeen({ ...(got as CalendarView), from });
        setLost("");
      },
      (e: unknown) => {
        if (!old) setLost(words(e));
      },
    );
    return () => {
      old = true;
    };
  }, [from, days.length, round]);

  // Again when the line of the time now moves, or else when the day ends: at most an hour from now, as the
  // computer may sleep meanwhile.
  const line = kind !== "month" && days.includes(today);
  useEffect(() => {
    if (!seen) return undefined;
    const wait = line ? 60_000 - (Date.now() % 60_000) : Math.min(DAY - seen.now, 60) * 60_000;
    const id = setTimeout(() => {
      if (!document.hidden) again();
    }, wait);
    return () => clearTimeout(id);
  }, [seen, line]);

  const heard = useRef((_: unknown) => {});
  useEffect(() => {
    const seen = () => {
      if (!document.hidden) again();
      else if (later.current !== undefined) keepForm();
    };
    const off = onHostEvent((e) => heard.current(e));
    document.addEventListener("visibilitychange", seen);
    window.addEventListener("focus", seen);
    void takeOpened();
    void reopen();
    return () => {
      off();
      document.removeEventListener("visibilitychange", seen);
      window.removeEventListener("focus", seen);
    };
  }, []);
  heard.current = (e) => {
    const { event } = (e ?? {}) as { event?: unknown };
    if (event === "calendar_changed") again();
    if (event === "calendar_opened") void takeOpened();
  };

  const choose = (to: string) => {
    keep({ day: to });
    if (!form) look(null);
    go(`day ${to}`);
  };
  const turn = (by: number) => {
    const to = move(kind, day, by);
    keep({ day: to });
    if (!form) look(null);
    setSpoken(title(kind, to));
  };

  // ---- what is done

  /** Undefined when the host refused; its words are shown. */
  const ask = async <T,>(call: AppCall): Promise<T | undefined> => {
    try {
      const got = (await appCall(call)) as T;
      setError("");
      return got;
    } catch (e) {
      setError(words(e));
      return undefined;
    }
  };
  const busy = useRef(new Set<string>());
  /** One at a time: pressing twice doesn't do it twice. */
  const act = async (name: string, what: () => Promise<void>) => {
    if (busy.current.has(name)) return;
    busy.current.add(name);
    await what();
    busy.current.delete(name);
  };

  /** The form that was open when Calendar was closed. */
  const reopen = async () => {
    // Not with `ask`: that would take away what is said about a file it was opened with.
    const got = (await appCall({ call: "calendar_kept" }).catch((e: unknown) => setError(words(e)))) as CalendarKept | null | undefined;
    if (!got || now.current.form) return;
    onDisk.current = true;
    const { draft } = got;
    fill({ ...got, n: ++forms.current, was: got.was ?? fresh(draft.first, draft.start, draft.zone) });
    go("title");
  };

  const saving = useRef<Promise<void> | null>(null);

  /** Closes the form. What was typed can still be had back. */
  const leave = () => {
    const { form } = now.current;
    if (!form) return;
    fill(null);
    setError("");
    if (same(form.draft, form.was)) return;
    const undo = () => {
      leave();
      fill(form);
      return Promise.resolve("title");
    };
    setNote({ words: "Your changes weren't saved.", undo });
  };
  const close = async () => {
    const was = now.current.form;
    await saving.current;
    if (was && now.current.form?.n !== was.n) return;
    leave();
    const { open } = now.current;
    if (was && open) return go("event");
    look(null);
    go(open?.at ?? `day ${day}`);
  };

  /** A new event: at the next hour today, at nine on any other day, unless a time was pointed at. */
  const add = async (at: string, start?: number) => {
    const next = Math.min(Math.floor((seen?.now ?? 0) / 60) + 1, 23) * 60;
    if (saving.current) await saving.current;
    leave();
    look(null);
    setError("");
    keep({ day: at });
    const draft = fresh(at, start ?? (at === today ? next : 9 * 60), seen?.zone ?? "");
    fill({ n: ++forms.current, id: null, once: false, repeats: "", draft, was: draft });
    go("title");
  };
  const addHere = () => {
    if (form?.id === null) go("title");
    else void add(day);
  };
  const shows = useRef(0);
  const show = async (event: CalendarItem, at: string) => {
    const n = ++shows.current;
    const was = now.current.form;
    const details = await ask<CalendarDetails>({ call: "calendar_event", args: { id: event.id } });
    if (!details) return again();
    if (saving.current) await saving.current;
    // Something else was opened or typed meanwhile.
    if (n !== shows.current || (now.current.form && now.current.form !== was)) return;
    leave();
    keep({ day: at });
    look({ id: event.id, at: `${at} ${event.id}`, details });
    go("event");
  };
  const change = (once: boolean) => {
    if (!open || busy.current.has("delete")) return;
    const { event, once: one, repeats } = open.details;
    const draft = once && one ? one : event;
    fill({ n: ++forms.current, id: open.id, once, repeats, draft, was: draft });
    go("title");
  };
  const save = () => {
    const sent = now.current.form;
    if (!sent || saving.current) return;
    const { n, id, once, draft } = sent;
    if (later.current !== undefined) keepForm();
    const done = async () => {
      const saved = await ask<CalendarSaved>({ call: "calendar_save", args: { id, once, draft } });
      if (!saved) return;
      setNote((note) => (note?.stays ? null : note));
      again();
      const { form } = now.current;
      if (form?.n !== n) return;
      look(null);
      if (!same(form.draft, draft)) {
        // What was typed since is a change to what is saved now.
        return fill({ ...form, id: saved.id, once: false, repeats: once ? "" : form.repeats, was: draft });
      }
      fill(null);
      keep({ day: saved.day });
      go(`${saved.day} ${saved.id}`);
    };
    saving.current = done().finally(() => (saving.current = null));
  };
  const remove = (once: boolean) =>
    act("delete", async () => {
      if (!open) return;
      const { at, details } = open;
      const args = { id: open.id, once };
      if ((await ask({ call: "calendar_delete", args })) === undefined) return;
      again();
      if (now.current.open === open) {
        look(null);
        go(`day ${day}`);
      }
      const undo = async () => ((await ask({ call: "calendar_put_back", args })) === undefined ? null : at);
      setNote({ words: `Deleted: ${details.event.title || "No title"}`, undo });
    });

  const took = (got: CalendarImported | null | undefined) => {
    if (!got) return;
    const to = got.day ?? day;
    const undo = async () => {
      const left = await ask<string | null>({ call: "calendar_take_back" });
      if (left === undefined) return null;
      if (left) setNote({ words: left });
      return `day ${to}`;
    };
    setNote({ words: got.message, undo: got.added > 0 ? undo : undefined, stays: true });
    keep({ day: to });
    again();
    // The Add button is gone: the keyboard goes to Undo.
    if (got.added > 0) go("undo");
  };
  /** A file is shown first: nothing of it is added before Add. */
  const showFile = (got: CalendarPreview | null | undefined) => {
    if (!got) return;
    setNote({ words: got.message, preview: got.adds > 0 ? got : undefined, stays: true });
  };
  const addShown = () => act("add", async () => took(await ask<CalendarImported | null>({ call: "calendar_add" })));
  const takeOpened = async () => showFile(await ask<CalendarPreview | null>({ call: "calendar_opened" }));
  const chooseFile = () => act("import", async () => showFile(await ask<CalendarPreview | null>({ call: "calendar_import" })));

  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!note || note.stays) return undefined;
    const wait = () => {
      if (box.current?.contains(document.activeElement)) id = setTimeout(wait, NOTE_MS);
      else setNote(null);
    };
    let id = setTimeout(wait, NOTE_MS);
    return () => clearTimeout(id);
  }, [note]);
  const undo = () =>
    act("undo", async () => {
      const at = await note?.undo?.();
      if (!at) return;
      setNote((to) => (to === note ? null : to));
      again();
      if (at === "title" || !now.current.form) go(at);
    });

  const keys = useRef((_: KeyboardEvent) => {});
  keys.current = (e) => {
    const typing = e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement;
    const ctrl = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey;
    if (ctrl && e.key === "n") addHere();
    else if (ctrl && e.key === "z" && note?.undo && !typing) void undo();
    else if (e.key === "Escape" && (form || open)) void close();
    else return;
    e.preventDefault();
  };
  useEffect(() => {
    const listen = (e: KeyboardEvent) => keys.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  if (!seen) {
    return lost ? (
      <main class="calendar">
        <p class="error" role="alert">
          {lost}
        </p>
      </main>
    ) : null;
  }
  const { h12, now: time, zone, events } = seen;
  const panel = form || open ? "calendar opened" : "calendar";
  return (
    <main class={panel} onKeyDownCapture={forget} onPointerDownCapture={forget}>
      <header>
        <h1>{title(kind, day)}</h1>
        <Turn kind={kind} onTurn={turn}>
          <Button
            onClick={() => {
              keep({ day: null });
              if (!form) look(null);
              go(`day ${today}`);
            }}
          >
            Today
          </Button>
        </Turn>
        <Segmented
          label="View"
          options={[
            { value: "month", label: "Month" },
            { value: "week", label: "Week" },
            { value: "day", label: "Day" },
          ]}
          value={kind}
          onChange={(to) => keep({ kind: to })}
        />
        <div class="actions">
          <Button onClick={chooseFile}>Import…</Button>
          <Button primary onClick={addHere}>
            New event
          </Button>
        </div>
      </header>
      {(lost || (error && !form)) && (
        <p class="error" role="alert">
          {lost || error}
        </p>
      )}
      <div class="body">
        {kind === "month" ? (
          <div class="months">
            <Month
              at="day"
              day={day}
              today={today}
              events={events}
              onMove={choose}
              onPick={choose}
              onEnter={() => {
                const first = on(events, day)[0];
                if (first) go(`${day} ${first.id}`);
                else void add(day);
              }}
              onNew={add}
              onEvent={show}
            />
          </div>
        ) : (
          <Week kind={kind} days={days} day={day} today={today} now={time} h12={h12} events={events} ready={seen.from === from} onMove={choose} onNew={add} onEvent={show} go={go} />
        )}
        {form ? (
          <Form
            key={form.n}
            form={form}
            today={today}
            h12={h12}
            zone={zone}
            error={error}
            onChange={(draft) => now.current.form && fill({ ...now.current.form, draft })}
            onSave={save}
            onClose={close}
            go={go}
          />
        ) : open ? (
          <Details key={open.at} details={open.details} h12={h12} onChange={change} onDelete={remove} onClose={close} go={go} />
        ) : (
          kind === "month" && <DayList day={day} today={today} events={on(events, day)} onEvent={show} go={go} />
        )}
      </div>
      <div class="note" role="status" ref={box}>
        {note && (
          <div>
            <p>{note.words}</p>
            {note.preview && (
              <ul class="shown" aria-label="Events in the file">
                {note.preview.events.map((e, i) => (
                  <li key={i}>
                    <b>{e.title}</b> {e.when}
                  </li>
                ))}
                {note.preview.more > 0 && <li>And {note.preview.more} more</li>}
              </ul>
            )}
            {note.preview && (
              <Button primary onClick={addShown}>
                Add
              </Button>
            )}
            {note.undo && (
              <Button data-at="undo" onClick={undo}>
                Undo
              </Button>
            )}
            <Button aria-label="Close this message" onClick={() => setNote(null)}>
              <Icon name="close" />
            </Button>
          </div>
        )}
      </div>
      <p class="sr" role="status">
        {spoken}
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
startApp((app) => <Calendar app={app} />, { look: "light" });
