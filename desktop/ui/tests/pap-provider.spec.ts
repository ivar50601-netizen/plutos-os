// The PAP web provider (packages/app/src/pap): the page <-> host JSON contract (the
// app bridge's types, generated into src/gen/apps) against
// core/pap-schema/proto/pap-v1.proto, the frames it sends for the fixture pages in
// src/surfaces/testpage/pap/fixture.ts (window.__papFrames), and how it runs
// the invokes it is sent (standard verbs and app verbs).
import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import ts from "typescript";
import { appCalls, clearCalls, emitApp, mount, mountApp } from "./harness";
import * as pap from "@plutos/app/pap/types";
import type {
  PapPageFrame,
  PapPageNode,
  PapSnapshotFrame,
  PapTextDeltaFrame,
  PapDiffFrame,
  PapPageInvoke,
  PapPageResult,
} from "@plutos/app/pap/types";
import { cpLength, cpToUtf16, splitText, textDelta, utf16ToCp } from "@plutos/app/pap/text";

const REPO = resolve(import.meta.dirname, "../../..");
const PROTO = readFileSync(resolve(REPO, "core/pap-schema/proto/pap-v1.proto"), "utf8");
const TYPES = readFileSync(resolve(import.meta.dirname, "../packages/app/src/pap/types.ts"), "utf8");
const GEN = resolve(import.meta.dirname, "../src/gen/apps");
const SCHEMA_LIB = readFileSync(resolve(REPO, "core/pap-schema/src/lib.rs"), "utf8");

// ---------------------------------------------------------------------------
// Reading the proto and the generated types
// ---------------------------------------------------------------------------

/** Every message's field names (oneof members included, reserved left out),
 * and how many `= N;` lines its block has. */
function protoMessages(): Map<string, string[]> {
  const out = new Map<string, string[]>();
  numbered.clear();
  const body = PROTO.replace(/\/\/[^\n]*/g, "");
  for (const m of body.matchAll(/\bmessage\s+(\w+)\s*\{/g)) {
    // The message's own block, braces balanced (oneof blocks sit inside).
    let depth = 0;
    let i = m.index! + m[0].length - 1;
    const start = i;
    for (; i < body.length; i++) {
      if (body[i] === "{") depth++;
      if (body[i] === "}" && --depth === 0) break;
    }
    const block = body.slice(start + 1, i);
    const fields = [...block.matchAll(/^\s*(?:optional\s+|repeated\s+)?[\w.]+\s+(\w+)\s*=\s*\d+\s*;/gm)].map((f) => f[1]!);
    out.set(m[1]!, fields);
    numbered.set(m[1]!, [...block.matchAll(/=\s*\d+\s*;/g)].length);
  }
  return out;
}

const numbered = new Map<string, number>();

/** An enum's value names, in order, with their numbers. */
function protoEnum(name: string): [string, number][] {
  const block = new RegExp(`enum\\s+${name}\\s*\\{([^}]*)\\}`).exec(PROTO)![1]!.replace(/\/\/[^\n]*/g, "");
  return [...block.matchAll(/(\w+)\s*=\s*(\d+)\s*;/g)].map((v) => [v[1]!, Number(v[2])]);
}

/** The property names of a generated type (src/gen/apps/<name>.ts, an
 * object type the app bridge exports with ts-rs). */
function tsFields(name: string): string[] {
  const file = ts.createSourceFile(`${name}.ts`, readFileSync(resolve(GEN, `${name}.ts`), "utf8"), ts.ScriptTarget.Latest, true);
  let lit: ts.TypeLiteralNode | undefined;
  file.forEachChild((n) => {
    if (ts.isTypeAliasDeclaration(n) && n.name.text === name && ts.isTypeLiteralNode(n.type)) lit = n.type;
  });
  if (!lit) throw new Error(`src/gen/apps has no object type ${name}`);
  return lit.members.flatMap((m) => (m.name && (ts.isIdentifier(m.name) || ts.isStringLiteral(m.name)) ? [m.name.text] : []));
}

/** The names types.ts declares itself (interfaces and type aliases), not
 * those it re-exports. */
function ownDeclarations(): string[] {
  const file = ts.createSourceFile("types.ts", TYPES, ts.ScriptTarget.Latest, true);
  const out: string[] = [];
  file.forEachChild((n) => {
    if (ts.isInterfaceDeclaration(n) || ts.isTypeAliasDeclaration(n)) out.push(n.name.text);
  });
  return out;
}

const camel = (s: string) => s.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
const upperCamel = (s: string) => s.toLowerCase().replace(/(^|_)([a-z0-9])/g, (_, _u: string, c: string) => c.toUpperCase());

/** Proto message -> the generated type that is its JSON twin. A frame's twin
 * is its body: types.ts adds `kind` (PapPageFrame is tagged by it). */
const TWINS: Record<string, string> = {
  Node: "PapPageNode",
  Value: "PapValueJson",
  Rect: "PapRect",
  Relation: "PapRelationJson",
  TextInfo: "PapTextInfoJson",
  Snapshot: "PapSnapshotFrame",
  Diff: "PapDiffFrame",
  TextDelta: "PapTextDeltaFrame",
  Settle: "PapSettleFrame",
  Activated: "PapActivatedFrame",
  ActionDescriptor: "VerbDescriptorView",
  ParamSpec: "ParamSpecView",
  Invoke: "PapPageInvoke",
  InvokeResult: "PapPageResult",
};
/** Proto messages with no JSON twin of their own: list wrappers (sent as
 * plain arrays), ParamValue (PapPageInvoke.params is a record) and Hello
 * (the compositor's hello request says it instead). */
// InvokeExpect: what the helper judged a press on an outside page as (Task
// 45m); the page reads it with readExpect (pap/outside.ts), beside the invoke.
const NO_TWIN = new Set(["IdList", "U32List", "RelationList", "ParamValue", "Hello", "InvokeExpect"]);
/** Proto fields with no JSON twin: the page sends strings inline, so the
 * string table (new_strings) is the host's alone, and a test build of the
 * host stamps its idle frames itself (test_sent_unix_us, Task 30). */
// site_ref: a web document's site, set only by the helper from what the
// browser reports (Task 44a); a page never names its own.
// approved_risk and expect: the helper's, sent beside the invoke's data
// (approvedRisk, expect), never part of what a page's invoke holds (Task 45m).
const HOST_ONLY = new Set(["new_strings", "test_sent_unix_us", "site_ref", "approved_risk", "expect"]);
/** Fields a page frame (Pap*Frame) has beside its body: header fields. */
const FRAME_HEADER = new Set(["seq", "kind"]);

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

async function open(page: Page, fixture: string, observe = true, extra = "") {
  await mount(page, "testpage", [], { query: `?probe=pap&fixture=${fixture}${observe ? "" : "&observe=0"}${extra}` });
}

function frames(page: Page): Promise<PapPageFrame[]> {
  return page.evaluate(() => structuredClone(window.__papFrames!));
}

/** Two animation frames and a moment: any batched diff has been sent. */
function settled(page: Page) {
  return page.evaluate(
    () => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 50)))),
  );
}

/** The frames of the first complete snapshot part sequence, from `from`. */
async function firstSnapshot(page: Page, from = 0): Promise<PapPageFrame[]> {
  await expect
    .poll(async () => (await frames(page)).slice(from).some((f) => f.kind === "snapshot" && !f.more))
    .toBe(true);
  const all = (await frames(page)).slice(from);
  const end = all.findIndex((f) => f.kind === "snapshot" && !f.more);
  return all.slice(0, end + 1);
}

function nodesOf(seq: PapPageFrame[]): PapPageNode[] {
  return seq.flatMap((f) => (f.kind === "snapshot" ? f.nodes : []));
}

function jsonBytes(f: unknown): number {
  return Buffer.byteLength(JSON.stringify(f), "utf8");
}

/** Applies text deltas to `value` in code points, as the host's mirror does. */
function applyDeltas(value: string, deltas: PapTextDeltaFrame[]): string {
  let cps = [...value];
  for (const d of deltas) {
    expect(d.start + d.deleteLen).toBeLessThanOrEqual(cps.length);
    cps = [...cps.slice(0, d.start), ...d.insert, ...cps.slice(d.start + d.deleteLen)];
  }
  return cps.join("");
}

/** Default values, as an upsert sends them to unset a field. */
function isDefault(v: unknown): boolean {
  if (v === "" || v === 0 || v === undefined) return true;
  if (Array.isArray(v)) return v.length === 0;
  if (v && typeof v === "object") {
    const o = v as Record<string, unknown>;
    if ("x" in o && "w" in o) return !o.x && !o.y && !o.w && !o.h;
    return Object.keys(o).length === 0;
  }
  return false;
}

function normal(n: PapPageNode): Record<string, unknown> {
  return Object.fromEntries(Object.entries(n).filter(([, v]) => !isDefault(v)));
}

/** The host's copy of the tree, built from frames as pap-tree applies them,
 * checking each frame names only nodes the host has. */
class Mirror {
  nodes = new Map<number, PapPageNode>();
  root = 0;
  focus = 0;
  private staged: Map<number, PapPageNode> | null = null;

  apply(f: PapPageFrame) {
    if (f.kind === "snapshot") {
      this.staged ??= new Map();
      for (const n of f.nodes) this.staged.set(n.id, { ...n });
      if (!f.more) {
        this.nodes = this.staged;
        this.staged = null;
        this.root = f.root;
        this.focus = f.focus ?? 0;
      }
      return;
    }
    if (f.kind === "text_delta") {
      const n = (this.staged ?? this.nodes).get(f.node);
      expect(n, `text_delta for unknown node ${f.node}`).toBeDefined();
      const cps = [...(n!.value?.text ?? "")];
      expect(f.start + f.deleteLen).toBeLessThanOrEqual(cps.length);
      n!.value = { text: [...cps.slice(0, f.start), ...f.insert, ...cps.slice(f.start + f.deleteLen)].join("") };
      return;
    }
    if (f.kind !== "diff") return;
    for (const u of f.upserts) {
      const old = this.nodes.get(u.id);
      if (!old) expect(u.role, `upsert of unknown node ${u.id} is whole`).toBeDefined();
      this.nodes.set(u.id, { ...old, ...u });
    }
    for (const id of f.removed) {
      expect(this.nodes.has(id), `removed unknown node ${id}`).toBe(true);
      const stack = [id];
      while (stack.length) {
        const n = this.nodes.get(stack.pop()!);
        if (!n) continue;
        this.nodes.delete(n.id);
        stack.push(...(n.children ?? []));
      }
      for (const n of this.nodes.values()) if (n.children?.includes(id)) n.children = n.children.filter((c) => c !== id);
    }
    if (f.focus !== undefined) this.focus = f.focus;
    // After every frame, every listed child is a node the host has.
    const unknown: string[] = [];
    for (const n of this.nodes.values()) {
      for (const c of n.children ?? []) if (!this.nodes.has(c)) unknown.push(`${n.id} -> ${c}`);
    }
    expect(unknown, "children the host lacks").toEqual([]);
  }

  /** The nodes, defaults dropped, by id. */
  view() {
    return new Map([...this.nodes].map(([id, n]) => [id, normal(n)]));
  }
}

/** Applies `fs` to `m`; then asks the page for a fresh snapshot and checks
 * the host's copy equals it exactly. */
async function expectMirrorMatches(page: Page, m: Mirror, fs: PapPageFrame[]) {
  for (const f of fs) m.apply(f);
  const from = (await frames(page)).length;
  await page.evaluate(() => window.__papProvider!.snapshot());
  const fresh = new Mirror();
  for (const f of await firstSnapshot(page, from)) fresh.apply(f);
  expect(m.root).toBe(fresh.root);
  expect(m.focus).toBe(fresh.focus);
  expect([...m.view().keys()].sort((a, b) => a - b)).toEqual([...fresh.view().keys()].sort((a, b) => a - b));
  expect(m.view()).toEqual(fresh.view());
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

test("contract names match pap-v1.proto", () => {
  const messages = protoMessages();
  // Every field line was read (none missed by the parser), and every message
  // has a twin or is listed as having none.
  for (const [message, fields] of messages) {
    expect(fields.length, `${message} field lines`).toBe(numbered.get(message));
    expect(message in TWINS || NO_TWIN.has(message), `${message} has a twin in src/gen/apps`).toBe(true);
  }
  for (const [message, twin] of Object.entries(TWINS)) {
    const fields = messages.get(message);
    expect(fields, `proto message ${message}`).toBeDefined();
    // *_ref fields are sent inline under the name without _ref; reserved 6
    // (Invoke.wait_for) is not a field, so it is never read.
    const want = fields!.filter((f) => !HOST_ONLY.has(f)).map((f) => camel(f.replace(/_ref$/, "")));
    const got = tsFields(twin).filter((f) => !(twin.endsWith("Frame") && FRAME_HEADER.has(f)));
    expect([...got].sort(), `${twin} mirrors ${message}`).toEqual([...want].sort());
  }
  expect(tsFields("PapPageInvoke")).not.toContain("waitFor");
  // types.ts declares none of the twins itself: it re-exports the bridge's.
  const own = ownDeclarations();
  for (const twin of [...Object.values(TWINS), "ActionDescriptorJson", "ParamSpecJson"]) {
    if (own.includes(twin)) expect(TYPES, `${twin} in types.ts`).toMatch(new RegExp(`export type ${twin} = (Extract<|\\w+;)`));
  }
  expect(TYPES).not.toMatch(/^export interface /m);

  // Roles: AccessKit's variant names with the proto's numbers, ROLE_DESKTOP
  // = 1000 included.
  const roles = protoEnum("Role").map(([n, v]) => [upperCamel(n.replace(/^ROLE_/, "")), v]);
  expect(Object.entries(pap.ROLES)).toEqual(roles);
  expect(pap.ROLES.Desktop).toBe(1000);
  expect(pap.ROLES.TextInput).toBe(17);

  // The string enums are the proto's names without prefix, in lower case.
  const names = (e: string, prefix: string) =>
    protoEnum(e)
      .filter(([n]) => !n.endsWith("_UNSPECIFIED"))
      .map(([n]) => n.slice(prefix.length).toLowerCase());
  expect([...pap.PARAM_KINDS]).toEqual(names("ParamKind", "PARAM_KIND_"));
  expect([...pap.RISKS]).toEqual(names("Risk", "RISK_"));
  expect([...pap.UNDO_KINDS]).toEqual(names("UndoKind", "UNDO_KIND_"));
  expect([...pap.INVOKE_STATUSES]).toEqual(names("InvokeStatus", "INVOKE_STATUS_"));
  expect([...pap.RELATION_KINDS]).toEqual(names("RelationKind", "RELATION_KIND_"));

  // State bits and part limits as pap-schema has them.
  const rustConst = (name: string) => {
    const m = new RegExp(`pub const ${name}: \\w+ = ([^;]+);`).exec(SCHEMA_LIB);
    expect(m, name).not.toBeNull();
    const [a, op, b] = m![1]!.replaceAll("_", "").split(/\s*(<<|\*)\s*/);
    return op === "<<" ? Number(a) << Number(b) : op === "*" ? Number(a) * Number(b) : Number(a);
  };
  for (const [bit, value] of Object.entries(pap.STATE)) expect(value, bit).toBe(rustConst(bit));
  expect(Object.keys(pap.STATE)).toHaveLength(12);
  expect(pap.MAX_PART_BYTES).toBe(rustConst("MAX_PART_BYTES"));
  expect(pap.MAX_PART_NODES).toBe(rustConst("MAX_PART_NODES"));
  expect(pap.LONG_VALUE_BYTES).toBe(rustConst("LONG_VALUE_BYTES"));
  expect(pap.STANDARD_VERBS).toEqual({
    press: 1,
    focus: 2,
    set_value: 3,
    select: 4,
    expand: 5,
    collapse: 6,
    scroll_into_view: 7,
    scroll_by: 8,
    context_menu: 9,
  });
  expect(pap.FIRST_APP_VERB).toBe(100);
});

test("deadline is a u64 decimal string compared without precision loss", () => {
  expect(pap.isLate("1765000000123", 1765000000123)).toBe(false);
  expect(pap.isLate("1765000000123", 1765000000124)).toBe(true);
  // Past 2^53 a JS number can't hold it; the string still compares exactly.
  expect(pap.isLate("18446744073709551615", Date.now())).toBe(false);
  expect(pap.isLate("9007199254740993", 9007199254740992)).toBe(false);
  // Anything that is not a u64 in decimal is late: the invoke never runs.
  for (const bad of ["", "-1", "1e3", "0x10", " 5", "18446744073709551616", "1.5"]) {
    expect(pap.isLate(bad, 0), bad).toBe(true);
  }
});

test("text offsets count code points, not UTF-16 units", () => {
  const tamil = "தமிழ்"; // 5 code points, 5 UTF-16 units, 15 UTF-8 bytes
  const s = `${tamil} 😀x`; // 8 code points, 9 UTF-16 units
  expect(cpLength(tamil)).toBe(5);
  expect(cpLength(s)).toBe(8);
  expect(utf16ToCp(s, s.length)).toBe(8);
  expect(utf16ToCp(s, 6)).toBe(6); // before the emoji
  expect(utf16ToCp(s, 8)).toBe(7); // after it
  expect(utf16ToCp(s, 7)).toBe(6); // inside it: clamped to its start
  expect(cpToUtf16(s, 7)).toBe(8);
  expect(textDelta(s, `${s}!`)).toEqual({ start: 8, deleteLen: 0, insert: "!" });
  expect(textDelta(`${tamil} 😀`, `${tamil} 😀 வணக்கம்`)).toEqual({ start: 7, deleteLen: 0, insert: " வணக்கம்" });
  // Two emoji share their high surrogate: the edit never splits a pair.
  expect(textDelta("a😀b", "a😁b")).toEqual({ start: 1, deleteLen: 1, insert: "😁" });
  expect(textDelta("😀😀", "😀")).toEqual({ start: 1, deleteLen: 1, insert: "" });
  expect(textDelta("தமிழ்", "தமிழ")).toEqual({ start: 4, deleteLen: 1, insert: "" });
  expect(textDelta("same", "same")).toBeNull();
  // Cut for frames: every piece fits as JSON, pieces join back, and no
  // piece ends inside a surrogate pair.
  const long = `"${"😀தமிழ்\\\n".repeat(3000)}`;
  const pieces = splitText(long, 4096);
  expect(pieces.join("")).toBe(long);
  for (const p of pieces) {
    expect(Buffer.byteLength(JSON.stringify(p))).toBeLessThanOrEqual(4096);
    expect(/[\uD800-\uDBFF]$/.test(p)).toBe(false);
  }
});

test("first frame is a snapshot with keys and roles", async ({ page }) => {
  await open(page, "basic");
  const seq = await firstSnapshot(page);
  expect(seq[0]).toMatchObject({ seq: 1, kind: "snapshot" });
  seq.forEach((f, i) => expect(f.seq).toBe(i + 1));
  const nodes = nodesOf(seq);
  const save = nodes.find((n) => n.key === "save");
  expect(save).toMatchObject({ key: "save", role: "Button", name: "Save" });
  expect(save!.states! & pap.STATE.ENABLED).toBeTruthy();
  expect(save!.actions).toContain(pap.STANDARD_VERBS.press);
  expect(nodes.find((n) => n.key === "notes")).toMatchObject({ role: "MultilineTextInput", name: "Notes" });
  expect(nodes.find((n) => n.name === "Practice")).toMatchObject({ role: "Heading" });
  expect(nodes.find((n) => n.name === "Help")).toMatchObject({ role: "Link" });
  // The root is the provider's root and lists its children in order.
  const snap = seq[0] as PapSnapshotFrame;
  const root = nodes.find((n) => n.id === snap.root)!;
  expect(root.name).toBe("PAP fixture");
  expect(root.children).toContain(save!.id);
  // Bounds are the element's rectangle in surface pixels.
  const rect = await page.locator("[data-pap-key=save]").evaluate((b) => {
    const r = b.getBoundingClientRect();
    return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
  });
  expect(save!.bounds).toEqual(rect);
  // No helper-only bit, ever.
  for (const n of nodes) expect((n.states ?? 0) & pap.STATE.HIDDEN).toBe(0);
});

test("see-only areas carry the SEE_ONLY bit, descendants and all", async ({ page }) => {
  await open(page, "seeonly");
  const seq = await firstSnapshot(page);
  const nodes = nodesOf(seq);
  const bit = (k: string) => (nodes.find((n) => n.key === k)!.states ?? 0) & pap.STATE.SEE_ONLY;
  expect(pap.STATE.SEE_ONLY).toBe(1 << 11);
  expect(bit("area")).toBeTruthy();
  expect(bit("inside")).toBeTruthy();
  expect(bit("outside")).toBe(0);
  expect(bit("mover")).toBe(0);
  const mover = nodes.find((n) => n.key === "mover")!;
  await settled(page);
  const before = (await frames(page)).length;
  await page.locator("[data-pap-key=mover]").evaluate((b) => document.querySelector("[data-pap-key=area]")!.append(b));
  await expect
    .poll(async () =>
      (await frames(page))
        .slice(before)
        .flatMap((f) => (f.kind === "diff" ? f.upserts : []))
        .some((u) => u.id === mover.id && ((u.states ?? 0) & pap.STATE.SEE_ONLY) !== 0),
    )
    .toBe(true);
});

test("canvases, videos and marked elements are canvas nodes", async ({ page }) => {
  await open(page, "canvas");
  const nodes = nodesOf(await firstSnapshot(page));
  const by = (k: string) => nodes.find((n) => n.key === k)!;
  expect(by("bold")).toMatchObject({ role: "Button", name: "Bold" });
  expect(by("drawing")).toMatchObject({ role: "Canvas", name: "Drawing" });
  expect(by("clip")).toMatchObject({ role: "Canvas", name: "Clip" });
  expect(by("slide")).toMatchObject({ role: "Canvas", name: "Slide 1" });
  // A canvas is pixels: nothing inside it is read, but a secure part in it
  // is still a node, so its bounds can be blacked out (and never a value).
  const pin = by("pin");
  expect(pin).toMatchObject({ role: "PasswordInput" });
  expect(pin.value).toBeUndefined();
  expect(pin.bounds!.w).toBeGreaterThan(0);
  expect(by("slide").children ?? []).toEqual([pin.id]);
  expect(nodes.some((n) => n.name === "Inner" || (n.name ?? "").includes("Quarterly"))).toBe(false);
  // Its siblings stay a tree.
  const bar = nodes.find((n) => n.role === "Toolbar" && n.name === "Format")!;
  expect(bar.children).toContain(by("bold").id);
});

test("changing one attribute sends one field", async ({ page }) => {
  await open(page, "basic");
  const seq = await firstSnapshot(page);
  const save = nodesOf(seq).find((n) => n.key === "save")!;
  await settled(page);
  const before = (await frames(page)).length;
  await page.locator("[data-pap-key=save]").evaluate((b) => ((b as HTMLButtonElement).disabled = true));
  await expect.poll(async () => (await frames(page)).length).toBeGreaterThan(before);
  await settled(page);
  const after = (await frames(page)).slice(before);
  expect(after).toHaveLength(1);
  const diff = after[0] as PapDiffFrame;
  expect(diff.kind).toBe("diff");
  expect(diff.seq).toBe(before + 1);
  expect(diff.removed).toEqual([]);
  expect(diff.more).toBe(false);
  expect(diff.upserts).toEqual([{ id: save.id, states: save.states! & ~pap.STATE.ENABLED }]);
});

test("password input never carries a value", async ({ page }) => {
  await open(page, "basic");
  const seq = await firstSnapshot(page);
  const pw = nodesOf(seq).find((n) => n.key === "password")!;
  expect(pw.role).toBe("PasswordInput");
  expect(pw.states! & pap.STATE.SECURE).toBeTruthy();
  expect(pw).not.toHaveProperty("value");
  expect(pw.actions ?? []).not.toContain(pap.STANDARD_VERBS.set_value);

  await page.locator("[data-pap-key=password]").click();
  await page.keyboard.type("xyzzy");
  await settled(page);
  // Shown as text ("show password") it is still secure for its lifetime.
  await page.locator("[data-pap-key=password]").evaluate((i) => ((i as HTMLInputElement).type = "text"));
  await page.keyboard.type("plugh");
  await settled(page);
  await page.evaluate(() => window.__papProvider!.snapshot());
  await settled(page);

  const all = await frames(page);
  const text = JSON.stringify(all);
  for (const secret of ["hunter2", "xyzzy", "plugh"]) expect(text).not.toContain(secret);
  expect(all.filter((f) => f.kind === "text_delta" && f.node === pw.id)).toEqual([]);
  for (const f of all) {
    const ns = f.kind === "snapshot" ? f.nodes : f.kind === "diff" ? f.upserts : [];
    for (const n of ns.filter((n) => n.id === pw.id)) {
      expect(n).not.toHaveProperty("value");
      expect(n).not.toHaveProperty("text");
      if (n.states !== undefined) expect(n.states & pap.STATE.SECURE).toBeTruthy();
    }
  }
});

test("typing in a long textarea sends text deltas", async ({ page }) => {
  await open(page, "typing");
  const seq = await firstSnapshot(page);
  const essay = nodesOf(seq).find((n) => n.key === "essay")!;
  const original = await page.evaluate(() => window.__papExpected!);
  expect(Buffer.byteLength(original)).toBeGreaterThanOrEqual(10_000);
  expect(essay.value).toEqual({ text: original });

  await page.locator("[data-pap-key=essay]").evaluate((t) => {
    const a = t as HTMLTextAreaElement;
    a.focus();
    a.setSelectionRange(a.value.length, a.value.length);
  });
  await settled(page);
  const before = (await frames(page)).length;
  await page.keyboard.type("abc");
  await settled(page);
  const after = (await frames(page)).slice(before);
  expect(after.filter((f) => f.kind === "snapshot")).toEqual([]);
  const deltas = after.filter((f): f is PapTextDeltaFrame => f.kind === "text_delta");
  expect(deltas.length).toBeGreaterThanOrEqual(1);
  expect(deltas.length).toBeLessThanOrEqual(3);
  for (const d of deltas) expect(d.node).toBe(essay.id);
  // The first insert lands after the Tamil and emoji text, in code points.
  expect(deltas[0]!.start).toBe([...original].length);
  expect(applyDeltas(original, deltas)).toBe(`${original}abc`);
  // No diff resends the value; the caret is in code points too.
  const ups = after.flatMap((f) => (f.kind === "diff" ? f.upserts : [])).filter((n) => n.id === essay.id);
  for (const u of ups) expect(u).not.toHaveProperty("value");
  const caret = ups.flatMap((u) => (u.text?.caret !== undefined ? [u.text.caret] : [])).at(-1);
  expect(caret).toBe([...original].length + 3);
});

test("caret and selection count code points", async ({ page }) => {
  await open(page, "basic");
  const seq = await firstSnapshot(page);
  const notes = nodesOf(seq).find((n) => n.key === "notes")!;
  await page.locator("[data-pap-key=notes]").evaluate((t) => {
    const a = t as HTMLTextAreaElement;
    a.focus();
    a.value = "தமிழ் 😀 ok"; // 10 code points, 11 UTF-16 units
    a.dispatchEvent(new Event("input", { bubbles: true }));
    a.setSelectionRange(6, 8); // the emoji
  });
  await settled(page);
  await page.evaluate(() => window.__papProvider!.snapshot());
  const all = await frames(page);
  const last = all.findLastIndex((f) => f.kind === "snapshot" && f.seq > seq.length);
  const fresh = nodesOf(all.slice(0, last + 1).slice(seq.length)).filter((n) => n.id === notes.id).at(-1)!;
  expect(fresh.value).toEqual({ text: "தமிழ் 😀 ok" });
  expect(fresh.text).toEqual({ caret: 7, selectionStart: 6, selectionEnd: 7 });
  expect(fresh.states! & pap.STATE.FOCUSED).toBeTruthy();
  const focus = (all[last] as PapSnapshotFrame).focus;
  expect(focus).toBe(notes.id);
});

test("long_doc_is_sent_in_parts", async ({ page }) => {
  await open(page, "longdoc");
  const seq = await firstSnapshot(page);
  const text = await page.evaluate(() => window.__papExpected!);
  expect(Buffer.byteLength(text)).toBeGreaterThanOrEqual(300_000);
  for (const f of seq) expect(jsonBytes(f), `frame ${f.seq}`).toBeLessThanOrEqual(pap.MAX_PART_BYTES);
  const doc = nodesOf(seq).find((n) => n.key === "doc")!;
  expect(doc.role).toBe("MultilineTextInput");
  expect(doc.value).toEqual({ text: "" });
  // The deltas sit inside the sequence: after the part with the node,
  // before the last part.
  const nodePart = seq.findIndex((f) => f.kind === "snapshot" && f.nodes.some((n) => n.id === doc.id));
  const deltaAt = seq.flatMap((f, i) => (f.kind === "text_delta" ? [i] : []));
  expect(deltaAt.length).toBeGreaterThanOrEqual(5);
  expect(Math.min(...deltaAt)).toBeGreaterThan(nodePart);
  expect(seq.at(-1)).toMatchObject({ kind: "snapshot", more: false });
  for (const f of seq.slice(0, -1)) if (f.kind === "snapshot") expect(f.more).toBe(true);
  const deltas = seq.filter((f): f is PapTextDeltaFrame => f.kind === "text_delta");
  let got = "";
  for (const d of deltas) {
    expect(d).toMatchObject({ node: doc.id, deleteLen: 0, start: [...got].length });
    got += d.insert;
  }
  expect(got).toBe(text);
});

test("parts never exceed 2,000 nodes", async ({ page }) => {
  await open(page, "many");
  const seq = await firstSnapshot(page);
  const parts = seq.filter((f): f is PapSnapshotFrame => f.kind === "snapshot");
  expect(parts.length).toBeGreaterThanOrEqual(3);
  for (const p of parts) {
    expect(p.nodes.length).toBeLessThanOrEqual(pap.MAX_PART_NODES);
    expect(jsonBytes(p)).toBeLessThanOrEqual(pap.MAX_PART_BYTES);
    expect(p.root).toBe(parts[0]!.root);
  }
  const buttons = nodesOf(seq).filter((n) => n.role === "Button");
  expect(buttons).toHaveLength(5000);
  // Scrolled out of the surface: offscreen.
  const last = buttons.find((n) => n.name === "Item 5000")!;
  expect(last.states! & pap.STATE.OFFSCREEN).toBeTruthy();
  expect(buttons.find((n) => n.name === "Item 1")!.states! & pap.STATE.OFFSCREEN).toBe(0);
});

test("5,000-row grid sends visible rows and a count", async ({ page }) => {
  await open(page, "grid");
  const seq = await firstSnapshot(page);
  const nodes = nodesOf(seq);
  const grid = nodes.find((n) => n.key === "marks")!;
  expect(grid).toMatchObject({ role: "Grid", name: "Marks", rowCount: 5000 });
  const visible = () =>
    page.locator("[data-pap-key=marks]").evaluate((g) => {
      const box = g.getBoundingClientRect();
      return [...g.querySelectorAll("[role=row]")]
        .filter((r) => {
          const b = r.getBoundingClientRect();
          return b.bottom > box.top && b.top < box.bottom;
        })
        .map((r) => [...r.children].map((c) => c.textContent).join(" "));
    });
  const want = await visible();
  expect(want.length).toBeGreaterThan(0);
  expect(want.length).toBeLessThan(40);
  const rows = nodes.filter((n) => n.role === "Row");
  expect(rows.map((r) => r.name)).toEqual(want);
  expect(grid.children).toEqual(rows.map((r) => r.id));

  // Scrolled half way: the rows there arrive, the ones above leave.
  const before = (await frames(page)).length;
  await page.locator("[data-pap-key=marks]").evaluate((g) => (g.scrollTop = 2500 * 24));
  await expect
    .poll(async () => {
      const ups = (await frames(page)).slice(before).flatMap((f) => (f.kind === "diff" ? f.upserts : []));
      return ups.some((n) => n.role === "Row" && n.name?.startsWith("Row 2501 "));
    })
    .toBe(true);
  const diffs = (await frames(page)).slice(before).filter((f): f is PapDiffFrame => f.kind === "diff");
  expect(diffs.flatMap((d) => d.removed)).toEqual(expect.arrayContaining(rows.map((r) => r.id)));
  for (const d of diffs) expect(d.upserts.length).toBeLessThanOrEqual(pap.MAX_PART_NODES);
});

test("nothing is built while not observed", async ({ page }) => {
  await open(page, "basic", false);
  // Count every DOM read the provider would make inside the fixture.
  await page.evaluate(() => {
    const w = window as unknown as { __papReads: number };
    w.__papReads = 0;
    const root = document.querySelector("section[aria-label='PAP fixture']")!;
    for (const name of ["getBoundingClientRect", "checkVisibility", "getAttribute", "hasAttribute"] as const) {
      const orig = Element.prototype[name] as (...a: unknown[]) => unknown;
      (Element.prototype as unknown as Record<string, unknown>)[name] = function (this: Element, ...a: unknown[]) {
        if (root.contains(this)) w.__papReads++;
        return orig.apply(this, a);
      };
    }
  });
  await page.evaluate(() => {
    const root = document.querySelector("section[aria-label='PAP fixture']")!;
    const b = document.createElement("button");
    b.textContent = "Added";
    b.setAttribute("data-pap-key", "added");
    root.append(b);
    root.querySelector("[data-pap-key=save]")!.setAttribute("aria-pressed", "true");
    b.focus();
    window.__papProvider!.settle(true);
  });
  // Focused from the page, not with a locator: the page's DOM reads are
  // the provider's alone.
  await page.evaluate(() => (document.querySelector("[data-pap-key=notes]") as HTMLElement).focus());
  await page.keyboard.type("hi");
  await settled(page);
  expect(await frames(page)).toEqual([]);
  expect(await page.evaluate(() => (window as unknown as { __papReads: number }).__papReads)).toBe(0);

  await page.evaluate(() => window.__papProvider!.observed(true));
  const seq = await firstSnapshot(page);
  expect(seq[0]!.seq).toBe(1);
  expect(nodesOf(seq).find((n) => n.key === "added")).toMatchObject({ role: "Button", name: "Added" });
  // Busy said while unobserved is told once observed, after the snapshot.
  await settled(page);
  const all = await frames(page);
  expect(all[seq.length]).toMatchObject({ kind: "settle", busy: true });

  // Off again: nothing more is sent, whatever changes.
  await page.evaluate(() => window.__papProvider!.observed(false));
  const n = (await frames(page)).length;
  await page.locator("[data-pap-key=added]").evaluate((b) => b.remove());
  await settled(page);
  expect(await frames(page)).toHaveLength(n);
});

test("removed element's id is never reused", async ({ page }) => {
  await open(page, "basic");
  const seq = await firstSnapshot(page);
  const ids = new Set(nodesOf(seq).map((n) => n.id));
  const save = nodesOf(seq).find((n) => n.key === "save")!;
  await settled(page);
  let from = (await frames(page)).length;
  // Gone, then put back: the same element comes back under a new id.
  await page.evaluate(() => {
    const b = document.querySelector("[data-pap-key=save]")!;
    (window as unknown as { __saved: Element }).__saved = b;
    b.remove();
  });
  await expect
    .poll(async () => (await frames(page)).slice(from).some((f) => f.kind === "diff" && f.removed.includes(save.id)))
    .toBe(true);
  await settled(page);
  from = (await frames(page)).length;
  await page.evaluate(() => {
    const root = document.querySelector("section[aria-label='PAP fixture']")!;
    root.append((window as unknown as { __saved: Element }).__saved);
    const n = document.createElement("button");
    n.textContent = "New";
    root.append(n);
  });
  await expect
    .poll(async () => (await frames(page)).slice(from).some((f) => f.kind === "diff" && f.upserts.some((u) => u.key === "save")))
    .toBe(true);
  const ups = (await frames(page)).slice(from).flatMap((f) => (f.kind === "diff" ? f.upserts : []));
  const back = ups.find((u) => u.key === "save")!;
  const added = ups.find((u) => u.name === "New")!;
  for (const u of [back, added]) {
    expect(ids.has(u.id)).toBe(false);
    expect(u.id).toBeGreaterThan(Math.max(...ids));
    // A node new to the consumer is sent whole.
    expect(u).toMatchObject({ role: "Button" });
    expect(u.bounds).toBeDefined();
  }
  expect(back.id).not.toBe(added.id);
});

test("scrolling a 5,000-node page sends diffs only", async ({ page }) => {
  await open(page, "many");
  const seq = await firstSnapshot(page);
  const m = new Mirror();
  for (const f of seq) m.apply(f);
  await settled(page);
  const from = (await frames(page)).length;
  for (const f of (await frames(page)).slice(seq.length, from)) m.apply(f);
  // Every button moves: thousands of bounds and offscreen changes.
  await page.locator("section[aria-label='PAP fixture']").evaluate((s) => (s.scrollTop = 3000));
  await expect.poll(async () => (await frames(page)).length).toBeGreaterThan(from);
  await settled(page);
  const after = (await frames(page)).slice(from);
  expect(after.filter((f) => f.kind === "snapshot")).toEqual([]);
  const diffs = after.filter((f): f is PapDiffFrame => f.kind === "diff");
  expect(diffs.length).toBeGreaterThanOrEqual(3);
  expect(diffs.reduce((k, d) => k + d.upserts.length, 0)).toBeGreaterThan(pap.MAX_PART_NODES);
  for (const d of diffs) {
    expect(d.upserts.length).toBeLessThanOrEqual(pap.MAX_PART_NODES);
    expect(jsonBytes(d)).toBeLessThanOrEqual(pap.MAX_PART_BYTES);
  }
  // One change: more on every frame but the last.
  expect(diffs.map((d) => d.more)).toEqual([...diffs.slice(1).map(() => true), false]);
  after.forEach((f, i) => expect(f.seq).toBe(from + i + 1));
  await expectMirrorMatches(page, m, after);
});

test("a children list too long for a frame is cut and the cut is forgotten", async ({ page }) => {
  // 12,000 ids (about 61 kB as JSON) in frames of at most 32 KiB.
  const MAX = 32 * 1024;
  await open(page, "wide", true, `&maxPartBytes=${MAX}`);
  const seq = await firstSnapshot(page);
  for (const f of seq) {
    expect(jsonBytes(f)).toBeLessThanOrEqual(MAX);
    if (f.kind === "snapshot") expect(f.nodes.length).toBeLessThanOrEqual(pap.MAX_PART_NODES);
  }
  const nodes = nodesOf(seq);
  const root = nodes.find((n) => n.id === (seq[0] as PapSnapshotFrame).root)!;
  expect(root.rowCount).toBe(12_000);
  expect(root.children!.length).toBeLessThan(12_000);
  expect(root.children!.length).toBeGreaterThan(2_000);
  // Only the kept children were sent.
  expect(nodes).toHaveLength(root.children!.length + 1);
  const m = new Mirror();
  for (const f of seq) m.apply(f);
  await settled(page);
  const from = (await frames(page)).length;
  // Remove two sent buttons and one never sent; one more now fits.
  await page.evaluate(() => {
    const bs = document.querySelectorAll("section[aria-label='PAP fixture'] button");
    bs[0]!.remove();
    bs[1]!.remove();
    bs[11_999]!.remove();
  });
  await expect.poll(async () => (await frames(page)).length).toBeGreaterThan(from);
  await settled(page);
  const after = (await frames(page)).slice(from);
  expect(after.filter((f) => f.kind === "snapshot")).toEqual([]);
  await expectMirrorMatches(page, m, (await frames(page)).slice(seq.length));
  expect(m.nodes.get(root.id)!.rowCount).toBe(11_997);
});

test("secure text is never read", async ({ page }) => {
  await open(page, "secure");
  const seq = await firstSnapshot(page);
  const nodes = nodesOf(seq);
  expect(nodes.find((n) => n.key === "draft")!.value!.text).toBe("hello  world");
  const otp = nodes.find((n) => n.key === "otp")!;
  expect(otp).toMatchObject({ name: "One-time code" });
  expect(otp.states! & pap.STATE.SECURE).toBeTruthy();
  expect(otp).not.toHaveProperty("value");
  expect(nodes.find((n) => n.key === "labelled")!.name).toBe("Go");
  expect(nodes.find((n) => n.role === "Paragraph" && n.name?.startsWith("Your code"))!.name).toBe("Your code is today");
  // Changed while observed: still never read.
  await page.evaluate(() => {
    document.querySelector("[data-pap-key=otp]")!.textContent = "999000";
    document.querySelector("#sec-label")!.textContent = "n3w-label";
  });
  await settled(page);
  await page.evaluate(() => window.__papProvider!.snapshot());
  await settled(page);
  const text = JSON.stringify(await frames(page));
  expect(nodes.find((n) => n.key === "outside")!.name ?? "").toBe("");
  expect(nodes.find((n) => n.key === "set")!.name ?? "").toBe("");
  expect(nodes.find((n) => n.key === "fig")!.name ?? "").toBe("");
  const leaks = ["777123", "pin-9911", "482913", "s3cr3t", "wrapped-555", "999000", "n3w-label"];
  for (const secret of [...leaks, "label-leak-42", "legend-leak-43", "caption-leak-44"]) {
    expect(text).not.toContain(secret);
  }
});

// WebKit sends `selectionchange` after the input event, sometimes late enough
// to be a pass of its own, and any pass makes good a failed one. So what is
// pinned is which frame comes next, not which event brings it; the second run
// makes the late event certain.
for (const late of [false, true]) {
  test(`a send that fails part way is followed by a snapshot${late ? ", whatever event comes next" : ""}`, async ({
    page,
  }) => {
    await open(page, "basic");
    const seq = await firstSnapshot(page);
    const m = new Mirror();
    for (const f of seq) m.apply(f);
    await page.locator("[data-pap-key=notes]").evaluate((t) => (t as HTMLTextAreaElement).focus());
    await page.keyboard.type("a");
    await settled(page);
    const from = (await frames(page)).length;
    for (const f of (await frames(page)).slice(seq.length, from)) m.apply(f);
    // The batch for "b" is a text delta, then a diff (the caret); the diff fails.
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await page.evaluate(() => (window.__papFailKind = "diff"));
    await page.keyboard.type("b");
    await settled(page);
    if (late) {
      await page.evaluate(() => document.dispatchEvent(new Event("selectionchange")));
      await settled(page);
      expect((await frames(page)).length, "one event is enough").toBeGreaterThan(from + 1);
    }
    await page.keyboard.type("c");
    await settled(page);
    expect(errors).toEqual(["the host refused the frame"]);
    const [delta, ...after] = (await frames(page)).slice(from);
    expect(delta!.kind).toBe("text_delta");
    m.apply(delta!);
    // A fresh snapshot, not a delta on top of a copy that missed a frame; the
    // refused frame kept no seq.
    expect(after[0]).toMatchObject({ kind: "snapshot", seq: from + 2 });
    await expectMirrorMatches(page, m, after);
    const notes = [...m.nodes.values()].find((n) => n.key === "notes")!;
    expect(notes.value).toEqual({ text: "abc" });
  });
}

// ---------------------------------------------------------------------------
// Invokes: standard verbs and app verbs
// ---------------------------------------------------------------------------

type Invoke = Omit<PapPageInvoke, "requestId" | "params" | "deadlineUnixMs"> &
  Partial<Pick<PapPageInvoke, "requestId" | "params" | "deadlineUnixMs">>;

let nextRequest = 1;

/** Sends one invoke to the page's provider; the deadline is 2 s from now,
 * read in the page, unless the test gives one. */
function invoke(page: Page, inv: Invoke): Promise<PapPageResult> {
  const full = { requestId: nextRequest++, params: {}, ...inv };
  return page.evaluate((i) => window.__papProvider!.invoke({ deadlineUnixMs: String(Date.now() + 2000), ...i }), full);
}

/** The node with data-pap-key `key` in a snapshot part sequence. */
function keyed(seq: PapPageFrame[], key: string): PapPageNode {
  const n = nodesOf(seq).find((x) => x.key === key);
  expect(n, `node ${key}`).toBeDefined();
  return n!;
}

function log(page: Page): Promise<string[]> {
  return page.evaluate(() => [...window.__papLog!]);
}

const V = pap.STANDARD_VERBS;

test("press_clicks_without_focusing_window", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const count = keyed(seq, "count");
  const off = keyed(seq, "off");
  expect(off.states! & pap.STATE.ENABLED).toBe(0);
  // The student is typing in the name field; count window.focus calls and
  // any pointer movement.
  await page.evaluate(() => {
    const w = window as unknown as { __winFocus: number; __pointer: number };
    w.__winFocus = 0;
    w.__pointer = 0;
    window.focus = () => void w.__winFocus++;
    for (const e of ["pointermove", "mousemove", "pointerover", "mouseover"]) {
      document.addEventListener(e, () => void w.__pointer++, { capture: true });
    }
    (document.querySelector("[data-pap-key=name]") as HTMLInputElement).focus();
  });
  expect(await invoke(page, { node: count.id, action: V.press })).toMatchObject({ status: "done" });
  expect(await log(page)).toEqual(["count clicked"]);
  await expect(page.locator("[data-pap-key=count]")).toHaveText("Clicked 1");
  expect(await page.evaluate(() => document.activeElement?.getAttribute("data-pap-key"))).toBe("name");
  expect(await page.evaluate(() => (window as unknown as { __winFocus: number }).__winFocus)).toBe(0);
  expect(await page.evaluate(() => (window as unknown as { __pointer: number }).__pointer)).toBe(0);

  // A disabled control's verbs are refused, never run.
  const r = await invoke(page, { node: off.id, action: V.press });
  expect(r.status).toBe("refused");
  expect(r.resultSeq).toBe(0);
  // Disabled after the last frame: the page checks the element as it is now.
  await page.locator("[data-pap-key=count]").evaluate((b) => ((b as HTMLButtonElement).disabled = true));
  expect((await invoke(page, { node: count.id, action: V.press })).status).toBe("refused");
  expect(await log(page)).toEqual(["count clicked"]);
});

// Do-it-yourself mode (Task 33): the person's own press of a node is told to
// the host (an activated frame by them), so a wait for their press can end. A
// press the agent asked for, or a click the page's script makes, is not.
test("only the person's own press sends activated", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const count = keyed(seq, "count");
  await settled(page);
  const pressesFrom = async (from: number) =>
    (await frames(page)).slice(from).flatMap((f) => (f.kind === "activated" ? [{ node: f.node, byUser: f.byUser }] : []));
  let from = (await frames(page)).length;
  expect(await invoke(page, { node: count.id, action: V.press })).toMatchObject({ status: "done" });
  await page.locator("[data-pap-key=count]").evaluate((b) => (b as HTMLElement).click());
  await page.locator("[data-pap-key=count]").evaluate((b) => b.dispatchEvent(new MouseEvent("click", { bubbles: true })));
  await settled(page);
  expect(await log(page)).toEqual(["count clicked", "count clicked", "count clicked"]);
  expect(await pressesFrom(from)).toEqual([]);
  // Their mouse, then Enter on the focused button.
  from = (await frames(page)).length;
  await page.locator("[data-pap-key=count]").click();
  await page.locator("[data-pap-key=count]").focus();
  await page.keyboard.press("Enter");
  await settled(page);
  expect(await pressesFrom(from)).toEqual([
    { node: count.id, byUser: true },
    { node: count.id, byUser: true },
  ]);
  // The frames stay numbered in order.
  const all = await frames(page);
  expect(all.map((f) => f.seq)).toEqual(all.map((_, i) => i + 1));
  // Not observed: nothing is said.
  await page.evaluate(() => window.__papProvider!.observed(false));
  from = (await frames(page)).length;
  await page.locator("[data-pap-key=count]").click();
  await settled(page);
  expect(await pressesFrom(from)).toEqual([]);
});

// A provider keeps each node's id for the life of its surface (Task 26): an
// invoke resolved against the tree from before a re-observe reaches the same
// element after it, even when what is around it changed meanwhile.
test("a node keeps its id when observed again, and an invoke from before still reaches it", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const count = keyed(seq, "count");
  await settled(page);
  await page.evaluate(() => window.__papProvider!.observed(false));
  // While nobody looks, a button appears before it.
  await page.evaluate(() => {
    const b = document.createElement("button");
    b.textContent = "Early";
    document.querySelector("[data-pap-key=count]")!.before(b);
  });
  const from = (await frames(page)).length;
  await page.evaluate(() => window.__papProvider!.observed(true));
  const again = await firstSnapshot(page, from);
  expect(keyed(again, "count").id).toBe(count.id);
  const early = nodesOf(again).find((n) => n.name === "Early")!;
  expect(nodesOf(seq).some((n) => n.id === early.id)).toBe(false);
  expect(await invoke(page, { node: count.id, action: V.press })).toMatchObject({ status: "done" });
  expect(await log(page)).toEqual(["count clicked"]);
});

test("set_value_fires_input_and_change", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const name = keyed(seq, "name");
  const value = "Kavya வணக்கம் 😀";
  expect(await invoke(page, { node: name.id, action: V.set_value, params: { value } })).toMatchObject({ status: "done" });
  expect(await log(page)).toEqual(["name input", "name change"]);
  expect(await page.locator("[data-pap-key=name]").inputValue()).toBe(value);
  // The value never moved focus to the field.
  expect(await page.evaluate(() => document.activeElement?.getAttribute("data-pap-key") ?? null)).toBeNull();

  // Without its value param, or with a param it doesn't take: refused.
  expect((await invoke(page, { node: name.id, action: V.set_value })).status).toBe("refused");
  expect((await invoke(page, { node: name.id, action: V.set_value, params: { value: "x", extra: 1 } })).status).toBe(
    "refused",
  );
  // A secure field never gets a value set, even through the verb.
  const pw = keyed(seq, "pw");
  const r = await invoke(page, { node: pw.id, action: V.set_value, params: { value: "planted" } });
  expect(r.status).toBe("refused");
  expect(await page.locator("[data-pap-key=pw]").inputValue()).toBe("hunter2-secret");
  expect(JSON.stringify(r)).not.toContain("hunter2");
  expect(await log(page)).toEqual(["name input", "name change"]);
  // Not offered where the page could never set it: an ARIA slider.
  expect(keyed(seq, "dial").actions ?? []).not.toContain(V.set_value);
  expect((await invoke(page, { node: keyed(seq, "dial").id, action: V.set_value, params: { value: 9 } })).status).toBe("refused");
});

test("set_value never overwrites a secure part", async ({ page }) => {
  await open(page, "secure");
  const seq = await firstSnapshot(page);
  const draft = keyed(seq, "draft");
  const r = await invoke(page, { node: draft.id, action: V.set_value, params: { value: "replaced" } });
  expect(r.status).toBe("refused");
  expect(JSON.stringify(r)).not.toContain("pin-9911");
  expect(await page.locator("[data-pap-key=draft] [data-pap-secure]").textContent()).toBe("pin-9911");
  expect(await page.locator("[data-pap-key=draft]").textContent()).toBe("hello pin-9911 world");
});

test("expand_is_idempotent", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const more = keyed(seq, "more");
  expect(more.actions).toEqual(expect.arrayContaining([V.expand, V.collapse]));
  for (let i = 0; i < 2; i++) expect((await invoke(page, { node: more.id, action: V.expand })).status).toBe("done");
  await expect(page.locator("[data-pap-key=more]")).toHaveAttribute("aria-expanded", "true");
  expect(await log(page)).toEqual(["more clicked"]);
  for (let i = 0; i < 2; i++) expect((await invoke(page, { node: more.id, action: V.collapse })).status).toBe("done");
  await expect(page.locator("[data-pap-key=more]")).toHaveAttribute("aria-expanded", "false");
  expect(await log(page)).toEqual(["more clicked", "more clicked"]);
});

/** Registers doc.add_line (appends a line to the fixture's list, undone by
 * the token it returns) and doc.undo, and counts their runs. */
function registerLines(page: Page) {
  return page.evaluate(() => {
    const w = window as unknown as { __runs: string[] };
    w.__runs = [];
    const list = document.querySelector("[data-pap-key=lines]")!;
    let n = 0;
    window.__papVerbs!.registerVerb(
      {
        id: "doc.add_line",
        label: "Add a line",
        params: [{ name: "text", kind: "string" }],
        risk: "change",
        undo: "app",
        shortcut: "Ctrl+L",
      },
      async (p) => {
        w.__runs.push(`add ${String(p.text)}`);
        const li = document.createElement("li");
        li.id = `line-${++n}`;
        li.textContent = String(p.text);
        list.append(li);
        return { status: "done", undoToken: li.id };
      },
    );
    window.__papVerbs!.registerUndoVerb("doc", "Undo", async (token) => {
      w.__runs.push(`undo ${token}`);
      const li = document.getElementById(token);
      if (!li) return { status: "failed", message: "Nothing to undo." };
      li.remove();
      return { status: "done" };
    });
  });
}

function runs(page: Page): Promise<string[]> {
  return page.evaluate(() => [...(window as unknown as { __runs: string[] }).__runs]);
}

test("app_verb_runs_and_returns_undo_token", async ({ page }) => {
  await open(page, "actions");
  await firstSnapshot(page);
  await settled(page);
  const from = (await frames(page)).length;
  await registerLines(page);
  // Registered while observed: the descriptors follow in a diff.
  await expect
    .poll(async () => (await frames(page)).slice(from).flatMap((f) => (f.kind === "diff" ? (f.actions ?? []) : [])))
    .toEqual([
      {
        index: 100,
        id: "doc.add_line",
        label: "Add a line",
        params: [{ name: "text", kind: "string" }],
        risk: "change",
        undo: "app",
        shortcut: "Ctrl+L",
      },
      { index: 101, id: "doc.undo", label: "Undo", params: [{ name: "token", kind: "string" }], risk: "change", undo: "none" },
    ]);
  // The page's root offers them: that is the node they are chosen from.
  const rootOffers = (all: PapPageFrame[]) => {
    const root = all.find((f) => f.kind === "snapshot")!.root;
    const said = all.flatMap((f) => (f.kind === "snapshot" ? f.nodes : f.kind === "diff" ? f.upserts : []));
    const last = said.filter((n) => n.id === root && n.actions !== undefined).at(-1);
    return (last?.actions ?? []).filter((a) => a >= pap.FIRST_APP_VERB);
  };
  expect(rootOffers(await frames(page))).toEqual([100, 101]);
  // A fresh snapshot carries them too.
  const at = (await frames(page)).length;
  await page.evaluate(() => window.__papProvider!.snapshot());
  const again = await firstSnapshot(page, at);
  expect(again.flatMap((f) => (f.kind === "snapshot" ? (f.actions ?? []) : [])).map((a) => a.index)).toEqual([100, 101]);
  expect(rootOffers(again)).toEqual([100, 101]);
  // One taken away leaves the root at once, with nothing else changing.
  await page.evaluate(() => {
    const off = window.__papVerbs!.registerVerb({ id: "doc.gone", label: "Gone", params: [], risk: "read", undo: "none" }, async () => ({ status: "done" }));
    (window as unknown as { __off: () => void }).__off = off;
  });
  await expect.poll(async () => rootOffers(await frames(page))).toEqual([100, 101, 102]);
  await page.evaluate(() => (window as unknown as { __off: () => void }).__off());
  await expect.poll(async () => rootOffers(await frames(page))).toEqual([100, 101]);

  // Called without a node; the same request sent twice runs once.
  const inv = { requestId: 777, action: 100, params: { text: "Hello" } };
  const [a, b] = await Promise.all([invoke(page, inv), invoke(page, inv)]);
  expect(a).toMatchObject({ requestId: 777, status: "done", undoToken: "line-1" });
  expect(b).toEqual(a);
  expect(await invoke(page, inv)).toEqual(a);
  expect(await runs(page)).toEqual(["add Hello"]);
  await expect(page.locator("#line-1")).toHaveText("Hello");

  // The app's undo verb is <namespace>.undo, called with { token }.
  const undo = await invoke(page, { action: 101, params: { token: a.undoToken! } });
  expect(undo.status).toBe("done");
  expect(undo).not.toHaveProperty("undoToken");
  await expect(page.locator("#line-1")).toHaveCount(0);
  expect(await runs(page)).toEqual(["add Hello", "undo line-1"]);
  // An undo verb is a change with no undo, whatever the app declares.
  const at2 = (await frames(page)).length;
  await page.evaluate(() => {
    window.__papVerbs!.registerVerb(
      { id: "sheet.undo", label: "Undo", params: [{ name: "token", kind: "string" }], risk: "send", undo: "app" },
      async () => ({ status: "done" }),
    );
  });
  await expect
    .poll(async () => (await frames(page)).slice(at2).flatMap((f) => (f.kind === "diff" ? (f.actions ?? []) : [])))
    .toEqual([{ index: 103, id: "sheet.undo", label: "Undo", params: [{ name: "token", kind: "string" }], risk: "change", undo: "none" }]);
  // Its token is a string param: anything else is refused, never run.
  expect((await invoke(page, { action: 101, params: { token: 1 } })).status).toBe("refused");
  expect(await runs(page)).toEqual(["add Hello", "undo line-1"]);
});

test("late_invoke_is_refused", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  await registerLines(page);
  const late = await page.evaluate(() => String(Date.now() - 1));
  expect(await invoke(page, { requestId: 9001, action: 100, params: { text: "late" }, deadlineUnixMs: late })).toEqual({
    requestId: 9001,
    status: "refused",
    resultSeq: 0,
    message: "late",
  });
  const press = await invoke(page, { node: keyed(seq, "count").id, action: V.press, deadlineUnixMs: late });
  expect(press).toMatchObject({ status: "refused", message: "late" });
  // A deadline that is not a u64 in decimal counts as late.
  for (const bad of ["", "soon", "-5", "1e30"]) {
    expect(await invoke(page, { action: 100, params: { text: "bad" }, deadlineUnixMs: bad })).toMatchObject({
      status: "refused",
      message: "late",
    });
  }
  // Late behind a slow verb: queued invokes start in order, and one whose
  // deadline passes while it waits never starts.
  await page.evaluate(() => {
    window.__papVerbs!.registerVerb(
      { id: "doc.slow", label: "Slow", params: [], risk: "read", undo: "none" },
      () => new Promise((r) => setTimeout(() => r({ status: "done" }), 300)),
    );
  });
  const both = await page.evaluate(() => {
    const p = window.__papProvider!;
    const slow = p.invoke({ requestId: 9100, action: 102, params: {}, deadlineUnixMs: String(Date.now() + 2000) });
    const after = p.invoke({ requestId: 9101, action: 100, params: { text: "queued" }, deadlineUnixMs: String(Date.now() + 100) });
    return Promise.all([slow, after]);
  });
  expect(both.map((r) => [r.status, r.message])).toEqual([
    ["done", undefined],
    ["refused", "late"],
  ]);
  expect(await runs(page)).toEqual([]);
  expect(await log(page)).toEqual([]);
  await expect(page.locator("[data-pap-key=lines] li")).toHaveCount(0);
});

test("unknown_verb_is_refused", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const count = keyed(seq, "count");
  // Nothing registered yet: 100 is unknown, as are 0, 10-99 and the rest.
  for (const action of [100, 0, 10, 99, 4242]) {
    expect((await invoke(page, { action })).status, `action ${action}`).toBe("refused");
  }
  // A standard verb with no node, an unknown node, or one the node doesn't offer.
  expect((await invoke(page, { action: V.press })).status).toBe("refused");
  expect((await invoke(page, { node: 999_999, action: V.press })).status).toBe("refused");
  expect((await invoke(page, { node: count.id, action: V.set_value, params: { value: "x" } })).status).toBe("refused");
  // An element that left the page.
  const name = keyed(seq, "name");
  await page.locator("[data-pap-key=name]").evaluate((e) => e.remove());
  expect((await invoke(page, { node: name.id, action: V.focus })).status).toBe("refused");

  // Unregistered verbs and bad params are refused before the verb runs.
  await registerLines(page);
  await page.evaluate(() => {
    const stop = window.__papVerbs!.registerVerb(
      { id: "doc.gone_too", label: "Gone too", params: [], risk: "read", undo: "none" },
      async () => {
        (window as unknown as { __runs: string[] }).__runs.push("gone too");
        return { status: "done" };
      },
    );
    stop();
  });
  expect((await invoke(page, { action: 102 })).status).toBe("refused");
  // An app verb is called without a node.
  expect(await invoke(page, { node: count.id, action: 100, params: { text: "x" } })).toMatchObject({ status: "refused" });
  // A malformed invoke is refused with the request id it carried, if any.
  const bad = await page.evaluate(() => {
    const p = window.__papProvider!;
    const deadlineUnixMs = String(Date.now() + 2000);
    return Promise.all([
      p.invoke({ requestId: "x", action: 1, params: {}, deadlineUnixMs } as unknown as PapPageInvoke),
      p.invoke({ requestId: 4321, action: "press", params: {}, deadlineUnixMs } as unknown as PapPageInvoke),
    ]);
  });
  expect(bad).toEqual([
    { requestId: 0, status: "refused", resultSeq: 0, message: "Bad invoke." },
    { requestId: 4321, status: "refused", resultSeq: 0, message: "Bad invoke." },
  ]);
  for (const params of [{}, { text: 5 }, { text: "x", other: "y" }]) {
    expect(await invoke(page, { action: 100, params }), JSON.stringify(params)).toMatchObject({ status: "refused" });
  }
  expect(await runs(page)).toEqual([]);
  expect(await log(page)).toEqual([]);
});

test("invoke_reply_names_result_seq", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const count = keyed(seq, "count");
  await settled(page);
  const from = (await frames(page)).length;
  const r = await invoke(page, { node: count.id, action: V.press });
  expect(r.status).toBe("done");
  const shown = (await frames(page))
    .slice(from)
    .find((f) => f.kind === "diff" && f.upserts.some((u) => u.id === count.id && u.name === "Clicked 1"));
  expect(shown, "a diff shows the press").toBeDefined();
  expect(r.resultSeq).toBeGreaterThanOrEqual(shown!.seq);
  // The frame it names was sent before the reply.
  expect(r.resultSeq).toBeLessThanOrEqual((await frames(page)).length);

  // An app verb that changes nothing names no frame.
  await page.evaluate(() => {
    window.__papVerbs!.registerVerb({ id: "doc.noop", label: "Nothing", params: [], risk: "read", undo: "none" }, async () => ({
      status: "done",
    }));
  });
  await settled(page);
  expect(await invoke(page, { action: 100 })).toMatchObject({ status: "done", resultSeq: 0 });
});

test("path_param_is_refused_at_registration", async ({ page }) => {
  await open(page, "actions");
  await firstSnapshot(page);
  const errors = await page.evaluate(() => {
    const out: string[] = [];
    const run = async () => ({ status: "done" as const });
    for (const kind of ["path", "file", "directory", "url", ""]) {
      try {
        window.__papVerbs!.registerVerb(
          {
            id: "doc.open",
            label: "Open",
            params: [{ name: "where", kind: kind as "string" }],
            risk: "read",
            undo: "none",
          },
          run,
        );
        out.push(`${kind}: registered`);
      } catch (e) {
        out.push(`${kind}: ${(e as Error).message}`);
      }
    }
    return out;
  });
  expect(errors).toEqual([
    "path: Verbs take no raw paths.",
    "file: Verbs take no raw paths.",
    "directory: Verbs take no raw paths.",
    "url: Verbs take no raw paths.",
    ": Verbs take no raw paths.",
  ]);
  // A file token issued by Plutos is fine, and the failures used no index.
  await page.evaluate(() => {
    window.__papVerbs!.registerVerb(
      { id: "doc.insert_image", label: "Insert image", params: [{ name: "image", kind: "file_token" }], risk: "change", undo: "app" },
      async () => ({ status: "done" }),
    );
  });
  await expect
    .poll(async () => (await frames(page)).flatMap((f) => (f.kind === "diff" ? (f.actions ?? []) : [])).map((a) => [a.index, a.id]))
    .toEqual([[100, "doc.insert_image"]]);
});

test("long_undo_token_fails", async ({ page }) => {
  const console: string[] = [];
  page.on("console", (m) => console.push(m.text()));
  await open(page, "actions");
  await firstSnapshot(page);
  // A token of `n` copies of `unit`, returned by verb doc.t<i>.
  const tokens: [string, number][] = [
    ["x", 300], // 300 bytes
    ["த", 86], // 86 UTF-16 units, 258 bytes
    ["த", 85], // 255 bytes, plus "a": 256, the most there may be
  ];
  await page.evaluate((ts) => {
    ts.forEach(([unit, n], i) => {
      window.__papVerbs!.registerVerb(
        { id: `doc.t${i}`, label: `Token ${i}`, params: [], risk: "change", undo: "app" },
        async () => ({ status: "done", undoToken: unit.repeat(n) + (i === 2 ? "a" : "") }),
      );
    });
  }, tokens);
  for (const i of [0, 1]) {
    const r = await invoke(page, { action: 100 + i });
    expect(r).toMatchObject({ status: "failed", message: "Undo token too long." });
    expect(r).not.toHaveProperty("undoToken");
  }
  const ok = await invoke(page, { action: 102 });
  expect(ok).toMatchObject({ status: "done", undoToken: `${"த".repeat(85)}a` });
  // No token is ever logged.
  const logged = console.join("\n");
  expect(logged).not.toContain("xxxxxxxx");
  expect(logged).not.toContain("தததத");
});

test("verb_indices_start_at_100_and_are_never_reused", async ({ page }) => {
  await open(page, "actions");
  await firstSnapshot(page);
  const got = await page.evaluate(() => {
    const reg = (id: string) =>
      window.__papVerbs!.registerVerb({ id, label: id, params: [], risk: "read", undo: "none" }, async () => ({
        status: "done",
      }));
    const out: string[] = [];
    const stopA = reg("doc.a");
    reg("doc.b");
    try {
      reg("doc.b");
    } catch (e) {
      out.push((e as Error).message);
    }
    stopA();
    stopA();
    reg("doc.c");
    reg("doc.a");
    return out;
  });
  expect(got).toEqual(["Verb doc.b is already registered."]);
  await expect
    .poll(async () => (await frames(page)).flatMap((f) => (f.kind === "diff" ? (f.actions ?? []) : [])).map((a) => [a.index, a.id]))
    .toEqual([
      [100, "doc.a"],
      [101, "doc.b"],
      [102, "doc.c"],
      [103, "doc.a"],
    ]);
  // The old doc.a's index stays dead.
  expect((await invoke(page, { action: 100 })).status).toBe("refused");
  expect((await invoke(page, { action: 103 })).status).toBe("done");
  const at = (await frames(page)).length;
  await page.evaluate(() => window.__papProvider!.snapshot());
  const snap = await firstSnapshot(page, at);
  expect(snap.flatMap((f) => (f.kind === "snapshot" ? (f.actions ?? []) : [])).map((a) => a.index)).toEqual([101, 102, 103]);
});

test("a hung verb never keeps other invokes from a reply", async ({ page }) => {
  await open(page, "actions");
  const seq = await firstSnapshot(page);
  const count = keyed(seq, "count").id;
  await page.evaluate(() => {
    window.__papVerbs!.registerVerb({ id: "doc.hang", label: "Hang", params: [], risk: "read", undo: "none" }, () => new Promise(() => {}));
  });
  // Queued behind it: answered late at its own deadline, never run.
  const queued = await page.evaluate((node) => {
    const p = window.__papProvider!;
    const t0 = Date.now();
    void p.invoke({ requestId: 1, action: 100, params: {}, deadlineUnixMs: String(t0 + 400) });
    return p
      .invoke({ requestId: 2, node, action: 1, params: {}, deadlineUnixMs: String(t0 + 100) })
      .then((r) => ({ r, ms: Date.now() - t0 }));
  }, count);
  expect(queued.r).toEqual({ requestId: 2, status: "refused", resultSeq: 0, message: "late" });
  expect(queued.ms).toBeLessThan(400);
  // Past the hung verb's deadline: refused busy at once, the hung id too.
  const busy = await page.evaluate(async (node) => {
    await new Promise((r) => setTimeout(r, 450));
    const p = window.__papProvider!;
    const deadlineUnixMs = String(Date.now() + 2000);
    const t0 = Date.now();
    const rs = await Promise.all([
      p.invoke({ requestId: 3, node, action: 1, params: {}, deadlineUnixMs }),
      p.invoke({ requestId: 1, action: 100, params: {}, deadlineUnixMs }),
    ]);
    return { rs, ms: Date.now() - t0 };
  }, count);
  expect(busy.rs.map((r) => [r.requestId, r.status, r.message])).toEqual([
    [3, "refused", "busy"],
    [1, "refused", "busy"],
  ]);
  expect(busy.ms).toBeLessThan(100);
  expect(await log(page)).toEqual([]);
});

test("a request id is forgotten once its deadline has passed", async ({ page }) => {
  await open(page, "actions");
  await firstSnapshot(page);
  await registerLines(page);
  const deadline = await page.evaluate(() => String(Date.now() + 150));
  const first = await invoke(page, { requestId: 5000, action: 100, params: { text: "one" }, deadlineUnixMs: deadline });
  expect(first).toMatchObject({ requestId: 5000, status: "done", undoToken: "line-1" });
  await page.waitForTimeout(250);
  // The same invoke again: late, never run.
  expect(await invoke(page, { requestId: 5000, action: 100, params: { text: "one" }, deadlineUnixMs: deadline })).toEqual({
    requestId: 5000,
    status: "refused",
    resultSeq: 0,
    message: "late",
  });
  expect(await runs(page)).toEqual(["add one"]);
  // A host that numbers its ids from 1 again is not refused for good.
  expect(await invoke(page, { requestId: 5000, action: 100, params: { text: "two" } })).toMatchObject({
    status: "done",
    undoToken: "line-2",
  });
  expect(await runs(page)).toEqual(["add one", "add two"]);
});

// ---------------------------------------------------------------------------
// On the app bridge (startAppProvider)
// ---------------------------------------------------------------------------

interface BridgeCall {
  call: string;
  args?: { frame?: PapPageFrame; result?: PapPageResult; token?: string };
}

/** The calls the page made on its bridge, in order. */
function bridgeCalls(page: Page): Promise<BridgeCall[]> {
  return page.evaluate(() => structuredClone(window.__mockBridge!.calls) as unknown as BridgeCall[]);
}

const sentFrames = (cs: BridgeCall[]) => cs.filter((c) => c.call === "pap_frame").map((c) => c.args!.frame!);

/** An event from the host, as JSON text, the way the host sends one: an
 * invoke carries the token of the page's last `pap_open`, unless it names
 * its own. */
function hostEvent(page: Page, e: unknown) {
  return page.evaluate((ev) => {
    const inv = ev as { event?: unknown; token?: unknown };
    if (inv.event === "pap_invoke" && !("token" in inv)) {
      const opens = (window.__mockBridge!.calls as unknown as { call: string; args?: { token?: string } }[]).filter((c) => c.call === "pap_open");
      inv.token = opens.at(-1)?.args?.token ?? "";
    }
    window.__pikko!.onEvent(JSON.stringify(inv));
  }, e);
}

/** The host's answer to every pap_frame from now on: refused, or taken. */
function refuseFrames(page: Page, refuse: boolean) {
  return page.evaluate((r) => {
    const replies = window.__mockBridge!.replies as Record<string, unknown>;
    replies.pap_frame = r ? { err: "I didn't understand that request." } : undefined;
  }, refuse);
}

test("app provider talks to its host through the bridge", async ({ page }) => {
  await mount(page, "testpage", [], {
    query: "?probe=pap&fixture=actions&carrier=app",
    replies: { pap_open: { ok: { on: false } } } as never,
  });
  // It opens, and builds nothing while nobody observes.
  await expect.poll(async () => (await bridgeCalls(page)).some((c) => c.call === "pap_open")).toBe(true);
  await settled(page);
  expect(sentFrames(await bridgeCalls(page))).toEqual([]);

  // Observed: a snapshot, as pap_frame calls numbered from 1.
  await hostEvent(page, { event: "pap_observed", data: { on: true } });
  await expect.poll(async () => sentFrames(await bridgeCalls(page)).some((f) => f.kind === "snapshot" && !f.more)).toBe(true);
  const seq = sentFrames(await bridgeCalls(page));
  expect(seq[0]).toMatchObject({ kind: "snapshot", seq: 1 });
  const count = keyed(seq, "count");

  // An invoke event runs once, and its result goes back as pap_result with
  // the deadline read as a u64 string.
  await hostEvent(page, {
    event: "pap_invoke",
    data: { requestId: 77, node: count.id, action: V.press, params: {}, deadlineUnixMs: "18446744073709551615" },
  });
  await expect
    .poll(async () => (await bridgeCalls(page)).find((c) => c.call === "pap_result")?.args?.result)
    .toMatchObject({ requestId: 77, status: "done" });
  expect(await log(page)).toEqual(["count clicked"]);

  // Office's own page hears its tabs' events too, tagged with their tab, to
  // hand on: one for tab 5 never runs here, whatever node it names.
  await hostEvent(page, {
    event: "pap_invoke",
    tab: 5,
    data: { requestId: 78, node: count.id, action: V.press, params: {}, deadlineUnixMs: "18446744073709551615" },
  });
  await hostEvent(page, { event: "pap_observed", tab: 5, data: { on: false } });
  await settled(page);
  expect(await log(page)).toEqual(["count clicked"]);
  expect((await bridgeCalls(page)).filter((c) => c.call === "pap_result")).toHaveLength(1);
  await expect.poll(async () => sentFrames(await bridgeCalls(page)).some((f) => f.kind === "diff")).toBe(true);

  // The host refuses a frame: the page opens again, then sends a snapshot,
  // before anything else. Refused every time, it starts over three times
  // and stops.
  await refuseFrames(page, true);
  await clearCalls(page);
  await page.locator("[data-pap-key=count]").evaluate((b) => (b.textContent = "Changed"));
  await expect.poll(async () => (await bridgeCalls(page)).filter((c) => c.call === "pap_open").length).toBe(3);
  await settled(page);
  await page.locator("[data-pap-key=count]").evaluate((b) => (b.textContent = "Changed again"));
  await settled(page);
  const order = (await bridgeCalls(page)).map((c) => (c.call === "pap_frame" ? c.args!.frame!.kind : c.call));
  expect(order.filter((c) => c === "pap_open")).toHaveLength(3);
  expect(order[0]).toBe("diff");
  order.forEach((c, i) => {
    if (c === "pap_open") expect(order[i + 1], `after pap_open ${i}`).toBe("snapshot");
  });
  expect(order.at(-1)).toBe("snapshot");

  // Observed again, with a host that takes its frames: open, then a snapshot.
  await refuseFrames(page, false);
  await clearCalls(page);
  await hostEvent(page, { event: "pap_observed", data: { on: true } });
  await expect.poll(async () => (await bridgeCalls(page)).map((c) => (c.call === "pap_frame" ? c.args!.frame!.kind : c.call))).toEqual([
    "pap_open",
    "snapshot",
  ]);
  // The host dropped a change the page never finished: it opens again and
  // sends a fresh snapshot, in that order.
  await clearCalls(page);
  await hostEvent(page, { event: "pap_resync" });
  await expect.poll(async () => (await bridgeCalls(page)).map((c) => (c.call === "pap_frame" ? c.args!.frame!.kind : c.call))).toEqual([
    "pap_open",
    "snapshot",
  ]);
  // Not observed: nothing more is sent.
  await hostEvent(page, { event: "pap_observed", data: { on: false } });
  await clearCalls(page);
  await page.locator("[data-pap-key=count]").evaluate((b) => (b.textContent = "Unseen"));
  await settled(page);
  expect(await bridgeCalls(page)).toEqual([]);
});

test("an invoke sent just before a reload never runs on the reloaded page", async ({ page }) => {
  await mount(page, "testpage", [], {
    query: "?probe=pap&fixture=actions&carrier=app",
    replies: { pap_open: { ok: { on: true } } } as never,
  });
  const opened = async () => (await bridgeCalls(page)).filter((c) => c.call === "pap_open").map((c) => c.args?.token);
  const snapshot = async () => {
    await expect.poll(async () => sentFrames(await bridgeCalls(page)).some((f) => f.kind === "snapshot" && !f.more)).toBe(true);
    return keyed(sentFrames(await bridgeCalls(page)), "count");
  };
  const before = await snapshot();
  const [old] = await opened();
  expect(old).toMatch(/^[0-9a-f]{32}$/);

  // The page reloads. Its tree numbers its nodes from the start again, so
  // the same button has the same id; the host may still send an invoke
  // meant for the page before, with that page's token.
  await page.reload();
  await page.waitForFunction(() => window.__mockBridge!.calls.some((c) => c.call === "surface_ready"));
  const count = await snapshot();
  expect(count.id).toBe(before.id);
  const [now] = await opened();
  expect(now).toMatch(/^[0-9a-f]{32}$/);
  expect(now).not.toBe(old);
  const press = (requestId: number, token?: string) => ({
    event: "pap_invoke",
    ...(token === undefined ? {} : { token }),
    data: { requestId, node: count.id, action: V.press, params: {}, deadlineUnixMs: "18446744073709551615" },
  });
  const result = async (requestId: number) => {
    let got: PapPageResult | undefined;
    await expect
      .poll(async () => {
        got = (await bridgeCalls(page)).find((c) => c.call === "pap_result" && c.args?.result?.requestId === requestId)?.args?.result;
        return got !== undefined;
      })
      .toBe(true);
    return got!;
  };

  // The old page's, and one with no token: refused, and nothing is clicked.
  await hostEvent(page, press(41, old));
  expect(await result(41)).toMatchObject({ requestId: 41, status: "refused" });
  // (No token at all: an undefined one is left out of the JSON.)
  await hostEvent(page, { ...press(42), token: undefined });
  expect(await result(42)).toMatchObject({ requestId: 42, status: "refused" });
  await settled(page);
  expect(await log(page)).toEqual([]);

  // Its own token: it runs.
  await hostEvent(page, press(43, now));
  expect(await result(43)).toMatchObject({ requestId: 43, status: "done" });
  expect(await log(page)).toEqual(["count clicked"]);

  // Opening again (refused, observed again) keeps the page's token.
  await hostEvent(page, { event: "pap_resync" });
  await expect.poll(async () => (await opened()).length).toBe(2);
  expect(new Set(await opened())).toEqual(new Set([now]));
});

// ---------------------------------------------------------------------------
// Busy and idle (Task 29, settle.ts)
// ---------------------------------------------------------------------------

/** The settle frames among `fs`: their busy, in order. */
const settles = (fs: PapPageFrame[]) => fs.flatMap((f) => (f.kind === "settle" ? [f.busy] : []));

test("app_call_in_flight_is_busy", async ({ page }) => {
  await mount(page, "testpage", [], {
    query: "?probe=pap&fixture=actions&carrier=app",
    replies: {
      pap_open: { ok: { on: true } },
      // The page's own frames going out slowly are not the app being busy.
      pap_frame: { delayMs: 300 },
      docs_export: { ok: { name: "Notes.pdf" }, delayMs: 600 },
    } as never,
  });
  await expect.poll(async () => sentFrames(await bridgeCalls(page)).some((f) => f.kind === "snapshot" && !f.more)).toBe(true);
  await page.waitForFunction(() => window.__papAppCall !== undefined);
  // The page may have been busy loading when observed; that is over.
  await expect.poll(async () => settles(sentFrames(await bridgeCalls(page))).at(-1) ?? false).toBe(false);
  await settled(page);
  const from = settles(sentFrames(await bridgeCalls(page))).length;

  // A call to the host: busy until its answer, then idle. Two at once:
  // idle only once the last has its answer.
  const mid = await page.evaluate(async () => {
    const said = () =>
      (window.__mockBridge!.calls as unknown as { call: string; args?: { frame?: { kind: string; busy?: boolean } } }[])
        .flatMap((c) => (c.call === "pap_frame" && c.args?.frame?.kind === "settle" ? [c.args.frame.busy] : []));
    const call = () => window.__papAppCall!({ call: "docs_export", args: { doc: 1, format: "pdf" } });
    const a = call();
    await new Promise((r) => setTimeout(r, 200));
    const b = call();
    await a;
    await new Promise((r) => setTimeout(r, 50));
    const first = said();
    await b;
    return first;
  });
  expect(mid.slice(from)).toEqual([true]);
  await expect.poll(async () => settles(sentFrames(await bridgeCalls(page))).slice(from)).toEqual([true, false]);
});

test("busy_sources_combine_and_idle_comes_after_the_last", async ({ page }) => {
  await open(page, "basic");
  await firstSnapshot(page);
  await settled(page);
  const from = (await frames(page)).length;
  const root = "section[aria-label='PAP fixture']";
  // A save says busy; the root says aria-busy meanwhile; the save ends.
  await page.evaluate(() => window.__papProvider!.settle(true));
  await page.locator(root).evaluate((r) => r.setAttribute("aria-busy", "true"));
  await settled(page);
  await page.evaluate(() => window.__papProvider!.settle(false));
  await settled(page);
  expect(settles((await frames(page)).slice(from))).toEqual([true]);
  // The root is idle too: now idle, once.
  await page.locator(root).evaluate((r) => r.removeAttribute("aria-busy"));
  await expect.poll(async () => settles((await frames(page)).slice(from))).toEqual([true, false]);
  // An idle with nothing busy says nothing.
  await page.evaluate(() => window.__papProvider!.settle(false));
  await settled(page);
  expect(settles((await frames(page)).slice(from))).toEqual([true, false]);
});

test("save_reports_busy_then_idle", async ({ page }) => {
  await mountApp(page, "office", {
    replies: { pap_open: { on: true }, office_recent: { files: [] } },
    book: { name: "Marks.pikkosheet", token: "tok-marks", cells: { A1: "Name", B1: "Mark", A2: "Asha", B2: "40" } },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await emitApp(page, { event: "office_open", data: { open: [{ kind: "sheet", token: "tok-marks", name: "Marks.pikkosheet" }] } });
  await expect(page.getByRole("tab", { name: /Marks/ })).toBeVisible();
  // The workbook's tab (0): its frames as the host gets them.
  const tabFrames = () =>
    page.evaluate(() => {
      const m = window.__mockApp!;
      return structuredClone(m.calls.flatMap((c, i) => (c.call === "pap_frame" && (m.tabs[i] ?? -1) === 0 ? [c.args.frame] : []))) as PapPageFrame[];
    });
  await expect.poll(async () => (await tabFrames()).some((f) => f.kind === "snapshot" && !f.more)).toBe(true);
  // Opening may have been busy; it is over.
  await expect.poll(async () => settles(await tabFrames()).at(-1) ?? false).toBe(false);
  const sheet = page.frameLocator('iframe[title^="Spreadsheet"]');
  // A change, so there is something to save; then idle again.
  await sheet.getByRole("grid").focus();
  await page.keyboard.type("5");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "sheets_set_cell" || c.call === "sheets_apply")).toBe(true);
  await expect.poll(async () => settles(await tabFrames()).at(-1) ?? false).toBe(false);
  const from = (await tabFrames()).length;
  // The host's answer to the save waits until the test lets it go.
  await page.evaluate(() => {
    type Pikko = { postMessage(m: string): Promise<unknown> };
    const w = window as unknown as { webkit: { messageHandlers: { pikko: Pikko } }; __letGo?: () => void };
    const pikko = w.webkit.messageHandlers.pikko;
    const send = pikko.postMessage.bind(pikko);
    pikko.postMessage = async (m) => {
      const answer = await send(m);
      if ((JSON.parse(m) as { body: { call: string } }).body.call === "sheets_save") {
        pikko.postMessage = send;
        await new Promise<void>((ok) => (w.__letGo = ok));
      }
      return answer;
    };
  });
  await sheet.getByRole("button", { name: "Save", exact: true }).click();
  await page.waitForFunction(() => (window as unknown as { __letGo?: () => void }).__letGo !== undefined);
  // Saving: busy (other calls, an autosave say, may come and go around it,
  // but never an idle while the save is under way).
  await expect.poll(async () => settles((await tabFrames()).slice(from)).at(-1)).toBe(true);
  const saving = (await tabFrames()).length;
  await settled(page);
  await page.waitForTimeout(300);
  expect(settles((await tabFrames()).slice(saving))).not.toContain(false);
  expect(settles((await tabFrames()).slice(from)).at(-1)).toBe(true);
  await page.evaluate(() => (window as unknown as { __letGo: () => void }).__letGo());
  // Saved: idle.
  await expect.poll(async () => settles((await tabFrames()).slice(from)).at(-1)).toBe(false);
  expect((await appCalls(page)).some((c) => c.call === "sheets_save")).toBe(true);
});

