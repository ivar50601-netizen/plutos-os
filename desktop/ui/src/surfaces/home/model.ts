// The conversation home's thread: its items, how an agentd card or a host
// event becomes one, and the words for a job's schedule. Pure functions
// (no DOM), so tests can read them.
import type { AgentCard } from "../../gen/AgentCard";
import type { HomeClockRow } from "../../gen/HomeClockRow";
import type { HomeFile } from "../../gen/HomeFile";
import type { HomeJob } from "../../gen/HomeJob";
import type { HomeJobSpec } from "../../gen/HomeJobSpec";
import type { HomeOfferKind } from "../../gen/HomeOfferKind";
import type { HomeReviewLine } from "../../gen/HomeReviewLine";
import type { HomeReviewState } from "../../gen/HomeReviewState";
import type { HomeSchedule } from "../../gen/HomeSchedule";
import type { Where } from "../../gen/Where";

/** Saved with the thread: the host checks `v`, `id` and `kind`, keeps the
 * newest 400 items within 512 KB, and swaps each file's token for its path. */
export const THREAD_VERSION = 1;

/** An alarm or a timer as it was said. `gone`: there is no such one any more. `stopped`: an alarm
 * that rang was stopped from its row, and still counts for its next days. */
export type ClockRow = HomeClockRow & { gone?: boolean; stopped?: boolean };

type Base = { id: string; at: number };
export type Item = Base &
  (
    | { kind: "me"; text: string }
    | {
        kind: "assistant";
        text: string;
        place?: Where | null;
        change_id?: string | null;
        undone?: boolean;
        /** Undo was answered with nothing done: the host takes one Undo per
         * change, so it isn't offered again. */
        undo_failed?: "failed" | "refused";
      }
    | { kind: "brief"; lines: string[]; made: string }
    | { kind: "file"; token: string; name: string; folder: string; size_kb: number | null; modified_unix: number | null }
    | { kind: "clock"; text: string; rows: ClockRow[] }
    | {
        kind: "approval";
        approval: string;
        summary: string;
        details: string[];
        not_run: string[];
        approve_label: string;
        /** A third answer that is kept (an app's first-use question). */
        always_label?: string;
        /** The decline button's words, when not "Not now". */
        decline_label?: string;
        place: Where | null;
        job?: string;
        /** Waiting for an answer. */
        open: boolean;
        /** `failed`, `refused`: answered, but nothing was done (the host
         * takes one answer per question, so it isn't asked again). */
        answer?: "approved" | "always" | "declined" | "expired" | "failed" | "refused";
      }
    | { kind: "progress"; job: string; run: string; name: string; step: number; of: number; lines: string[]; open: boolean }
    | { kind: "review"; run: string; job: string; name: string; rev: number }
    | { kind: "job_draft"; spec: HomeJobSpec; state: "draft" | "started" | "dropped"; open: boolean }
    | {
        kind: "offer";
        offer: string;
        job: string;
        offer_kind: HomeOfferKind;
        text: string;
        make_label: string;
        /** Not answered yet. */
        open: boolean;
        answer?: "make" | "not_now" | "never";
      }
    | {
        kind: "notice";
        text: string;
        action?: "start_assistant" | "retry";
        /** For Try again: the question that failed, kept with the thread. */
        ask?: string;
      }
  );

export type Thread = { v: number; items: Item[] };

export const EMPTY_THREAD: Thread = { v: THREAD_VERSION, items: [] };

/** The host's reply text as a thread, or an empty one. */
export function parseThread(json: string): Thread {
  try {
    const t = JSON.parse(json) as Thread;
    if (t.v === THREAD_VERSION && Array.isArray(t.items)) return t;
  } catch {
    /* an unreadable thread starts over */
  }
  return { v: THREAD_VERSION, items: [] };
}

let counter = 0;
export function newId(prefix: string): string {
  counter += 1;
  return `${prefix}${Date.now().toString(36)}${counter}`;
}

const nowSecs = () => Math.floor(Date.now() / 1000);

/** What an agentd card turns into in the thread. `working` is not kept: it
 * is the "Thinking…" line, shown from the page's own state. */
export function itemFromCard(card: AgentCard, job?: string): Item | null {
  const at = nowSecs();
  switch (card.kind) {
    case "working":
      return null;
    case "done":
      return { id: newId("a"), at, kind: "assistant", text: card.message, place: card.place, change_id: card.change_id };
    case "needs_approval":
      return {
        id: `ap-${card.id}`,
        at,
        kind: "approval",
        approval: card.id,
        summary: card.summary,
        details: card.details,
        not_run: card.not_run,
        approve_label: card.approve_label,
        always_label: card.always_label,
        decline_label: card.decline_label,
        place: card.place,
        job,
        open: true,
      };
    case "refused":
      return { id: newId("n"), at, kind: "notice", text: card.message };
    case "error":
      return { id: newId("n"), at, kind: "notice", text: card.message, action: "retry" };
    case "assistant_off":
      return card.safe_mode === null
        ? { id: newId("n"), at, kind: "notice", text: "Plutos's assistant isn't running. Asks wait until it's back.", action: "start_assistant" }
        : { id: newId("n"), at, kind: "notice", text: card.safe_mode };
    case "assistant_too_old":
      return { id: newId("n"), at, kind: "notice", text: "Plutos's assistant needs an update." };
  }
}

export function fileItem(f: HomeFile): Item {
  return {
    id: newId("f"),
    at: nowSecs(),
    kind: "file",
    token: f.token,
    name: f.name,
    folder: f.folder,
    size_kb: f.size_kb,
    modified_unix: f.modified_unix,
  };
}

/** "7:00, Weekdays" or "10 minute timer"; "Ready at 15:20" stands in the line below. */
export function clockTitle(r: HomeClockRow): string {
  return r.kind === "alarm" && r.when ? `${r.title}, ${r.when}` : r.title;
}

// ------------------------------------------------------------ jobs

const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const;
const DAY_NAMES: Record<string, string> = {
  mon: "Monday", tue: "Tuesday", wed: "Wednesday", thu: "Thursday", fri: "Friday", sat: "Saturday", sun: "Sunday",
};

/** "Every day at 8:00" / "Sundays at 18:00" / "When you ask". */
export function scheduleWords(s: HomeSchedule): string {
  switch (s.kind) {
    case "daily":
      return `Every day at ${s.at}`;
    case "weekly":
      return `${DAY_NAMES[s.day]}s at ${s.at}`;
    case "manual":
      return "When you ask";
  }
}

const SCOPE_WORDS = { files: "Your files", documents: "Your documents", apps: "Your apps", storage: "Disk space" } as const;
export function scopeWords(scope: keyof typeof SCOPE_WORDS): string {
  return SCOPE_WORDS[scope];
}

/** One line for a job in the rail: what it is doing, or when it runs next. */
export function railLine(j: HomeJob): string {
  if (j.state === "running") {
    return j.step !== null && j.of !== null ? `Step ${j.step} of ${j.of}` + (j.status ? `. ${j.status}` : "") : j.status || "Working";
  }
  if (j.state === "waiting") return j.status || "Needs your OK";
  if (j.state === "paused") return "Paused";
  return j.status || scheduleWords(j.schedule);
}

const PERIOD_AT: Record<string, string> = { morning: "08:00", evening: "18:00", night: "21:00", afternoon: "15:00" };

/** A clock time: "at 8", "at 8:30 pm", "at 20:00". The first one is the
 * job's. */
const AT_CLOCK = /\bat\s+(\d{1,2})(?::(\d{2}))?\s*(am|pm)?\b/i;
/** The part of the day said right after the clock time: "at 6 in the
 * evening", "at 6 o'clock in the evening", "at 6, in the evening". */
const PERIOD_AFTER = /^\s*(?:o['’]?clock\b)?\s*,?\s*(?:in the (morning|afternoon|evening)|at (night))\b/i;

/** "at 8", "at 8:30 pm", "at 20:00" as "HH:MM". A plain hour said with
 * `period` is read by it: afternoon or evening at 8 is 20:00, night at 11 is
 * 23:00, evening or night at 12 is midnight, and night at 1 to 5 stays the
 * small hours.
 * An am or pm, or a 24-hour time, is taken as it is. */
function clock(text: string, period = ""): string | null {
  const m = AT_CLOCK.exec(text);
  if (!m) return null;
  let h = Number(m[1]);
  const min = Number(m[2] ?? "0");
  const ap = m[3]?.toLowerCase();
  if (ap === "pm" && h < 12) h += 12;
  if (ap === "am" && h === 12) h = 0;
  if (!ap && h >= 1 && h <= 12) {
    if ((period === "afternoon" || period === "evening") && h < 12) h += 12;
    // An evening runs to midnight.
    if (period === "evening" && h === 12) h = 0;
    if (period === "night" && h >= 6) h = h === 12 ? 0 : h + 12;
  }
  if (h > 23 || min > 59) return null;
  return `${String(h).padStart(2, "0")}:${String(min).padStart(2, "0")}`;
}

/** "Wake me at 7 every weekday", "7 am alarm every day": anything about an alarm, which the
 * assistant sets or hands on. "An alarming report" is not one. */
const AN_ALARM = /\b(?:alarms?|wake (?:me|us)|get (?:me|us) up)\b/i;

/** Words that start a request rather than a question, one or more of them:
 * "Please, could you ...". */
const A_REQUEST = /^(?:please|can you|could you|will you|would you)\b[\s,]*/i;
/** Words that start a question, said with a question mark or not. */
const A_QUESTION = /^(?:how|what|why|when|where|who|whom|whose|which)\b/i;
/** Words that start a question with no question mark: "Do you back up my
 * photos ...", "Did my backup run ...", "Are there backups ...". "Do" with
 * a thing after it is a command ("Do the backup of my photos every
 * Sunday", "Do it every day"), so only a person may follow it. */
const ASKS_ABOUT =
  /^(?:do (?:you|i|we|they)|(?:does|did|is|are|was|were) (?:you|i|we|they|he|she|it|there|my|the|this|that))\b/i;
/** A command after a question: "Is my disk full? Check every morning and
 * tell me" is a job, when the command says when or the whole starts with
 * when ("Every morning, is my disk full? Tell me"). A bare "Tell me" after
 * a question is still the question. */
const A_COMMAND = /^(?:check|tell|let|remind|list|tidy|clean|clear|back up|send|show|find|keep|make|sum up|watch|move|run|give|empty|delete|update)\b/i;
const SAYS_WHEN = /\b(?:every|each)\b/i;
const STARTS_WITH_WHEN = /^(?:every|each)\b/i;
/** A request to be told something: "Can you tell me how many ...". */
const TO_BE_TOLD = /^(?:(?:tell|show) (?:me|us) |explain (?:to (?:me|us) )?)?(?:how|what|why|when|where|who|which|whether|if)\b/i;
/** A remark about someone's things: "My cat sleeps every afternoon". Not
 * "My bills: check them every Sunday", where the job comes after a colon or
 * a comma. */
const A_REMARK = /^(?:my|our|his|her|their)\b[^:;,]*\b(?:every|each)\b/i;
/** A wish about how the assistant answers, not a job: "Keep my answers
 * short", "Keep the tone friendly". Not "Keep my answers folder tidy". */
const STYLE_WORD = "(?:short|shorter|brief|friendly|simple|polite|formal|informal|casual|clear|concise|kind|plain|warm|gentle|direct|professional|light|serious|positive|neutral)";
const A_STYLE = new RegExp(
  `^keep (?:my|the|your|our) (?:answers?|repl(?:y|ies)|responses?|tone|words|language|messages?) ${STYLE_WORD}(?: and ${STYLE_WORD})?[.!]?$`,
  "i",
);

/** "every Sunday", "each evening", with the part of the day after a day's
 * name ("every Sunday evening"). */
const EVERY = /\b(?:every|each)\s+(day|morning|evening|night|afternoon|weekday|mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:r(?:s(?:day)?)?)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?)\b(?:\s+(morning|evening|night|afternoon))?/i;
/** More days after the first: "and Friday", ", Wednesday and Friday", "or Thu". */
const MORE_DAYS = /^(?:\s*(?:,|and\b|or\b|&)\s*(?:and\s+|or\s+)?(?:mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:r(?:s(?:day)?)?)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?)\b)+/i;
/** Another day said later as a schedule of its own: "and every Friday",
 * "; every Friday", "and every day", "Friday at 5", or "and (on) Fridays". A
 * day named in the task ("tell me about Monday and Tuesday") is not one. Full
 * names only, so "the beach and sun" is not one. */
const LATER_DAY =
  /(?:,|;|&|\band\b|\bor\b)\s*(?:every|each)\s+(?:day\b(?!['’])|(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday)s?\b)|\b(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday)s?\s+at\s+\d|(?:,|;|&|\band\b|\bor\b)\s*(?:on\s+)?(?:mondays|tuesdays|wednesdays|thursdays|fridays|saturdays|sundays)\b/i;
/** The job's clock time said right after when it runs: " at 9", ", at 8:30
 * pm", " at 9 o'clock". */
const CLOCK_NEXT = /^\s*,?\s*at\s+\d{1,2}(?::\d{2})?\s*(?:am|pm)?\b(?:\s*o['’]?clock\b)?/i;
/** The job's clock time said right before when it runs: "At 9 every evening". */
const CLOCK_BEFORE = /\bat\s+\d{1,2}(?::\d{2})?\s*(?:am|pm)?\s*$/i;

/** The words of what a job can't do yet: the schedule has every day or one
 * day of the week, and nothing else (#417). */
const WEEKDAYS_NOT_YET = "Plutos can't run a job on weekdays only yet. A job can run every day, or on one day of the week.";
const DAYS_NOT_YET = "Plutos can't run a job on more than one day of the week yet. A job can run every day, or on one day of the week.";

/** What the job does, with when it runs taken out: "Every evening at 9,
 * tell me what changed" is "tell me what changed". */
function withoutWhen(what: string): string {
  const e = EVERY.exec(what);
  if (!e) return what;
  let end = e.index + e[0].length;
  const time = CLOCK_NEXT.exec(what.slice(end));
  if (time) {
    end += time[0].length;
    const said = PERIOD_AFTER.exec(what.slice(end));
    if (said) end += said[0].length;
  }
  const before = what.slice(0, e.index).replace(CLOCK_BEFORE, "").replace(/[\s,]+$/, "");
  const after = what.slice(end).replace(/^[\s,]+/, "");
  return [before, after].filter(Boolean).join(" ");
}

/** A standing job drafted from what the person typed, when it reads as one
 * ("Every Sunday evening, check my bills"; "Keep my Downloads tidy").
 * A local rule, not the model: the person reads and changes the card before
 * anything starts. `null` when the text is an ordinary ask, or a job on days
 * a job can't run on yet (see `draftNotYet`). */
export function draftFrom(text: string): HomeJobSpec | null {
  const r = readJob(text);
  return typeof r === "string" ? null : r;
}

/** The words to show, in place of a draft, for a job on days a job can't
 * run on yet ("every weekday", "every Monday and Friday"); `null` for any
 * other text. Never a draft on other days than asked. */
export function draftNotYet(text: string): string | null {
  const r = readJob(text);
  return typeof r === "string" ? r : null;
}

function readJob(text: string): HomeJobSpec | string | null {
  const t = text.trim().replace(/\s+/g, " ");
  if (t.length < 8 || t.length > 400 || AN_ALARM.test(t)) return null;
  // A question is asked: "How many people visit Paris every day?". One that
  // asks for something to be done ("Can you check my bills every day?") is
  // a job.
  let rest = t;
  for (let m = A_REQUEST.exec(rest); m && m[0]; m = A_REQUEST.exec(rest)) rest = rest.slice(m[0].length);
  const request = rest !== t;
  const asked = t.includes("?");
  // A question followed by a command: the command is the job, and the
  // question only says what it is about.
  const after = asked ? t.slice(t.lastIndexOf("?") + 1).trim() : "";
  const jobAfter = A_COMMAND.test(after) && (SAYS_WHEN.test(after) || STARTS_WITH_WHEN.test(t));
  if (!jobAfter && (request ? TO_BE_TOLD.test(rest) : asked || A_QUESTION.test(t) || ASKS_ABOUT.test(t))) return null;
  if (A_REMARK.test(t) || A_STYLE.test(rest)) return null;
  const every = EVERY.exec(t);
  // "Keep my Downloads tidy", "Keep an eye on my disk": not "Keep in mind
  // that ..." or "Keep it short".
  const keep = /^keep\s+(?:my|the|our|all|an eye on|track of|watch)\b/i.test(rest);
  if (!every && !keep) return null;
  let schedule: HomeSchedule = { kind: "daily", at: "08:00" };
  if (every) {
    const word = every[1]!.toLowerCase();
    // A schedule has every day or one day of the week: never draft
    // weekdays as every day, or Monday and Friday as Mondays (#417).
    if (word === "weekday") return WEEKDAYS_NOT_YET;
    const dayEnd = every.index + every[0].indexOf(every[1]!) + every[1]!.length;
    if (DAYS.some((d) => word.startsWith(d)) && (MORE_DAYS.test(t.slice(dayEnd)) || LATER_DAY.test(t.slice(dayEnd)))) return DAYS_NOT_YET;
    // The part of the day: "every evening", "every Sunday evening", or one
    // said right after the job's clock time ("every day at 6 in the
    // evening"), never one that is part of the job ("tell me what happened
    // at night", "remind me what I planned at 6 in the evening").
    const time = AT_CLOCK.exec(t);
    const said = time ? PERIOD_AFTER.exec(t.slice(time.index + time[0].length)) : null;
    const later = said?.[1] ?? said?.[2];
    const period = (every[2] ?? (PERIOD_AT[word] ? word : later ?? "")).toLowerCase();
    const at = clock(t, period) ?? PERIOD_AT[period] ?? (DAYS.some((d) => word.startsWith(d)) ? "18:00" : "08:00");
    const day = DAYS.find((d) => word.startsWith(d));
    schedule = day ? { kind: "weekly", day, at } : { kind: "daily", at };
  }
  const what = t.replace(/^(?:please\s+|can you\s+|could you\s+)/i, "").replace(/[.?!]+$/, "");
  const words = (withoutWhen(what) || what).split(" ");
  const name = words.slice(0, 5).join(" ");
  return {
    name: name.charAt(0).toUpperCase() + name.slice(1),
    what: what.charAt(0).toUpperCase() + what.slice(1) + ".",
    schedule,
    looks_at: ["files", "documents"],
    does: "Looks, tells you what it found, and waits for you.",
    asks_first: ["Anything that changes or deletes something"],
    never: ["Send messages", "Spend money"],
  };
}

/** Things to try, on an empty Home. The last is word for word what the
 * assistant cleans up for without asking a model (pikko-agent's router). */
export const EXAMPLES = ["Find my electricity bill", "Every Sunday evening, check my bills", "Free up space"];

const NUMBERS = ["No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten"];
const count = (n: number) => NUMBERS[n] ?? String(n);

/** The line under the greeting: what is happening now. A job that waits for
 * an answer is still one of the jobs running. */
export function statusLine(running: number, waiting: number): string {
  const all = running + waiting;
  if (all === 0) return "Nothing is running.";
  if (running === 0) return waiting === 1 ? "One job needs your OK." : `${count(waiting)} jobs need your OK.`;
  const first = all === 1 ? "One job is running." : `${count(all)} jobs are running.`;
  if (waiting === 0) return first;
  return `${first} ${count(waiting)} ${waiting === 1 ? "needs" : "need"} your OK.`;
}

/** What is open under the home while it is up over the windows (a Super
 * tap): "Office is open.", "Office and Files are open.", "Office, Files and
 * Notes are open." Nothing when no app is. */
export function openLine(open: string[]): string {
  if (open.length === 0) return "";
  if (open.length === 1) return `${open[0]} is open.`;
  return `${open.slice(0, -1).join(", ")} and ${open[open.length - 1]} are open.`;
}

/** The line under the greeting: what is open in place of "Nothing is
 * running.", else before what the jobs are doing. */
export function helloLine(open: string[], running: number, waiting: number): string {
  const apps = openLine(open);
  if (!apps) return statusLine(running, waiting);
  return running + waiting === 0 ? apps : `${apps} ${statusLine(running, waiting)}`;
}

/** The side panel's apps: the name, and the desktop ids to try, in order
 * (the browser is one of two packages). */
export const APPS: { name: string; ids: string[] }[] = [
  { name: "Files", ids: ["org.pikkoos.Files.desktop"] },
  { name: "Office", ids: ["org.pikkoos.Office.desktop"] },
  { name: "Notes", ids: ["org.pikkoos.Notes.desktop"] },
  { name: "Photos", ids: ["org.pikkoos.Photos.desktop"] },
  { name: "Music", ids: ["org.pikkoos.Music.desktop"] },
  { name: "Browser", ids: ["firefox_firefox.desktop", "firefox.desktop"] },
  { name: "Calculator", ids: ["org.pikkoos.Calculator.desktop"] },
  { name: "Settings", ids: ["org.pikkoos.Settings.desktop"] },
];

/** What the greeting is drawn for: dark text on the pale dawn, white on the
 * other three, and a shade behind it on a person's own picture. */
export function backdropOf(wallpaper: string | null): "light" | "dark" | "photo" {
  return wallpaper === null ? "photo" : wallpaper === "dawn" ? "light" : "dark";
}

export function greeting(d: Date, name: string): string {
  const h = d.getHours();
  const part = h < 5 ? "Good evening" : h < 12 ? "Good morning" : h < 18 ? "Good afternoon" : "Good evening";
  return name ? `${part}, ${name}` : part;
}

export function sizeWords(kb: number | null): string {
  if (kb === null) return "";
  return kb >= 1024 ? `${(kb / 1024).toFixed(1)} MB` : `${kb} KB`;
}

/** The kind of file a name says, for the card's line and icon. */
export function fileKind(name: string): "Spreadsheet" | "Document" | "Slides" | "PDF" | "Picture" | "File" {
  const ext = name.split(".").pop()?.toLowerCase() ?? "";
  if (["xlsx", "xls", "ods", "csv"].includes(ext)) return "Spreadsheet";
  if (["docx", "doc", "odt", "txt", "md", "rtf"].includes(ext)) return "Document";
  if (["pptx", "ppt", "odp"].includes(ext)) return "Slides";
  if (ext === "pdf") return "PDF";
  if (["png", "jpg", "jpeg", "gif", "webp", "svg"].includes(ext)) return "Picture";
  return "File";
}

// ------------------------------------------------------------ the review card

/** A change that has a panel: created, moved (or renamed) and trashed. */
export function diffable(l: HomeReviewLine): boolean {
  return l.what === "created" || l.what === "moved" || l.what === "trashed";
}

/** How many changes the card counts: those still in place. */
export function changeCount(lines: HomeReviewLine[]): number {
  return lines.length;
}

/** A home-relative folder as words: "Documents › Bills"; the home itself is "Home". */
export function dirWords(d: string | null): string {
  if (!d) return "Home";
  return d.split("/").filter(Boolean).join(" › ") || "Home";
}

/** "5 changes to check", and what the card is once it is answered. */
export function reviewTitle(state: HomeReviewState, n: number): string {
  const c = `${n} ${n === 1 ? "change" : "changes"}`;
  switch (state) {
    case "open":
      return `${c} to check`;
    case "accepted":
      return `${c} accepted`;
    case "partly_undone":
      return `${c}, some put back`;
    case "all_undone":
      return `${c} put back`;
    case "closed_kept":
      return `${c} kept`;
  }
}

/** A day, like "14 January" (this year) or "14 January 2027". */
export function whenWords(unix: number): string {
  const d = new Date(unix * 1000);
  const same = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleDateString([], { day: "numeric", month: "long", ...(same ? {} : { year: "numeric" }) });
}

/** A line's sentence: `verb`, the bold name, `rest`; and a small note under it. */
export function lineWords(l: HomeReviewLine): { verb: string; rest: string; note: string } {
  const sameDir = l.from_dir === l.to_dir;
  switch (l.what) {
    case "created":
      return { verb: "Created", rest: l.to_dir ? ` in ${dirWords(l.to_dir)}` : "", note: l.summary_line };
    case "moved":
      return sameDir
        ? { verb: "Renamed", rest: "", note: l.summary_line }
        : { verb: "Moved", rest: ` to ${dirWords(l.to_dir)}`, note: `From ${dirWords(l.from_dir)}` };
    case "trashed":
      return { verb: "Moved", rest: " to the undo area", note: `From ${dirWords(l.from_dir)}` };
    case "edited":
      return { verb: "Changed", rest: "", note: l.summary_line };
    case "ran":
      return { verb: "Ran", rest: "", note: l.summary_line };
    case "screen":
      return { verb: "Used the screen in", rest: "", note: l.summary_line };
    case "drafted":
      return { verb: "Drafted", rest: "", note: l.summary_line };
    case "scheduled":
      return { verb: "Scheduled", rest: "", note: l.summary_line };
  }
}
