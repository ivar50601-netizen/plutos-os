// Contacts: everyone on the left, and beside them one person, the form, the duplicates, or who
// is in a file.
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { AppCall } from "../../gen/apps/AppCall";
import type { ContactForm } from "../../gen/apps/ContactForm";
import type { ContactView } from "../../gen/apps/ContactView";
import type { ContactsDone } from "../../gen/apps/ContactsDone";
import type { ContactsEvent } from "../../gen/apps/ContactsEvent";
import type { ContactsPreview } from "../../gen/apps/ContactsPreview";
import type { ContactsSame } from "../../gen/apps/ContactsSame";
import type { ContactsView } from "../../gen/apps/ContactsView";
import { appCall, onHostEvent } from "@plutos/app/appbridge";
import { Button } from "@plutos/app/components/Button";
import { type AppApi, startApp } from "@plutos/app";
import { Duplicates } from "./Duplicates";
import { blank, changed, Form, lean } from "./Form";
import { List } from "./List";
import { Person } from "./Person";
import { Preview } from "./Preview";
import "./contacts.css";

/** What is typed is kept at most this often. */
const DRAFT_EVERY_MS = 300;
/** How long what was done is shown, with Undo. */
const SAID_MS = 10_000;
/** Anything quicker isn't worth a word. */
const SLOW_MS = 400;
const MAX_QUERY = 200;

type Pane =
  | { kind: "none" }
  | { kind: "person"; view: ContactView }
  | { kind: "form"; key: number; was: ContactForm; start: ContactForm; hint: string | null; back: ContactView | null }
  | { kind: "same"; groups: ContactsSame[] }
  | { kind: "file"; file: ContactsPreview; back: ContactView | null };

interface Said {
  words: string;
  undo: (() => void) | null;
  /** Too much to read in ten seconds. */
  stays?: boolean;
  /** Only until the file that waits is shown. */
  waits?: boolean;
}

const words = (e: unknown): string => (e instanceof Error ? e.message : String(e));
const writing = (el: EventTarget | null): boolean => el instanceof Element && el.matches("input:not([type=checkbox]), textarea, select");
const count = (n: number): string => (n === 1 ? "1 person" : `${n} people`);

/** Who was shown when Contacts was last open. */
function lastShown(state: string | null): string | null {
  try {
    const s = JSON.parse(state ?? "null") as { id?: unknown } | null;
    return typeof s?.id === "string" ? s.id : null;
  } catch {
    return null;
  }
}

function Toast({ said, onGone }: { said: Said; onGone(): void }) {
  const el = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (said.stays) return;
    // Not while somebody is on it.
    const timer = window.setInterval(() => {
      if (!el.current?.matches(":hover, :focus-within")) onGone();
    }, SAID_MS);
    return () => window.clearInterval(timer);
  }, [said]);
  return (
    <div ref={el} class="toast">
      <p dir="auto">{said.words}</p>
      {said.undo && (
        <Button id="undo" onClick={said.undo}>
          Undo
        </Button>
      )}
      {said.stays && (
        <Button
          onClick={() => {
            onGone();
            document.getElementById("search")?.focus();
          }}
        >
          Close
        </Button>
      )}
    </div>
  );
}

function Contacts({ app }: { app: AppApi }) {
  const [list, setList] = useState<ContactsView | null>(null);
  const [query, setQuery] = useState("");
  const [pane, setPane] = useState<Pane>({ kind: "none" });
  const [said, setSaid] = useState<Said | null>(null);
  const [slow, setSlow] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  /** What is on the page now, for what comes back later. */
  const now = useRef({ query, pane });
  /** The open form as typed so far. */
  const typed = useRef<{ form: ContactForm; was: ContactForm } | null>(null);
  const draft = useRef<number | undefined>(undefined);
  const saving = useRef(false);
  const [locked, setLocked] = useState(false);
  const picking = useRef(false);
  const merging = useRef(false);
  /** How many changes are being made. */
  const changing = useRef(0);
  const forms = useRef(0);
  /** Opens the form that was dropped last again. */
  const dropped = useRef<(() => void) | null>(null);
  /** A file that is shown once nobody is being written. */
  const waiting = useRef<ContactsPreview | null>(null);
  /** The id of what gets the keyboard once it is drawn. */
  const next = useRef<string | null>(null);

  useLayoutEffect(() => {
    const el = next.current === null ? null : document.getElementById(next.current);
    if (!el) return;
    next.current = null;
    el.focus();
  });

  const drop = () => {
    window.clearTimeout(draft.current);
    draft.current = undefined;
    void ask({ call: "contacts_draft", args: { person: null } });
  };

  const show = (to: Pane, focus: string | null = null) => {
    if (draft.current !== undefined) drop();
    typed.current = to.kind === "form" ? { form: to.start, was: to.was } : null;
    now.current.pane = to;
    next.current = focus;
    setPane(to);
  };

  const id = pane.kind === "person" ? pane.view.id : null;
  useEffect(() => {
    if (list) app.saveState(JSON.stringify({ id }));
  }, [id]);

  /** The host's answer, or null once the page says why there is none. */
  const ask = async <T,>(call: AppCall): Promise<T | null> => {
    try {
      return (await appCall(call)) as T;
    } catch (e) {
      setError(words(e));
      return null;
    }
  };

  const search = async (q: string) => {
    now.current.query = q;
    setQuery(q);
    const found = await ask<ContactsView>({ call: "contacts_list", args: { query: q } });
    if (found && now.current.query === q) setList(found);
    return found;
  };
  const refresh = () => search(now.current.query);

  /** Something is typed that isn't saved. */
  const dirty = (): boolean => typed.current !== null && changed(typed.current.form, typed.current.was);

  /** Whether an answer asked for at `was` may still change the pane. */
  const yields = (was: Pane): boolean => {
    const { pane } = now.current;
    return !dirty() && (pane === was || (pane.kind !== "form" && pane.kind !== "file"));
  };

  /** False while there is: Save gets the keyboard then. */
  const free = (): boolean => {
    if (saving.current) return false;
    setError(null);
    if (!dirty()) return true;
    setError("Save or cancel this person first.");
    document.getElementById("save")?.focus();
    return false;
  };

  const open = async (id: string, focus: string | null = null, was = now.current.pane) => {
    const view = await ask<ContactView>({ call: "contacts_get", args: { id } });
    if (yields(was)) show(view ? { kind: "person", view } : { kind: "none" }, view ? focus : "new-person");
    if (!view) void refresh();
  };

  const choose = (id: string, focus: string | null = null) => {
    if (free()) void open(id, focus);
  };

  /** Opens the first one found, once what is typed has been looked for. */
  const first = async (q: string) => {
    const found = await search(q);
    const top = found?.people[0];
    if (top) choose(top.id, "person-name");
  };

  const keep = () => {
    window.clearTimeout(draft.current);
    draft.current = undefined;
    const t = typed.current;
    if (!t) return;
    const person = dirty() ? lean(t.form, t.was) : null;
    void ask({ call: "contacts_draft", args: { person } });
  };

  const onType = (form: ContactForm) => {
    if (!typed.current || saving.current) return;
    typed.current.form = form;
    draft.current ??= window.setTimeout(keep, DRAFT_EVERY_MS);
  };

  const fill = (was: ContactForm, start: ContactForm, back: ContactView | null, hint: string | null = null) =>
    show({ kind: "form", key: ++forms.current, was, start, hint, back }, "first-name");
  const edit = (was: ContactForm, back: ContactView | null) => {
    if (free()) fill(was, was, back);
  };
  const add = () => {
    const { pane } = now.current;
    edit(blank(), pane.kind === "person" ? pane.view : pane.kind === "form" ? pane.back : null);
  };

  const save = async (form: ContactForm) => {
    const t = typed.current;
    if (!t || saving.current) return;
    if (form.id !== null && !changed(form, t.was)) return cancel();
    setError(null);
    if (draft.current !== undefined) keep();
    saving.current = true;
    setLocked(true);
    await change("Saving…", { call: "contacts_save", args: { person: lean(form, t.was) } }, async (done) => {
      if (done.show === null) return;
      typed.current = null;
      say(done);
      await search(form.id === null ? "" : now.current.query);
      await open(done.show, "person-name");
    });
    saving.current = false;
    setLocked(false);
    showWaiting();
  };

  const cancel = () => {
    const { pane } = now.current;
    const t = typed.current;
    if (pane.kind !== "form" || !t || saving.current) return;
    setError(null);
    if (dirty()) {
      drop();
      const again = () => {
        if (!free()) return;
        dropped.current = null;
        setSaid(null);
        const shown = now.current.pane;
        if (shown.kind === "file") waiting.current = shown.file;
        fill(pane.was, t.form, pane.back);
        keep();
      };
      dropped.current = again;
      setSaid({ words: "Your changes were dropped.", undo: again });
    }
    if (pane.back) show({ kind: "person", view: pane.back }, "edit");
    else show({ kind: "none" }, "new-person");
  };

  const say = (done: ContactsDone, stays = false) => {
    if (done.undo) dropped.current = null;
    setSaid({ words: done.message, undo: done.undo ? () => void undo() : null, stays });
  };

  const wait = async <T,>(what: string, call: AppCall): Promise<T | null> => {
    const timer = window.setTimeout(() => setSlow(what), SLOW_MS);
    const done = await ask<T>(call);
    window.clearTimeout(timer);
    setSlow(null);
    return done;
  };

  /** Makes a change, then shows it with `after`. No other one is taken back meanwhile. */
  const change = async (what: string, call: AppCall, after: (done: ContactsDone) => Promise<void> | void) => {
    changing.current++;
    const done = await wait<ContactsDone>(what, call);
    if (done) await after(done);
    changing.current--;
  };

  const undo = async () => {
    if (changing.current > 0 || !free()) return;
    const was = now.current.pane;
    await change("Undoing…", { call: "contacts_undo" }, async (done) => {
      say(done);
      await refresh();
      if (!yields(was)) return;
      const { pane } = now.current;
      if (pane.kind === "same") return same();
      if (done.show !== null) return open(done.show, "person-name", was);
      // Who was shown may be who went.
      const still = pane.kind === "person" && (await appCall({ call: "contacts_get", args: { id: pane.view.id } }).catch(() => null));
      if (now.current.pane !== pane || dirty()) return;
      if (still) show(pane, "person-name");
      else show({ kind: "none" }, "new-person");
    });
  };

  const remove = async (id: string) => {
    setError(null);
    const was = now.current.pane;
    await change("Deleting…", { call: "contacts_delete", args: { id } }, async (done) => {
      if (now.current.pane === was) show({ kind: "none" }, "undo");
      say(done);
      await refresh();
    });
  };

  /** Shows who is in a file. Nobody is added before Add. */
  const showFile = (file: ContactsPreview) => {
    if (file.adds === 0) return setSaid({ words: file.message, undo: null, stays: true });
    if (saving.current || dirty()) {
      waiting.current = file;
      return setSaid({ words: `${file.from} is shown once you save or cancel this person.`, undo: null, stays: true, waits: true });
    }
    waiting.current = null;
    setError(null);
    setSaid((s) => (s?.waits ? null : s));
    const { pane } = now.current;
    const back = pane.kind === "person" ? pane.view : pane.kind === "form" || pane.kind === "file" ? pane.back : null;
    show({ kind: "file", file, back }, "file-title");
  };
  const showWaiting = () => {
    const file = waiting.current;
    if (file && !saving.current && !dirty()) showFile(file);
  };
  // However a form was left.
  useEffect(() => {
    if (pane.kind !== "form") showWaiting();
  }, [pane]);

  const read = async (call: "contacts_import" | "contacts_opened") => {
    const file = await wait<ContactsPreview>("Reading the file…", { call });
    if (file) showFile(file);
  };

  const addShown = async (id: string) => {
    if (changing.current > 0) return;
    setError(null);
    const was = now.current.pane;
    await change("Adding…", { call: "contacts_add", args: { id } }, async (done) => {
      say(done, true);
      const none: Pane = { kind: "none" };
      if (now.current.pane === was) show(none, done.undo ? "undo" : "new-person");
      await search("");
      if (now.current.pane.kind === "same") await same();
      // Something else may have been opened meanwhile.
      else if (done.show !== null && now.current.pane === none) await open(done.show, "person-name");
    });
  };
  const leaveFile = () => {
    setError(null);
    const { pane } = now.current;
    if (pane.kind === "file" && pane.back) show({ kind: "person", view: pane.back }, "edit");
    else show({ kind: "none" }, "new-person");
  };

  /** One file chooser at a time. */
  const pick = async (work: () => Promise<void>) => {
    if (picking.current || !free()) return;
    picking.current = true;
    await work();
    picking.current = false;
  };

  const send = async (id: string | null) => {
    const done = await wait<ContactsDone>("Exporting…", { call: "contacts_export", args: { id } });
    if (done) say(done);
  };

  const same = async (focus = "same-title") => {
    const was = now.current.pane;
    const groups = await ask<ContactsSame[]>({ call: "contacts_duplicates" });
    if (groups && yields(was)) show({ kind: "same", groups }, focus);
  };

  const merge = async (ids: string[]) => {
    if (merging.current) return;
    merging.current = true;
    setError(null);
    await change("Merging…", { call: "contacts_merge", args: { ids } }, async (done) => {
      say(done);
      await refresh();
      if (now.current.pane.kind === "same") await same("undo");
    });
    merging.current = false;
  };

  const start = async () => {
    setError(null);
    const found = await ask<ContactsView>({ call: "contacts_list", args: { query: "" } });
    if (!found) return;
    const { draft } = found;
    if (draft) {
      const back = draft.id === null ? null : await ask<ContactView>({ call: "contacts_get", args: { id: draft.id } });
      const hint = "This isn't saved yet. Save it, or cancel to drop it.";
      setList(found);
      fill(back?.person ?? blank(), draft, back, hint);
    } else {
      const last = lastShown(app.restored);
      const view = last === null ? null : await appCall({ call: "contacts_get", args: { id: last } }).catch(() => null);
      setList(found);
      if (view) show({ kind: "person", view: view as ContactView });
    }
    await read("contacts_opened");
  };

  useEffect(() => {
    const off = onHostEvent((e) => {
      if ((e as ContactsEvent | null)?.event === "opened") void read("contacts_opened");
    });
    void start();
    return off;
  }, []);

  const onKey = (e: KeyboardEvent) => {
    if (e.isComposing) return;
    const ctrl = (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
    const key = e.key.toLowerCase();
    const box = document.getElementById("search") as HTMLInputElement | null;
    if (ctrl && key === "n") add();
    else if (ctrl && key === "f" && box) {
      box.focus();
      box.select();
    } else if (ctrl && key === "s" && pane.kind === "form") document.querySelector("form")?.requestSubmit();
    else if (ctrl && key === "z" && !writing(e.target)) {
      if (!e.repeat) void (dropped.current ?? undo)();
    } else if (key === "escape" && e.target === box) void search("");
    else if (key === "escape" && pane.kind === "form") cancel();
    else if (key === "escape" && pane.kind === "file") leaveFile();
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

  if (!list) {
    return error === null ? null : (
      <main class="contacts alone">
        <div class="start">
          <h1>Contacts</h1>
          <p role="alert">{error}</p>
          <Button primary onClick={() => void start()}>
            Try again
          </Button>
        </div>
      </main>
    );
  }

  const nobody = list.total === 0;
  const bringing = <Button onClick={() => void pick(() => read("contacts_import"))}>Import…</Button>;
  const wrong = error !== null && (
    <p class="error" role="alert">
      {error}
    </p>
  );

  return (
    <main class={nobody ? "contacts alone" : "contacts"}>
      {!nobody && (
        <aside class="rail" aria-label="Everyone">
          <div class="rail-head">
            <h1>Contacts</h1>
            <Button id="new-person" primary onClick={add}>
              New person
            </Button>
          </div>
          <input
            id="search"
            class="search"
            type="search"
            aria-label="Search people"
            placeholder="Search"
            autocomplete="off"
            maxLength={MAX_QUERY}
            value={query}
            onInput={(e) => void search(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.isComposing) return;
              if (e.key === "Enter") void first(e.currentTarget.value);
              else if (e.key === "ArrowDown") document.querySelector<HTMLElement>(".list [tabindex='0']")?.focus();
              else return;
              e.preventDefault();
            }}
          />
          <p class={list.people.length === 0 ? "none" : "sr"} role="status">
            {query.trim() === "" ? "" : list.people.length === 0 ? "Nobody matches." : `${count(list.people.length)} found.`}
          </p>
          <List people={list.people} shown={id} onOpen={choose} />
          <div class="rail-foot">
            <Button onClick={() => free() && void same()}>{list.same === 0 ? "Find duplicates" : `Find duplicates (${list.same})`}</Button>
            {bringing}
            <Button onClick={() => void pick(() => send(null))}>Export all…</Button>
          </div>
        </aside>
      )}

      {pane.kind === "form" ? (
        <Form
          key={pane.key}
          title={pane.back && pane.was.id !== null ? `Change ${pane.back.name}` : "New person"}
          start={pane.start}
          hint={pane.hint}
          error={error}
          locked={locked}
          onType={onType}
          onSave={(form) => void save(form)}
          onCancel={cancel}
        />
      ) : pane.kind === "person" ? (
        <Person
          key={pane.view.id}
          view={pane.view}
          error={error}
          onEdit={() => edit(pane.view.person, pane.view)}
          onExport={() => void pick(() => send(pane.view.id))}
          onDelete={() => void remove(pane.view.id)}
        />
      ) : pane.kind === "same" ? (
        <Duplicates groups={pane.groups} error={error} onMerge={(ids) => void merge(ids)} onClose={() => show({ kind: "none" }, "new-person")} />
      ) : pane.kind === "file" ? (
        <Preview file={pane.file} error={error} onAdd={() => void addShown(pane.file.id)} onCancel={leaveFile} />
      ) : nobody ? (
        <div class="start">
          <h1>No people yet</h1>
          <p>Add the people you know, or bring them from your phone or mail program in a .vcf file. They stay on this computer.</p>
          {wrong}
          <div class="choices">
            <Button id="new-person" primary onClick={add}>
              Add a person
            </Button>
            {bringing}
          </div>
        </div>
      ) : (
        <section class="pane" aria-label="Person">
          {wrong}
          <p class="empty">Choose a person, or search for one.</p>
        </section>
      )}

      <div class="news" role="status">
        {slow !== null ? (
          <div class="toast">
            <p>{slow}</p>
          </div>
        ) : (
          said && <Toast said={said} onGone={() => setSaid(null)} />
        )}
      </div>
    </main>
  );
}

startApp((app) => <Contacts app={app} />, { look: "light" });
