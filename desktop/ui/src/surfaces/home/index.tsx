// The conversation home: the
// session's desktop. The page is see-through: the wallpaper is its own window
// behind it, and everything here floats on it as a white panel. Left, the
// apps and the jobs the assistant keeps ("Working for you"); then one thread
// with the assistant, which speaks first, and a composer. Cards in the
// thread: brief, file, "Needs your OK", progress, a new job, a notice; alarms
// and timers are rows without a card. Nothing here names a path or a
// command: files are tokens the host issued, jobs are ids agentd gave, and
// every string from agentd or the model is shown as a text node.
//
// The thread is saved by the host (`home_thread_save`, debounced) and read
// at the start (`home_thread_load`). Approvals are agentd's: Approve and
// Not now are `agent_approve` / `agent_decline`, answered once per id.
// Approval cards carry `data-pikko-protected`, so computer control never
// touches them. While an app opened from a card is in front the page is a
// side panel (`home_layout`): the thread only, in a column.
import { render, type ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import "@plutos/app/base.css";
import "./home.css";
import { call, on, startShellProvider } from "../../lib/bridge";
import { cannedText } from "../dock/canned";
import { PROTECTED_ATTR } from "../../lib/protect";
import { usePresence } from "../../lib/presence";
import type { AgentCard } from "../../gen/AgentCard";
import type { HomeAssistantMode } from "../../gen/HomeAssistantMode";
import type { HomeJob } from "../../gen/HomeJob";
import type { HomeJobSpec } from "../../gen/HomeJobSpec";
import type { Where } from "../../gen/Where";
import { ClockRows } from "./clock";
import { ReviewCard } from "./review";
import { Button } from "@plutos/app/components/Button";
import { AppIcon, appIconKey } from "@plutos/app/components/AppIcon";
import { Logo, LogoMark } from "@plutos/app/components/Logo";
import {
  type ClockRow,
  APPS,
  backdropOf,
  EMPTY_THREAD,
  EXAMPLES,
  type Item,
  draftFrom,
  draftNotYet,
  fileItem,
  fileKind,
  greeting,
  itemFromCard,
  newId,
  parseThread,
  railLine,
  scheduleWords,
  scopeWords,
  sizeWords,
  helloLine,
  THREAD_VERSION,
} from "./model";

const SAVE_AFTER_MS = 400;
/** A saved question agentd does not offer again by now is over. */
const EXPIRE_AFTER_MS = 2500;
const RAIL_SHOWN = 8;
/** The installer's launcher, in the live image only (os/live/pikko-install.desktop). */
const INSTALLER_APP = "pikko-install.desktop";
const COMPOSER_HINT = "Ask Plutos, give it a job, or drop a file";

type Assistant = { mode: HomeAssistantMode; name: string; provider: string; person: string; cloud: boolean; online: boolean };
type Working = { place: Where | null } | null;

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

const nowSecs = () => Math.floor(Date.now() / 1000);

function asCard(v: unknown): AgentCard | null {
  return v !== null && typeof v === "object" && typeof (v as { kind?: unknown }).kind === "string" ? (v as AgentCard) : null;
}

/** A card that says nothing was done: the host answers an approval or an
 * Undo that didn't go through with one of these, not with an error. */
function didNothing(card: AgentCard | null): boolean {
  return card !== null && (card.kind === "assistant_off" || card.kind === "assistant_too_old" || card.kind === "error" || card.kind === "refused");
}

/** What a card that says nothing was done adds to the thread: why, with no
 * Try again (it would send the last ask, not this answer). */
function whyNotDone(card: AgentCard): Item | null {
  const it = itemFromCard(card);
  return it && it.kind === "notice" && it.action === "retry" ? { ...it, action: undefined } : it;
}

/** A thing that fades in and out (the "Thinking…" line, a banner). */
function Fading({ show, class: cls, children }: { show: boolean; class?: string; children: ComponentChildren }) {
  const { mounted, leaving } = usePresence(show);
  if (!mounted) return null;
  return <div class={`fading ${leaving ? "leaving" : ""} ${cls ?? ""}`}>{children}</div>;
}

function Home() {
  const [items, setItems] = useState<Item[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [damaged, setDamaged] = useState(false);
  const [jobs, setJobs] = useState<HomeJob[]>([]);
  const [counts, setCounts] = useState({ running: 0, waiting: 0 });
  const [assistant, setAssistant] = useState<Assistant>({ mode: "device", name: "", provider: "", person: "", cloud: false, online: true });
  const [off, setOff] = useState(false);
  const [working, setWorking] = useState<Working>(null);
  const [panel, setPanel] = useState(false);
  const [backdrop, setBackdrop] = useState<ReturnType<typeof backdropOf>>("dark");
  const [canInstall, setCanInstall] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState<Record<string, string>>({});
  const [selected, setSelected] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  const [clearArmed, setClearArmed] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  // The host gave the home the keyboard (a Super tap, Ask Plutos, Super+D:
  // the home replaced the dock) and hasn't had it back.
  const heldRef = useRef(false);
  // Up over open windows (`home_held`): the apps open under it; null when not.
  const [over, setOver] = useState<string[] | null>(null);
  const endRef = useRef<HTMLDivElement>(null);
  const itemsRef = useRef<Item[]>([]);
  itemsRef.current = items;
  const jobsRef = useRef<HomeJob[]>([]);
  jobsRef.current = jobs;
  const seen = useRef(new Set<string>());
  const approvalJob = useRef(new Map<string, string>());
  const runWhenListed = useRef<string | null>(null);
  const lastAsk = useRef<string | null>(null);
  // Each ask's number: the newest one decides when "Thinking…" goes.
  const latest = useRef(0);
  /** The asks not answered yet. The host shows every ask's answer, an older
   * one's too while a newer one runs: only the last one's answer ends
   * "Thinking…" (the newest ask's end does too). */
  const asking = useRef<{ text: string }[]>([]);
  const answered = () => {
    if (asking.current.length <= 1) setWorking(null);
  };
  const loadedRef = useRef(false);

  const add = (...more: Item[]) =>
    setItems((cur) => {
      let next = cur;
      for (const m of more) {
        next = next.some((i) => i.id === m.id) ? next.map((i) => (i.id === m.id ? m : i)) : [...next, m];
      }
      return next;
    });
  const patch = (id: string, f: (i: Item) => Item) => setItems((cur) => cur.map((i) => (i.id === id ? f(i) : i)));
  const notice = (t: string, action?: "start_assistant" | "retry", asked?: string) =>
    add({ id: newId("n"), at: nowSecs(), kind: "notice", text: t, action, ask: asked });
  const jobName = (id: string) => jobsRef.current.find((j) => j.id === id)?.name ?? "A job";

  // Host events, then the saved thread, then ready: the host replays the
  // approvals still waiting once it has the page.
  useEffect(() => {
    const offs = [
      on("agent_card", (c) => {
        if (c.kind === "working") {
          setWorking({ place: c.place });
          return;
        }
        answered();
        const it = itemFromCard(c);
        // An answer that went wrong may be an older question's. A card
        // doesn't say which ask it ends, so Try again is there only when one
        // is being asked: it never sends a question that didn't fail.
        if (it?.kind === "notice" && it.action === "retry") {
          it.ask = asking.current.length > 1 ? undefined : (asking.current[0]?.text ?? lastAsk.current ?? undefined);
        }
        if (it) {
          if (it.kind === "approval") seen.current.add(it.approval);
          add(it);
        }
      }),
      on("agent_card_pushed", (c) => pushed(c)),
      on("agent_card_queued", (c) => pushed(c)),
      on("home_files", (d) => {
        answered();
        const more: Item[] = [];
        if (d.message) more.push({ id: newId("a"), at: nowSecs(), kind: "assistant", text: d.message, place: d.place });
        for (const f of d.files) more.push(fileItem(f));
        add(...more);
      }),
      on("home_clock", (d) => {
        // What was set is always shown, also when the person has asked something else since.
        add({ id: newId("c"), at: nowSecs(), kind: "clock", text: d.message, rows: d.rows });
      }),
      on("home_jobs", (d) => {
        setJobs(d.jobs);
        const want = runWhenListed.current;
        const hit = want ? d.jobs.find((j) => j.name === want && j.state === "idle") : undefined;
        if (hit) {
          runWhenListed.current = null;
          call({ call: "home_job_act", args: { id: hit.id, act: "run_now" } }).catch((e) => notice(message(e)));
        }
      }),
      on("jobs_running", (d) => setCounts(d)),
      // The menu bar's mark: the oldest question waiting comes into view,
      // with the focus on its answer.
      on("home_show_question", () => {
        const answer = document.querySelector<HTMLButtonElement>(".card.approval:not(.answered) .actions button");
        if (!answer) return;
        answer.scrollIntoView?.({ block: "center" });
        answer.focus();
      }),
      on("home_job_event", (d) => jobEvent(d)),
      // A suggestion for a job the person repeats comes right after that
      // job's result, so it lands under it.
      on("home_offer", (d) =>
        add({
          id: `offer-${d.id}`,
          at: nowSecs(),
          kind: "offer",
          offer: d.id,
          job: d.job,
          offer_kind: d.kind,
          text: d.text,
          make_label: d.make_label,
          open: true,
        }),
      ),
      on("home_assistant", (d) => setAssistant({ mode: d.mode, name: d.name, provider: d.provider, person: d.person, cloud: d.cloud_configured, online: d.online })),
      on("home_layout", (d) => setPanel(d.panel)),
      // A one-click ask (Settings' Free up space, the low-disk notice's):
      // the shell sends it to the page that has the ask box, the home in
      // this session. Its fixed words go in as if typed.
      on("dock_canned_ask", (d) => {
        // Asked as the person's own words, leaving what they are typing in
        // the box (send() would clear it).
        const words = cannedText(d.kind);
        if (words === null) return;
        add({ id: newId("m"), at: nowSecs(), kind: "me", text: words });
        void ask(words);
      }),
      // A Super tap or the menu bar's Ask Plutos: the line where one types.
      on("ask_bar_focus", () => {
        heldRef.current = true;
        inputRef.current?.focus();
      }),
      // Super+D: the first app, as the dock's was (the rail may come back
      // a frame later, after a side panel goes full width).
      on("keyboard_focus", () => {
        heldRef.current = true;
        const first = () => document.querySelector<HTMLButtonElement>(".rail .app");
        const take = () => (first() ?? inputRef.current)?.focus();
        if (first()) take();
        else requestAnimationFrame(take);
      }),
      on("home_held", (d) => setOver(d.held ? d.open : null)),
      on("keyboard_released", () => {
        if (!heldRef.current) return;
        heldRef.current = false;
        const a = document.activeElement;
        if (a instanceof HTMLElement) a.blur();
      }),
      on("home_wallpaper", (d) => setBackdrop(backdropOf(d.name))),
      on("home_install", (d) => setCanInstall(d.available)),
      on("indicator", (d) => setOff(d.state.kind === "off")),
    ];
    (async () => {
      try {
        const r = (await call({ call: "home_thread_load" })) as { json: string; damaged: boolean };
        const t = parseThread(r.json);
        setDamaged(r.damaged);
        // A question waiting when Plutos last stopped is over unless agentd
        // offers it again (the host replays each one it still has).
        setItems((cur) => [...t.items, ...cur]);
        loadedRef.current = true;
        setLoaded(true);
        window.setTimeout(() => {
          setItems((cur) =>
            cur.map((i) =>
              i.kind === "approval" && i.open && !seen.current.has(i.approval) ? { ...i, open: false, answer: "expired" } : i,
            ),
          );
        }, EXPIRE_AFTER_MS);
      } catch {
        loadedRef.current = true;
        setLoaded(true);
      }
      call({ call: "surface_ready" }).catch(() => undefined);
    })();
    return () => offs.forEach((o) => o());
  }, []);

  function pushed(c: AgentCard) {
    const it = c.kind === "needs_approval" ? itemFromCard(c, approvalJob.current.get(c.id)) : itemFromCard(c);
    if (!it) return;
    if (it.kind === "approval") seen.current.add(it.approval);
    add(it);
  }

  function jobEvent(d: {
    id: string;
    run: string;
    kind: string;
    text: string;
    lines: string[];
    step: number | null;
    of: number | null;
    approval: string | null;
  }) {
    const pid = `run-${d.run}`;
    const name = jobName(d.id);
    const at = nowSecs();
    const finish = () =>
      setItems((cur) => cur.map((i) => (i.id === pid && i.kind === "progress" ? { ...i, open: false } : i)));
    switch (d.kind) {
      case "started":
      case "progress":
        add({
          id: pid,
          at,
          kind: "progress",
          job: d.id,
          run: d.run,
          name,
          step: d.step ?? 0,
          of: d.of ?? 0,
          lines: d.text ? [d.text] : [],
          open: true,
        });
        break;
      case "result":
        finish();
        add({ id: newId("a"), at, kind: "assistant", text: [name + ": " + d.text, ...d.lines].join("\n") });
        break;
      case "question":
        finish();
        if (d.approval) {
          approvalJob.current.set(d.approval, name);
          patch(`ap-${d.approval}`, (i) => (i.kind === "approval" ? { ...i, job: name } : i));
        }
        break;
      case "review": {
        // The run reports its changes (counts only); the card reads the
        // lines from agentd. The same card grows as the run goes on.
        const rid = `review-${d.run}`;
        setItems((cur) =>
          cur.some((i) => i.id === rid)
            ? cur.map((i) => (i.id === rid && i.kind === "review" ? { ...i, rev: i.rev + 1 } : i))
            : [...cur, { id: rid, at, kind: "review", run: d.run, job: d.id, name, rev: 0 }],
        );
        break;
      }
      case "failed":
        finish();
        add({ id: newId("n"), at, kind: "notice", text: `${name} didn't finish. ${d.text}` });
        break;
      case "brief":
        add({
          id: newId("b"),
          at,
          kind: "brief",
          lines: d.lines.length ? d.lines : [d.text],
          made: new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }),
        });
        break;
    }
  }

  // Save the thread a moment after it changes.
  useEffect(() => {
    if (!loadedRef.current) return;
    const t = window.setTimeout(() => {
      const json = JSON.stringify({ v: THREAD_VERSION, items });
      call({ call: "home_thread_save", args: { json } }).catch(() => undefined);
    }, SAVE_AFTER_MS);
    return () => window.clearTimeout(t);
  }, [items]);

  // New things scroll into view.
  useLayoutEffect(() => {
    endRef.current?.scrollIntoView?.({ block: "end" });
  }, [items.length, working]);

  // Ctrl+Space is the command bar; "/" is the composer; Esc gives back a
  // keyboard the host gave.
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape" && heldRef.current) {
        heldRef.current = false;
        const a = document.activeElement;
        if (a instanceof HTMLElement) a.blur();
        void call({ call: "surface_release_keyboard" }).catch(() => undefined);
      } else if (e.ctrlKey && e.code === "Space") {
        e.preventDefault();
        call({ call: "shell_open", args: { target: "command_bar" } }).catch(() => undefined);
      } else if (e.key === "/" && document.activeElement?.tagName !== "INPUT") {
        e.preventDefault();
        inputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  const setBusyFor = (id: string, what: string | null) =>
    setBusy((b) => {
      const n = { ...b };
      if (what === null) delete n[id];
      else n[id] = what;
      return n;
    });

  async function ask(t: string) {
    lastAsk.current = t;
    const mine = ++latest.current;
    setWorking({ place: null });
    const one = { text: t };
    asking.current.push(one);
    try {
      await call({ call: "home_ask", args: { text: t } });
    } catch (e) {
      notice(message(e), "retry", t);
    }
    asking.current = asking.current.filter((a) => a !== one);
    // An older ask that ends later leaves the newest one's "Thinking…" alone.
    if (mine === latest.current) setWorking(null);
  }

  function send(raw?: string) {
    const t = (raw ?? text).trim();
    if (!t) return;
    setText("");
    add({ id: newId("m"), at: nowSecs(), kind: "me", text: t });
    // A job on days a job can't run on yet is said plainly, never drafted
    // on other days than asked (#417).
    const notYet = draftNotYet(t);
    if (notYet) {
      add({ id: newId("n"), at: nowSecs(), kind: "notice", text: notYet });
      return;
    }
    const draft = draftFrom(t);
    if (draft) {
      add({ id: newId("j"), at: nowSecs(), kind: "job_draft", spec: draft, state: "draft", open: true });
      return;
    }
    void ask(t);
  }

  /** Approve, or with `always` the kept yes of an app's first-use question. */
  async function approve(i: Extract<Item, { kind: "approval" }>, always = false) {
    if (busy[i.id]) return;
    setBusyFor(i.id, always ? "always" : "approve");
    try {
      const card = asCard(
        await call(always ? { call: "agent_approve_always", args: { id: i.approval } } : { call: "agent_approve", args: { id: i.approval } }),
      );
      // Not done: the card closes as such (the host takes one answer per
      // question, ever, so a second press could only be refused), and the
      // notice says why.
      const failed = didNothing(card);
      const not = card?.kind === "refused" ? "refused" : "failed";
      patch(i.id, (x) => (x.kind === "approval" ? { ...x, open: false, answer: failed ? not : always ? "always" : "approved" } : x));
      const it = card && (failed ? whyNotDone(card) : itemFromCard(card));
      if (it) add(it);
    } catch (e) {
      patch(i.id, (x) => (x.kind === "approval" ? { ...x, open: false, answer: "expired" } : x));
      notice(message(e));
    }
    setBusyFor(i.id, null);
  }

  async function decline(i: Extract<Item, { kind: "approval" }>) {
    if (busy[i.id]) return;
    setBusyFor(i.id, "decline");
    patch(i.id, (x) => (x.kind === "approval" ? { ...x, open: false, answer: "declined" } : x));
    await call({ call: "agent_decline", args: { id: i.approval } }).catch((e) => notice(message(e)));
    setBusyFor(i.id, null);
  }

  async function undo(i: Extract<Item, { kind: "assistant" }>) {
    if (!i.change_id || busy[i.id]) return;
    setBusyFor(i.id, "undo");
    try {
      const card = asCard(await call({ call: "agent_undo", args: { change_id: i.change_id } }));
      // Not put back: Undo goes (one per change, ever), the card says so,
      // and the notice says why.
      const failed = didNothing(card);
      const not = card?.kind === "refused" ? "refused" : "failed";
      patch(i.id, (x) => (x.kind === "assistant" ? (failed ? { ...x, undo_failed: not } : { ...x, undone: true }) : x));
      const it = card && (failed ? whyNotDone(card) : itemFromCard(card));
      if (it) add(it);
    } catch (e) {
      notice(message(e));
    }
    setBusyFor(i.id, null);
  }

  async function openFile(i: Extract<Item, { kind: "file" }>, how: "default" | "files" | "terminal") {
    if (busy[i.id]) return;
    setBusyFor(i.id, how);
    try {
      await call({ call: "home_open_file", args: { token: i.token, with: how } });
      // The app opens beside the conversation.
      await call({ call: "home_side_panel", args: { on: true } }).catch(() => undefined);
    } catch (e) {
      notice(message(e));
    }
    setBusyFor(i.id, null);
  }

  async function actOnClock(i: Extract<Item, { kind: "clock" }>, row: ClockRow, act: "change" | "turn_off") {
    const key = clockKey(i.id, row);
    if (busy[key]) return;
    setBusyFor(key, act);
    try {
      // "opened"; "off"; "stopped": a timer, or an alarm that rang and still counts for its next
      // days; "gone": there is no such one any more.
      const did = await call({ call: "home_clock_act", args: { id: row.id, kind: row.kind, title: row.title, act } });
      if (act === "change" && did !== "gone") {
        await call({ call: "home_side_panel", args: { on: true } }).catch(() => undefined);
      } else {
        const now: Partial<ClockRow> =
          did === "gone" ? { gone: true } : did === "stopped" && row.kind === "alarm" ? { stopped: true } : { on: false };
        patch(i.id, (x) => (x.kind === "clock" ? { ...x, rows: x.rows.map((r) => (r === row ? { ...r, ...now } : r)) } : x));
      }
    } catch (e) {
      notice(message(e));
    }
    setBusyFor(key, null);
  }

  async function startJob(i: Extract<Item, { kind: "job_draft" }>, once: boolean) {
    if (busy[i.id]) return;
    setBusyFor(i.id, once ? "once" : "start");
    const spec: HomeJobSpec = once ? { ...i.spec, schedule: { kind: "manual" } } : i.spec;
    try {
      await call({ call: "home_job_create", args: { job: spec } });
      if (once) runWhenListed.current = spec.name;
      patch(i.id, (x) => (x.kind === "job_draft" ? { ...x, state: "started", open: false } : x));
      add({
        id: newId("a"),
        at: nowSecs(),
        kind: "assistant",
        text: once ? `Trying "${spec.name}" once now.` : `Started. "${spec.name}" runs ${scheduleWords(spec.schedule).toLowerCase()}.`,
      });
    } catch (e) {
      notice(message(e));
    }
    setBusyFor(i.id, null);
  }

  async function answerOffer(i: Extract<Item, { kind: "offer" }>, answer: "make" | "not_now" | "never") {
    if (busy[i.id]) return;
    setBusyFor(i.id, answer);
    try {
      await call({ call: "home_offer_answer", args: { id: i.offer, answer } });
      patch(i.id, (x) => (x.kind === "offer" ? { ...x, open: false, answer } : x));
    } catch (e) {
      // Answered elsewhere, or gone after a restart: the card closes.
      patch(i.id, (x) => (x.kind === "offer" ? { ...x, open: false } : x));
      notice(message(e));
    }
    setBusyFor(i.id, null);
  }

  function changeJob(i: Extract<Item, { kind: "job_draft" }>) {
    patch(i.id, (x) => (x.kind === "job_draft" ? { ...x, state: "dropped", open: false } : x));
    setText(i.spec.what.replace(/\.$/, ""));
    inputRef.current?.focus();
  }

  async function act(id: string, a: "pause" | "resume" | "delete" | "run_now") {
    try {
      await call({ call: "home_job_act", args: { id, act: a } });
      if (a === "delete") setSelected(null);
    } catch (e) {
      notice(message(e));
    }
  }

  async function clearAll() {
    if (!clearArmed) {
      setClearArmed(true);
      return;
    }
    setClearArmed(false);
    await call({ call: "home_thread_clear" }).catch(() => undefined);
    // A question still waiting stays, so it can be answered: whatever asked
    // it waits for that answer. The list is saved again without the rest.
    setItems((cur) => cur.filter((i) => i.kind === "approval" && i.open));
  }

  // The live session only: the same installer the boot menu's entry opens.
  const startInstaller = () =>
    void call({ call: "apps_launch", args: { desktop_id: INSTALLER_APP } }).catch((e) => notice(message(e)));
  async function openApp(ids: string[]) {
    for (const [n, desktop_id] of ids.entries()) {
      try {
        await call({ call: "apps_launch", args: { desktop_id } });
        return;
      } catch (e) {
        if (n === ids.length - 1) notice(message(e));
      }
    }
  }
  const openAllApps = () => void call({ call: "shell_open", args: { target: "apps_grid" } }).catch((e) => notice(message(e)));
  const openCommandBar = () => void call({ call: "shell_open", args: { target: "command_bar" } }).catch(() => undefined);
  const startAssistant = async () => {
    try {
      await call({ call: "agent_start_assistant" });
    } catch (e) {
      notice(message(e));
    }
  };
  const drafts = items.filter((i): i is Extract<Item, { kind: "job_draft" }> => i.kind === "job_draft" && i.state === "draft");
  const ordered = [...jobs].sort((a, b) => rank(a) - rank(b));
  const railJobs = showAll ? ordered : ordered.slice(0, RAIL_SHOWN);
  const who = assistant.name || "Plutos";
  // "Your assistant: <the connected provider>", from the configuration.
  const whoLabel =
    assistant.mode === "cloud"
      ? `Your assistant: ${assistant.provider || "in the cloud"}`
      : assistant.mode === "device" && assistant.cloud
        ? "Your assistant: on this computer"
        : assistant.mode === "off"
          ? "Assistant not running"
          : "No assistant connected";
  const empty = loaded && items.length === 0;
  const noAssistant = assistant.mode === "device" && !assistant.cloud;

  return (
    <div class={`home ${panel ? "panel" : ""} ${over ? "held" : ""}`} data-panel={panel ? "true" : "false"} data-backdrop={backdrop}>
      {!panel && (
        <aside class="rail" aria-label="Working for you">
          <Logo size={25} wordmark class="rail-logo" />
          <h2 class="rail-title">Apps</h2>
          <ul class="apps">
            {APPS.map((a) => (
              <li key={a.name}>
                <button type="button" class="app" onClick={() => void openApp(a.ids)}>
                  {a.name === "Browser" ? (
                    <span class="app-icon glyph" aria-hidden="true">
                      <svg viewBox="0 0 24 24">
                        <circle cx="12" cy="12" r="8.5" />
                        <path d="M3.5 12h17M12 3.5c5 5 5 12 0 17M12 3.5c-5 5-5 12 0 17" />
                      </svg>
                    </span>
                  ) : (
                    <AppIcon class="app-icon" name={a.name} icon={appIconKey(a.ids[0], a.name)} />
                  )}
                  <span class="app-name">{a.name}</span>
                </button>
              </li>
            ))}
            <li>
              <button type="button" class="app" onClick={openAllApps}>
                <span class="app-icon glyph" aria-hidden="true">
                  <svg viewBox="0 0 24 24">
                    <path d="M5 5h5v5H5zM14 5h5v5h-5zM5 14h5v5H5zM14 14h5v5h-5z" />
                  </svg>
                </span>
                <span class="app-name">All apps</span>
              </button>
            </li>
          </ul>
          <h2 class="sr-only">Working for you</h2>
          <ul class="jobs">
            {railJobs.map((j) => (
              <li key={j.id}>
                <button
                  type="button"
                  class={`job ${j.state}`}
                  data-state={j.state}
                  aria-expanded={selected === j.id}
                  onClick={() => setSelected(selected === j.id ? null : j.id)}
                >
                  <span class="dot" aria-hidden="true" />
                  <span class="job-name" dir="auto">{j.name}</span>
                  <span class="job-line" dir="auto">{railLine(j)}</span>
                  {j.state === "running" && j.of !== null && j.of > 0 && (
                    <progress class="bar" aria-hidden="true" value={j.step ?? 0} max={j.of} />
                  )}
                </button>
                {selected === j.id && (
                  <div class="job-actions" role="group" aria-label={`${j.name}`}>
                    <Button onClick={() => void act(j.id, "run_now")}>Run now</Button>
                    {j.state === "paused" ? (
                      <Button onClick={() => void act(j.id, "resume")}>Resume</Button>
                    ) : (
                      <Button onClick={() => void act(j.id, "pause")}>{j.builtin ? "Turn off" : "Pause"}</Button>
                    )}
                    {!j.builtin && <Button onClick={() => void act(j.id, "delete")}>Delete</Button>}
                  </div>
                )}
              </li>
            ))}
            {drafts.map((d) => (
              <li key={d.id}>
                <div class="job draft">
                  <span class="dot" aria-hidden="true" />
                  <span class="job-name" dir="auto">{d.spec.name}</span>
                  <span class="job-line">Waiting for you to start it</span>
                </div>
              </li>
            ))}
          </ul>
          {ordered.length > RAIL_SHOWN && (
            <button type="button" class="more" onClick={() => setShowAll(!showAll)}>
              {showAll ? "Show fewer" : `Show ${ordered.length - RAIL_SHOWN} more`}
            </button>
          )}
          <button
            type="button"
            class="add"
            onClick={() => {
              setText("Every morning, ");
              inputRef.current?.focus();
            }}
          >
            New job
          </button>
          <button type="button" class="open-bar" onClick={openCommandBar}>
            <span>Open a file or app</span>
            <kbd>Ctrl Space</kbd>
          </button>
          {items.length > 0 && (
            <button type="button" class="clear" onClick={() => void clearAll()} onBlur={() => setClearArmed(false)}>
              {clearArmed ? "Really clear it?" : "Clear conversation"}
            </button>
          )}
        </aside>
      )}

      <main class="thread-col">
        <Fading show={!assistant.online && assistant.mode !== "off"} class="banner">
          <p role="status">You're offline. Plutos can still work on this computer.</p>
        </Fading>
        {/* The thread is the assistant's own conversation: not in its PAP tree. */}
        <div class="thread" role="log" aria-label="Conversation" aria-live="polite" tabIndex={0} data-pap-omit="">
          <header class="hello">
            <h1>{greeting(new Date(), assistant.person)}</h1>
            <p role="status">{helloLine(over ?? [], counts.running, counts.waiting)}</p>
          </header>
          {canInstall && (
            <section class="card notice" aria-label="Install Plutos OS">
              <p>You're trying Plutos from the install stick. Like it? Put it on this computer, and nothing is changed until you choose a disk.</p>
              <div class="actions">
                <Button primary onClick={startInstaller}>Install Plutos OS</Button>
              </div>
            </section>
          )}
          {damaged && <p class="card note-line">The saved conversation couldn't be read, so this one starts fresh.</p>}
          {off && (
            <section class="card notice" aria-label="Notice">
              <p>Plutos's assistant isn't running. Asks wait until it's back.</p>
              <div class="actions">
                <Button primary onClick={() => void startAssistant()}>Start it</Button>
              </div>
            </section>
          )}
          {!off && noAssistant && loaded && (
            <section class="card notice" aria-label="Notice">
              <p>No assistant is connected, so I can only work on this computer. Connect one in Settings to ask for more.</p>
              <div class="actions">
                <Button onClick={() => void call({ call: "shell_open", args: { target: "settings" } }).catch(() => undefined)}>
                  Open Settings
                </Button>
              </div>
            </section>
          )}
          {empty && (
            <section class="card first" aria-label="Where to start">
              <p class="said">Hi. I can find files, tidy things up, and keep watch on jobs for you. What would you like?</p>
              <div class="chips">
                {EXAMPLES.map((e) => (
                  <button type="button" class="chip" key={e} onClick={() => send(e)}>
                    {e}
                  </button>
                ))}
              </div>
            </section>
          )}
          {items.map((i) => (
            <ThreadItem
              key={i.id}
              item={i}
              busy={busy[i.id]}
              onApprove={approve}
              onDecline={decline}
              onUndo={undo}
              onOpen={openFile}
              clockBusy={(row) => busy[clockKey(i.id, row)]}
              onClock={actOnClock}
              onStart={startJob}
              onChange={changeJob}
              onOffer={answerOffer}
              onRetry={(asked) => void ask(asked)}
              onStartAssistant={() => void startAssistant()}
            />
          ))}
          <Fading show={working !== null} class="thinking">
            <p role="status">
              <span class={`orbit ${working?.place ?? "thinking"}`} aria-hidden="true">
                <LogoMark size={18} thinking />
              </span>
              {working?.place === "device" ? "Working on this computer…" : working?.place === "cloud" ? "Working in the cloud…" : "Thinking…"}
            </p>
          </Fading>
          <div ref={endRef} />
        </div>

        <form
          class="composer"
          onSubmit={(e) => {
            e.preventDefault();
            send();
          }}
        >
          <button type="button" class="plus" aria-label="Open a file or app" onClick={openCommandBar}>
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>
          <input
            ref={inputRef}
            type="text"
            value={text}
            placeholder={COMPOSER_HINT}
            aria-label={`Ask ${who}`}
            // A draft is the person's until they ask: never read (PAP).
            data-pap-no-value=""
            maxLength={2000}
            autoComplete="off"
            onInput={(e) => setText((e.target as HTMLInputElement).value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") (e.target as HTMLInputElement).blur();
            }}
          />
          {assistant.mode === "device" && !assistant.cloud ? (
            <button
              type="button"
              class="who link"
              data-part="who"
              onClick={() => void call({ call: "shell_open", args: { target: "settings" } }).catch(() => undefined)}
            >
              {whoLabel}
            </button>
          ) : (
            <span class="who" data-part="who">
              {whoLabel}
            </span>
          )}
          <button type="button" class="mic" aria-label="Voice isn't ready yet" title="Voice isn't ready yet" aria-disabled="true">
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <rect x="9" y="3" width="6" height="11" rx="3" />
              <path d="M5 11a7 7 0 0 0 14 0M12 18v3" />
            </svg>
          </button>
          <button type="submit" class="send" aria-label="Send" aria-disabled={text.trim() ? undefined : "true"}>
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M5 12h14M13 6l6 6-6 6" />
            </svg>
          </button>
        </form>
      </main>
    </div>
  );
}

function clockKey(item: string, r: ClockRow): string {
  return `${item}-${r.kind}-${r.id}`;
}

function rank(j: HomeJob): number {
  return { waiting: 0, running: 1, idle: 2, paused: 3 }[j.state];
}

type ItemProps = {
  item: Item;
  busy: string | undefined;
  /** Approve; with `always`, the kept yes (Always allow). */
  onApprove(i: Extract<Item, { kind: "approval" }>, always?: boolean): void;
  onDecline(i: Extract<Item, { kind: "approval" }>): void;
  onUndo(i: Extract<Item, { kind: "assistant" }>): void;
  onOpen(i: Extract<Item, { kind: "file" }>, how: "default" | "files" | "terminal"): void;
  clockBusy(row: ClockRow): string | undefined;
  onClock(i: Extract<Item, { kind: "clock" }>, row: ClockRow, act: "change" | "turn_off"): void;
  onStart(i: Extract<Item, { kind: "job_draft" }>, once: boolean): void;
  onChange(i: Extract<Item, { kind: "job_draft" }>): void;
  onOffer(i: Extract<Item, { kind: "offer" }>, answer: "make" | "not_now" | "never"): void;
  /** Asks `asked` again: the question a notice says failed. */
  onRetry(asked: string): void;
  onStartAssistant(): void;
};

const NEEDS_OK: Record<Where, string> = { device: "Needs your OK, on this device", cloud: "Needs your OK, in the cloud" };

function ThreadItem(p: ItemProps) {
  const i = p.item;
  switch (i.kind) {
    case "me":
      return (
        <div class="row me">
          <p class="bubble" dir="auto">{i.text}</p>
        </div>
      );
    case "assistant":
      return (
        <div class="card row a">
          <div class="body">
            <p class="said" dir="auto">{i.text}</p>
            {i.change_id && !i.undone && !i.undo_failed && (
              <div class="actions inline">
                <Button busy={p.busy === "undo"} onClick={() => p.onUndo(i)}>Undo</Button>
              </div>
            )}
            {i.undone && <p class="quiet">Put back.</p>}
            {/* Asking again won't change a refusal: the notice says why. */}
            {i.undo_failed === "refused" && <p class="quiet">That wasn't done.</p>}
            {i.undo_failed === "failed" && <p class="quiet">That wasn't put back. Ask again when the assistant can do it.</p>}
          </div>
        </div>
      );
    case "brief":
      return (
        <section class="card brief" aria-label="Your brief">
          <h2>Here's your day</h2>
          <p class="quiet">
            {new Date(i.at * 1000).toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" })}. Made at {i.made}.
          </p>
          <ul>
            {i.lines.map((l, n) => (
              <li key={n} dir="auto">{l}</li>
            ))}
          </ul>
        </section>
      );
    case "file":
      return (
        <section class="card file" aria-label={`${fileKind(i.name)}: ${i.name}`}>
          <span class={`file-icon ${fileKind(i.name).toLowerCase()}`} aria-hidden="true">{fileKind(i.name).slice(0, 1)}</span>
          <div class="file-text">
            <h2 dir="auto">{i.name}</h2>
            <p class="quiet" dir="auto">
              {[fileKind(i.name), i.folder, sizeWords(i.size_kb)].filter(Boolean).join(". ")}
            </p>
          </div>
          <div class="actions inline">
            <Button primary busy={p.busy === "default"} onClick={() => p.onOpen(i, "default")}>Open</Button>
            <Button busy={p.busy === "files"} onClick={() => p.onOpen(i, "files")}>Show in Files</Button>
            <Button busy={p.busy === "terminal"} onClick={() => p.onOpen(i, "terminal")}>Terminal</Button>
          </div>
        </section>
      );
    case "clock":
      return <ClockRows text={i.text} rows={i.rows} busy={p.clockBusy} onAct={(row, act) => p.onClock(i, row, act)} />;
    case "approval":
      return <Approval {...p} i={i} />;
    case "progress":
      return (
        <section class={`card progress ${i.open ? "" : "done"}`} aria-label={`${i.name} progress`}>
          <h2 dir="auto">{i.name}</h2>
          {i.of > 0 && (
            <p class="quiet">
              Step {Math.min(i.step, i.of)} of {i.of}
            </p>
          )}
          {i.of > 0 && (
            <progress class="bar" aria-hidden="true" value={i.step} max={i.of} />
          )}
          {i.lines.map((l, n) => (
            <p key={n} class="step" dir="auto">{l}</p>
          ))}
          {!i.open && <p class="quiet">Finished.</p>}
        </section>
      );
    case "review":
      return <ReviewCard run={i.run} name={i.name} rev={i.rev} />;
    case "job_draft":
      return (
        <section class={`card jobcard ${i.state}`} aria-label={`New job: ${i.spec.name}`}>
          <h2 dir="auto">{i.spec.name}</h2>
          <dl>
            <dt>When</dt>
            <dd>{scheduleWords(i.spec.schedule)}</dd>
            <dt>Looks at</dt>
            <dd>{i.spec.looks_at.map(scopeWords).join(", ") || "Nothing"}</dd>
            <dt>Does</dt>
            <dd dir="auto">{i.spec.does}</dd>
            <dt>Asks you first</dt>
            <dd dir="auto">{i.spec.asks_first.join(", ")}</dd>
            <dt>Never</dt>
            <dd dir="auto">{i.spec.never.join(", ")}</dd>
          </dl>
          {i.state === "draft" ? (
            <div class="actions">
              <Button primary busy={p.busy === "start"} onClick={() => p.onStart(i, false)}>Start job</Button>
              <Button onClick={() => p.onChange(i)}>Change it</Button>
              <Button busy={p.busy === "once"} onClick={() => p.onStart(i, true)}>Try it once now</Button>
            </div>
          ) : (
            <p class="quiet">{i.state === "started" ? "Started." : "Changed. Edit it above and send it again."}</p>
          )}
        </section>
      );
    case "offer":
      return (
        <section class={`card offer ${i.open ? "" : "answered"}`} aria-label="A suggestion">
          <p class="top">
            <span class="need">A suggestion</span>
          </p>
          <p class="said" dir="auto">{i.text}</p>
          {i.open ? (
            <div class="actions">
              <Button primary busy={p.busy === "make"} onClick={() => p.onOffer(i, "make")}>{i.make_label}</Button>
              <Button busy={p.busy === "not_now"} onClick={() => p.onOffer(i, "not_now")}>Not now</Button>
              <Button busy={p.busy === "never"} onClick={() => p.onOffer(i, "never")}>Don't suggest this again</Button>
            </div>
          ) : (
            <p class="quiet">{offerWords(i)}</p>
          )}
        </section>
      );
    case "notice":
      return (
        <section class="card notice" aria-label="Notice">
          <p dir="auto">{i.text}</p>
          {/* A notice saved before questions were kept with it has no Try again. */}
          {i.action === "retry" && i.ask !== undefined ? (
            <div class="actions">
              <Button onClick={() => i.ask !== undefined && p.onRetry(i.ask)}>Try again</Button>
            </div>
          ) : i.action === "start_assistant" ? (
            <div class="actions">
              <Button onClick={p.onStartAssistant}>Start it</Button>
            </div>
          ) : null}
        </section>
      );
  }
}

function offerWords(i: Extract<Item, { kind: "offer" }>): string {
  switch (i.answer) {
    case "make":
      return i.offer_kind === "app" ? "Asked to make it." : "Done.";
    case "not_now":
      return "Not now.";
    case "never":
      return "I won't suggest this again.";
    default:
      return "This suggestion is closed.";
  }
}

function Approval(p: ItemProps & { i: Extract<Item, { kind: "approval" }> }) {
  const { i } = p;
  const [list, setList] = useState(false);
  const answered = !i.open;
  const words =
    i.answer === "approved" ? "Approved." : i.answer === "always" ? "Allowed from now on." : i.answer === "declined" ? "Not now. Nothing was changed." : i.answer === "failed" ? "That didn't go through. Ask again when the assistant can do it." : i.answer === "refused" ? "That wasn't done." : "Expired when Plutos restarted. Ask again if you still want it.";
  return (
    <section
      class={`card approval ${answered ? "answered" : ""}`}
      aria-label={`Needs your OK: ${i.summary}`}
      {...(i.open ? { [PROTECTED_ATTR]: "" } : {})}
    >
      {(i.open || i.job) && (
        <p class="top">
          {i.open && (
            <>
              <span class="dot" aria-hidden="true" />
              <span class="need">{i.place ? NEEDS_OK[i.place] : "Needs your OK"}</span>
            </>
          )}
          {i.job && <span class="sub" dir="auto">{i.job}</span>}
        </p>
      )}
      <h2 dir="auto">{i.summary}</h2>
      {i.open && list && (
        <ul class="details" tabIndex={0} aria-label="What changes">
          {i.details.map((d, n) => (
            <li key={n} dir="auto">{d}</li>
          ))}
          {i.not_run.length > 0 && <li class="quiet">Not run yet: {i.not_run.join(", ")}</li>}
        </ul>
      )}
      {i.open ? (
        <div class="actions">
          <Button primary busy={p.busy === "approve"} onClick={() => p.onApprove(i)}>{i.approve_label}</Button>
          {i.always_label && (
            <Button busy={p.busy === "always"} onClick={() => p.onApprove(i, true)}>
              {i.always_label}
            </Button>
          )}
          {i.details.length > 0 && <Button onClick={() => setList(!list)}>{list ? "Hide the list" : "See the list"}</Button>}
          <Button busy={p.busy === "decline"} onClick={() => p.onDecline(i)}>
            {i.decline_label ?? "Not now"}
          </Button>
        </div>
      ) : (
        <p class="quiet">{words}</p>
      )}
    </section>
  );
}

const root = document.getElementById("root");
if (root) render(<Home />, root);
// What the home shows, for the assistant to read (see-only; its cards and
// approvals are protected, so never read).
startShellProvider("home");
export { EMPTY_THREAD };
