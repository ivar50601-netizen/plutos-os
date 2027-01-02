// App verbs: the named actions a page registers (`doc.export_pdf`,
// `notes.append`), which the agent calls by index, with or without a node.
// The page gives each one the next index from FIRST_APP_VERB (100), never
// reused while the page lives; the provider sends the descriptors with its
// snapshot, and in a diff when one is registered while it is observed.
//
// A verb's params are typed: string, number, boolean, one of a set, or a file
// token issued by Plutos. A raw path is never a param (F41): registerVerb
// refuses any other kind. An app's undo verb is `<namespace>.undo`, called
// with `{ token }`, the token its verbs returned (F23).
import { cpToUtf16, utf8Bytes } from "./text";
import {
  FIRST_APP_VERB,
  INVOKE_STATUSES,
  PARAM_KINDS,
  RISKS,
  STANDARD_VERBS,
  UNDO_KINDS,
  type ActionDescriptorJson,
  type InvokeStatus,
  type ParamSpecJson,
  type Risk,
  type UndoKind,
} from "./types";

export type ParamSpec = ParamSpecJson;

export interface VerbDescriptor {
  /** A dotted name, such as "doc.export_pdf". */
  id: string;
  /** Shown on approval cards, in the student's language. */
  label: string;
  params: ParamSpec[];
  risk: Risk;
  undo: UndoKind;
  /** The key the app binds to it, such as "Ctrl+S". */
  shortcut?: string;
}

export interface VerbResult {
  status: InvokeStatus;
  /** For undo "app": what `<namespace>.undo` takes back, at most 256 bytes
   * as UTF-8. */
  undoToken?: string;
  message?: string;
}

export type VerbRun = (params: Record<string, unknown>) => Promise<VerbResult>;

/** The apps whose undo verbs Plutos calls (`doc.undo` …). */
export const UNDO_NAMESPACES = ["doc", "sheet", "slides", "notes", "browser"] as const;
export type UndoNamespace = (typeof UNDO_NAMESPACES)[number];

/** An undo token is at most this many bytes as UTF-8. */
export const MAX_UNDO_TOKEN_BYTES = 256;
/** A descriptor is at most this many bytes as JSON (it rides in a frame). */
const MAX_DESCRIPTOR_BYTES = 8 * 1024;
const MAX_PARAMS = 16;
const MAX_CHOICES = 64;
const MAX_TEXT = 200;
const MAX_MESSAGE = 500;
const ID = /^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$/;
const PARAM_NAME = /^[a-z][a-z0-9_]*$/;
const MAX_INDEX = 0xffff_ffff;

export interface Registered {
  index: number;
  descriptor: Readonly<ActionDescriptorJson>;
  run: VerbRun;
}

const byIndex = new Map<number, Registered>();
const listeners = new Set<(d: Readonly<ActionDescriptorJson> | null) => void>();
let nextIndex = FIRST_APP_VERB;

/**
 * Registers an app verb; returns the function that unregisters it. Throws
 * (and uses no index) when the descriptor is malformed: a param kind other
 * than string, number, boolean, one_of or file_token throws "Verbs take no
 * raw paths.". An unregistered verb's index stays dead: invokes of it are
 * refused, and the verb registered again gets a new index.
 */
export function registerVerb(d: VerbDescriptor, run: VerbRun): () => void {
  const descriptor = checked(d);
  if (typeof run !== "function") throw new Error("A verb needs a function to run.");
  for (const r of byIndex.values()) {
    if (r.descriptor.id === descriptor.id) throw new Error(`Verb ${descriptor.id} is already registered.`);
  }
  if (nextIndex > MAX_INDEX) throw new Error("No verb indices are left.");
  const index = nextIndex++;
  const full: Readonly<ActionDescriptorJson> = Object.freeze({ index, ...descriptor });
  byIndex.set(index, { index, descriptor: full, run });
  for (const l of listeners) l(full);
  return () => {
    if (byIndex.get(index)?.run !== run) return;
    byIndex.delete(index);
    for (const l of listeners) l(null);
  };
}

/** Registers `<namespace>.undo`, which takes back what the namespace's verbs
 * did, given the token one of them returned. It has no undo of its own. */
export function registerUndoVerb(namespace: UndoNamespace, label: string, run: (token: string) => Promise<VerbResult>): () => void {
  return registerVerb(
    { id: `${namespace}.undo`, label, params: [{ name: "token", kind: "string" }], risk: "change", undo: "none" },
    (p) => run(p.token as string),
  );
}

/** The verb at `index`, if it is registered now. */
export function verbAt(index: number): Registered | undefined {
  return byIndex.get(index);
}

/** Every registered verb's descriptor, by index. */
export function verbDescriptors(): ActionDescriptorJson[] {
  return [...byIndex.values()].sort((a, b) => a.index - b.index).map((r) => copy(r.descriptor));
}

/** Calls `l` with each verb registered from now on, and with null when one is
 * unregistered; returns the unsubscribe. */
export function onVerbsChanged(l: (d: ActionDescriptorJson | null) => void): () => void {
  const f = (d: Readonly<ActionDescriptorJson> | null) => l(d && copy(d));
  listeners.add(f);
  return () => listeners.delete(f);
}

function copy(d: Readonly<ActionDescriptorJson>): ActionDescriptorJson {
  return structuredClone(d) as ActionDescriptorJson;
}

function checked(d: VerbDescriptor): Omit<ActionDescriptorJson, "index"> {
  if (!d || typeof d !== "object") throw new Error("A verb needs a descriptor.");
  if (typeof d.id !== "string" || d.id.length > MAX_TEXT || !ID.test(d.id) || d.id in STANDARD_VERBS) {
    throw new Error("A verb id is a dotted name, such as doc.export_pdf.");
  }
  if (typeof d.label !== "string" || d.label.trim() === "" || d.label.length > MAX_TEXT) {
    throw new Error(`Verb ${d.id} needs a short label.`);
  }
  if (!Array.isArray(d.params) || d.params.length > MAX_PARAMS) throw new Error(`Verb ${d.id} takes at most ${MAX_PARAMS} params.`);
  const names = new Set<string>();
  const params = d.params.map((p): ParamSpecJson => {
    // Any kind but the listed ones, `path` first among them, is refused:
    // a verb is handed file tokens issued by Plutos, never paths (F41).
    if (!p || !(PARAM_KINDS as readonly string[]).includes(p.kind)) throw new Error("Verbs take no raw paths.");
    if (typeof p.name !== "string" || !PARAM_NAME.test(p.name) || p.name.length > MAX_TEXT || names.has(p.name)) {
      throw new Error(`Verb ${d.id} has a bad or repeated param name.`);
    }
    names.add(p.name);
    if (p.kind !== "one_of") {
      if (p.choices !== undefined) throw new Error(`Only a one_of param has choices (${d.id}).`);
      return { name: p.name, kind: p.kind };
    }
    const choices = p.choices;
    if (
      !Array.isArray(choices) ||
      choices.length === 0 ||
      choices.length > MAX_CHOICES ||
      choices.some((c) => typeof c !== "string" || c.length > MAX_TEXT) ||
      new Set(choices).size !== choices.length
    ) {
      throw new Error(`The one_of param ${p.name} of ${d.id} needs distinct choices.`);
    }
    return { name: p.name, kind: p.kind, choices: [...choices] };
  });
  const isUndo = /\.undo$/.test(d.id);
  if (isUndo && !(params.length === 1 && params[0]!.name === "token" && params[0]!.kind === "string")) {
    throw new Error("An undo verb takes one string param, token.");
  }
  // `<namespace>.undo` is a change with no undo of its own, whatever the app
  // says (F23).
  const risk: Risk = isUndo ? "change" : d.risk;
  const undo: UndoKind = isUndo ? "none" : d.undo;
  if (!(RISKS as readonly string[]).includes(risk)) throw new Error(`Verb ${d.id} has an unknown risk.`);
  if (!(UNDO_KINDS as readonly string[]).includes(undo)) throw new Error(`Verb ${d.id} has an unknown undo kind.`);
  if ((risk === "send" || risk === "spend") && undo !== "none") {
    throw new Error("Send and spend verbs have no undo.");
  }
  if (d.shortcut !== undefined && (typeof d.shortcut !== "string" || d.shortcut.length > 64)) {
    throw new Error(`Verb ${d.id} has a bad shortcut.`);
  }
  const out: Omit<ActionDescriptorJson, "index"> = { id: d.id, label: d.label, params, risk, undo };
  if (d.shortcut) out.shortcut = d.shortcut;
  if (utf8Bytes(JSON.stringify(out)) > MAX_DESCRIPTOR_BYTES) {
    throw new Error(`Verb ${d.id}'s descriptor is too large.`);
  }
  return out;
}

/**
 * Checks invoke params against `specs`: every declared param present with a
 * value of its kind, nothing else. Returns the params to pass on (a fresh
 * object with only the declared names), or why they were refused.
 */
export function checkParams(
  specs: readonly ParamSpecJson[],
  params: unknown,
): { ok: Record<string, unknown> } | { refused: string } {
  const given: Record<string, unknown> = params && typeof params === "object" && !Array.isArray(params) ? (params as Record<string, unknown>) : {};
  const declared = new Set(specs.map((s) => s.name));
  for (const name of Object.keys(given)) {
    if (!declared.has(name)) return { refused: `Unknown param ${name.slice(0, 40)}.` };
  }
  const ok: Record<string, unknown> = {};
  for (const s of specs) {
    if (!Object.prototype.hasOwnProperty.call(given, s.name)) return { refused: `Missing param ${s.name}.` };
    const v = given[s.name];
    const fits =
      s.kind === "number"
        ? typeof v === "number" && Number.isFinite(v)
        : s.kind === "boolean"
          ? typeof v === "boolean"
          : s.kind === "one_of"
            ? typeof v === "string" && (s.choices ?? []).includes(v)
            : typeof v === "string";
    if (!fits) return { refused: `Param ${s.name} is not a ${s.kind}.` };
    ok[s.name] = v;
  }
  return { ok };
}

/**
 * What a verb's result becomes in the reply: a status from the list, a
 * message cut short, and an undo token only for a done verb with undo
 * "app". A token over MAX_UNDO_TOKEN_BYTES makes the result `failed`. The
 * token is never logged.
 */
export function verbReply(d: Readonly<ActionDescriptorJson>, r: unknown): VerbResult {
  if (!r || typeof r !== "object" || !(INVOKE_STATUSES as readonly unknown[]).includes((r as VerbResult).status)) {
    return { status: "failed", message: "The app gave no result." };
  }
  const { status, undoToken, message } = r as VerbResult;
  const out: VerbResult = { status };
  if (typeof message === "string" && message !== "") out.message = shortMessage(message);
  if (status === "done" && d.undo === "app" && typeof undoToken === "string" && undoToken !== "") {
    if (utf8Bytes(undoToken) > MAX_UNDO_TOKEN_BYTES) {
      return { status: "failed", message: "Undo token too long." };
    }
    out.undoToken = undoToken;
  }
  return out;
}

/** `m` cut to MAX_MESSAGE code points. */
export function shortMessage(m: string): string {
  return m.length > MAX_MESSAGE ? m.slice(0, cpToUtf16(m, MAX_MESSAGE)) : m;
}
