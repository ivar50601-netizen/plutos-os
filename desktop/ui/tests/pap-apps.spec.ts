// The PAP side of Notes, Files, the Calculator, Clock and Settings (Task 14): stable
// keys on their main controls and the app verbs the agent calls by name
// (notes.*, files.*, calc.evaluate), run through the host's `pap_invoke`
// events and answered with `pap_result` calls. Settings publishes keys on
// every switch and nothing to act with: its changes go through agentd's
// set_pref tiers, never through the tree. The host is
// src/lib/mock-appbridge.ts (notes, a small folder tree, the calculator).
import { expect, test, type Page } from "@playwright/test";
import { clockWith } from "./clock-view";
import { appCalls, emitApp, mountApp, type MockFs, type MockNote } from "./harness";
import type { ActionDescriptorJson, PapPageFrame, PapPageNode, PapPageResult } from "@plutos/app/pap/types";
import { FIRST_APP_VERB, STANDARD_VERBS } from "@plutos/app/pap/types";

const ON = { pap_open: { on: true } };

// ---- reading the page's tree, as the host does ------------------------------

function frames(page: Page): Promise<PapPageFrame[]> {
  return page.evaluate(
    () => structuredClone(window.__mockApp!.calls.flatMap((c) => (c.call === "pap_frame" ? [c.args.frame] : []))) as PapPageFrame[],
  );
}

/** The host's copy of the page's tree: the nodes that hang from the root now. */
function treeOf(fs: PapPageFrame[]): PapPageNode[] {
  let nodes = new Map<number, PapPageNode>();
  let staged: Map<number, PapPageNode> | null = null;
  let root = 0;
  for (const f of fs) {
    if (f.kind === "snapshot") {
      staged ??= new Map();
      for (const n of f.nodes) staged.set(n.id, { ...n });
      if (!f.more) {
        nodes = staged;
        staged = null;
        root = f.root;
      }
    } else if (f.kind === "diff") {
      for (const u of f.upserts) nodes.set(u.id, { ...nodes.get(u.id), ...u });
      for (const id of f.removed) nodes.delete(id);
    }
  }
  const out: PapPageNode[] = [];
  const stack = [root];
  while (stack.length) {
    const n = nodes.get(stack.pop()!);
    if (!n) continue;
    out.push(n);
    stack.push(...(n.children ?? []));
  }
  return out;
}

/** Key -> node, for every keyed node the page shows now. */
async function keyed(page: Page): Promise<Map<string, PapPageNode>> {
  const out = new Map<string, PapPageNode>();
  for (const n of treeOf(await frames(page))) if (n.key) out.set(n.key, n);
  return out;
}

/** Waits until the page shows every key in `keys`. */
async function waitKeys(page: Page, keys: string[]): Promise<Map<string, PapPageNode>> {
  await expect
    .poll(async () => {
      const have = await keyed(page);
      return keys.filter((k) => !have.has(k));
    })
    .toEqual([]);
  return keyed(page);
}

/** Every verb descriptor the page sent, by id (the latest of each). */
async function descriptors(page: Page): Promise<Map<string, ActionDescriptorJson>> {
  const out = new Map<string, ActionDescriptorJson>();
  for (const f of await frames(page)) {
    const acts = f.kind === "snapshot" || f.kind === "diff" ? (f.actions ?? []) : [];
    for (const a of acts) out.set(a.id, a);
  }
  return out;
}

/** The index of verb `id`, once its descriptor was sent. */
async function verb(page: Page, id: string): Promise<number> {
  let index = 0;
  await expect
    .poll(async () => {
      index = (await descriptors(page)).get(id)?.index ?? 0;
      return index;
    })
    .toBeGreaterThanOrEqual(FIRST_APP_VERB);
  return index;
}

let nextRequest = 1;

/** Sends an invoke, as the host does, and waits for its result. */
async function invoke(
  page: Page,
  action: number,
  params: Record<string, string | number | boolean>,
  node?: number,
): Promise<PapPageResult> {
  const requestId = nextRequest++;
  const data: Record<string, unknown> = { requestId, action, params, deadlineUnixMs: String(Date.now() + 20_000) };
  if (node !== undefined) data.node = node;
  await emitApp(page, { event: "pap_invoke", data });
  let result: PapPageResult | undefined;
  await expect
    .poll(
      async () => {
        const calls = await appCalls(page);
        const r = calls.find((c) => c.call === "pap_result" && c.args.result.requestId === requestId);
        result = r?.call === "pap_result" ? r.args.result : undefined;
        return result !== undefined;
      },
      { timeout: 15_000 },
    )
    .toBe(true);
  return result!;
}

/** Calls app verb `id` by name. */
async function call(page: Page, id: string, params: Record<string, string | number | boolean> = {}): Promise<PapPageResult> {
  return invoke(page, await verb(page, id), params);
}

const noteList = (page: Page) => page.evaluate(() => window.__mockApp!.notes.map((n) => ({ id: n.id, body: n.body })));
const noteBin = (page: Page) => page.evaluate(() => window.__mockApp!.bin.map((n) => n.id));

// ---- Notes ------------------------------------------------------------------

const NOTES: MockNote[] = [
  { id: "n-shop", body: "Shopping\nmilk\neggs", pinned: false, updated: 1_700_000_100 },
  { id: "n-exam", body: "Exam dates\nMaths 4 March", pinned: false, updated: 1_700_000_000 },
];

async function mountNotes(page: Page) {
  await mountApp(page, "notes", { notes: structuredClone(NOTES), replies: ON });
  // The newest note opens first.
  await expect(page.getByRole("textbox", { name: "Note" })).toHaveValue("Shopping\nmilk\neggs");
}

test("notes_main_buttons_have_keys_and_verbs_say_risk_and_undo", async ({ page }) => {
  await mountNotes(page);
  const keys = await waitKeys(page, ["notes.new", "notes.search", "notes.body", "notes.pin", "notes.summarise", "notes.delete", "notes.item.n-shop", "notes.item.n-exam"]);
  expect(keys.get("notes.new")!.name).toBe("New note");
  await verb(page, "notes.undo");
  const d = await descriptors(page);
  const shape = (id: string) => {
    const x = d.get(id)!;
    return { risk: x.risk, undo: x.undo, params: x.params };
  };
  expect(shape("notes.new")).toEqual({ risk: "change", undo: "app", params: [] });
  expect(shape("notes.set_title")).toEqual({ risk: "change", undo: "app", params: [{ name: "title", kind: "string" }] });
  expect(shape("notes.append")).toEqual({ risk: "change", undo: "app", params: [{ name: "text", kind: "string" }] });
  expect(shape("notes.delete")).toEqual({ risk: "delete", undo: "app", params: [] });
  expect(shape("notes.undo")).toEqual({ risk: "change", undo: "none", params: [{ name: "token", kind: "string" }] });
});

test("notes_new_verb_opens_an_empty_note_and_returns_token", async ({ page }) => {
  await mountNotes(page);
  const r = await call(page, "notes.new");
  expect(r.status).toBe("done");
  expect(r.undoToken).toMatch(/^notes-/);
  const notes = await noteList(page);
  expect(notes).toHaveLength(3);
  const made = notes.find((n) => !NOTES.some((o) => o.id === n.id))!;
  expect(made.body).toBe("");
  // It is the note shown, and the agent took no focus from the student.
  await expect(page.getByRole("textbox", { name: "Note" })).toHaveValue("");
  await expect(page.getByRole("button", { name: /^Empty note/ })).toHaveAttribute("aria-current", "true");
  expect(await page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? null)).not.toBe("Note");
  expect(r.resultSeq).toBeGreaterThan(0);
});

test("notes_undo_token_reverts_new_note", async ({ page }) => {
  await mountNotes(page);
  const made = await call(page, "notes.new");
  const id = (await noteList(page)).find((n) => !NOTES.some((o) => o.id === n.id))!.id;
  const undone = await call(page, "notes.undo", { token: made.undoToken! });
  expect(undone).toMatchObject({ status: "done" });
  expect(undone.undoToken).toBeUndefined();
  // Into the trash (Notes' own), so nothing is lost for good.
  expect((await noteList(page)).map((n) => n.id).sort()).toEqual(["n-exam", "n-shop"]);
  expect(await noteBin(page)).toEqual([id]);
  await expect(page.getByRole("button", { name: /^Empty note/ })).toHaveCount(0);
  // A token is used once.
  expect(await call(page, "notes.undo", { token: made.undoToken! })).toMatchObject({ status: "refused" });

  // A new note the student has written in since is left alone.
  const again = await call(page, "notes.new");
  await page.getByRole("textbox", { name: "Note" }).fill("my own words");
  await page.getByRole("textbox", { name: "Note" }).blur();
  await expect.poll(async () => (await noteList(page)).some((n) => n.body === "my own words")).toBe(true);
  const kept = await call(page, "notes.undo", { token: again.undoToken! });
  expect(kept.status).toBe("refused");
  expect(kept.message).toMatch(/written in/);
  expect((await noteList(page)).some((n) => n.body === "my own words")).toBe(true);
});

test("notes_set_title_verb_replaces_the_title_line_and_undoes", async ({ page }) => {
  await mountNotes(page);
  const r = await call(page, "notes.set_title", { title: "Groceries" });
  expect(r.status).toBe("done");
  expect(r.undoToken).toMatch(/^notes-/);
  expect((await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Groceries\nmilk\neggs");
  await expect(page.getByRole("textbox", { name: "Note" })).toHaveValue("Groceries\nmilk\neggs");
  await expect(page.getByRole("button", { name: /^Groceries/ })).toBeVisible();

  // The student goes on writing below the title; undo takes back only the title.
  const field = page.getByRole("textbox", { name: "Note" });
  await field.press("ControlOrMeta+End");
  await field.pressSequentially("\nbread");
  await field.blur();
  await expect.poll(async () => (await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Groceries\nmilk\neggs\nbread");
  expect(await call(page, "notes.undo", { token: r.undoToken! })).toMatchObject({ status: "done" });
  expect((await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Shopping\nmilk\neggs\nbread");
  await expect(field).toHaveValue("Shopping\nmilk\neggs\nbread");

  // A title is one short line.
  expect(await call(page, "notes.set_title", { title: "two\nlines" })).toMatchObject({ status: "refused" });
  expect(await call(page, "notes.set_title", { title: "x".repeat(81) })).toMatchObject({ status: "refused" });
  expect(await call(page, "notes.set_title", { title: "   " })).toMatchObject({ status: "refused" });
});

test("notes_set_title_never_overwrites_a_checklist_line", async ({ page }) => {
  await mountApp(page, "notes", {
    notes: [{ id: "n-list", body: "- [ ] milk\n- [x] eggs", pinned: false, updated: 1_700_000_100 }],
    replies: ON,
  });
  // A note of ticks is shown as drawn (PvNotes), its items as check boxes.
  await expect(page.getByRole("checkbox", { name: "milk" })).not.toBeChecked();
  const r = await call(page, "notes.set_title", { title: "Shopping" });
  expect(r.status).toBe("done");
  // The item stays; the title goes above it.
  expect((await noteList(page))[0]!.body).toBe("Shopping\n- [ ] milk\n- [x] eggs");
  await expect(page.getByRole("region", { name: "Note" }).getByRole("heading", { name: "Shopping" })).toBeVisible();
  expect(await call(page, "notes.undo", { token: r.undoToken! })).toMatchObject({ status: "done" });
  expect((await noteList(page))[0]!.body).toBe("- [ ] milk\n- [x] eggs");
});

test("notes_append_verb_adds_a_line_and_undoes", async ({ page }) => {
  await mountNotes(page);
  const r = await call(page, "notes.append", { text: "bread" });
  expect(r.status).toBe("done");
  expect(r.undoToken).toMatch(/^notes-/);
  expect((await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Shopping\nmilk\neggs\nbread");
  await expect(page.getByRole("textbox", { name: "Note" })).toHaveValue("Shopping\nmilk\neggs\nbread");

  // Undo works on that note even after the student moved to another one.
  await page.getByRole("button", { name: /^Exam dates/ }).click();
  await expect(page.getByRole("textbox", { name: "Note" })).toHaveValue("Exam dates\nMaths 4 March");
  expect(await call(page, "notes.undo", { token: r.undoToken! })).toMatchObject({ status: "done" });
  expect((await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Shopping\nmilk\neggs");
  await expect(page.getByRole("textbox", { name: "Note" })).toHaveValue("Exam dates\nMaths 4 March");

  // Too much for a note, or nothing at all, is refused and changes nothing.
  expect(await call(page, "notes.append", { text: "x".repeat(40_000) })).toMatchObject({ status: "refused" });
  expect(await call(page, "notes.append", { text: "" })).toMatchObject({ status: "refused" });
  expect((await noteList(page)).find((n) => n.id === "n-exam")!.body).toBe("Exam dates\nMaths 4 March");
});

test("notes_append_undo_refuses_when_the_text_changed", async ({ page }) => {
  await mountNotes(page);
  const r = await call(page, "notes.append", { text: "bread" });
  const field = page.getByRole("textbox", { name: "Note" });
  await field.fill("Shopping\nmilk\neggs\nbrown bread!");
  await field.blur();
  await expect.poll(async () => (await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Shopping\nmilk\neggs\nbrown bread!");
  expect(await call(page, "notes.undo", { token: r.undoToken! })).toMatchObject({ status: "refused" });
  expect((await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Shopping\nmilk\neggs\nbrown bread!");
});

test("notes_undo_never_writes_into_a_trashed_note", async ({ page }) => {
  await mountNotes(page);
  const r = await call(page, "notes.append", { text: "bread" });
  // The student deletes the note themself (it goes to the trash).
  await page.getByRole("button", { name: "Delete note" }).click();
  await expect.poll(() => noteBin(page)).toEqual(["n-shop"]);
  const saves = (await appCalls(page)).filter((c) => c.call === "notes_save").length;
  const undone = await call(page, "notes.undo", { token: r.undoToken! });
  expect(undone.status).toBe("refused");
  expect(undone.message).toMatch(/trash/);
  // Not written, not brought back.
  expect((await appCalls(page)).filter((c) => c.call === "notes_save")).toHaveLength(saves);
  expect((await noteList(page)).map((n) => n.id)).toEqual(["n-exam"]);
  expect(await noteBin(page)).toEqual(["n-shop"]);
});

test("notes_delete_verb_moves_to_trash_and_undo_restores", async ({ page }) => {
  await mountNotes(page);
  const r = await call(page, "notes.delete");
  expect(r.status).toBe("done");
  expect(r.undoToken).toMatch(/^notes-/);
  expect((await noteList(page)).map((n) => n.id)).toEqual(["n-exam"]);
  expect(await noteBin(page)).toEqual(["n-shop"]);
  await expect(page.getByRole("button", { name: /^Shopping/ })).toHaveCount(0);

  expect(await call(page, "notes.undo", { token: r.undoToken! })).toMatchObject({ status: "done" });
  expect((await noteList(page)).map((n) => n.id).sort()).toEqual(["n-exam", "n-shop"]);
  expect((await noteList(page)).find((n) => n.id === "n-shop")!.body).toBe("Shopping\nmilk\neggs");
  await expect(page.getByRole("button", { name: /^Shopping/ })).toBeVisible();
});

test("notes_verbs_refuse_without_an_open_note", async ({ page }) => {
  await mountApp(page, "notes", { notes: [], replies: ON });
  await expect(page.getByText("Choose a note, or start a new one.")).toBeVisible();
  for (const [id, params] of [
    ["notes.set_title", { title: "A" }],
    ["notes.append", { text: "A" }],
    ["notes.delete", {}],
  ] as const) {
    const r = await call(page, id, params);
    expect(r.status, id).toBe("refused");
    expect(r.message, id).toMatch(/No note is open/);
  }
  expect(await call(page, "notes.undo", { token: "notes-nope-1" })).toMatchObject({ status: "refused" });
});

// ---- Files ------------------------------------------------------------------

const HOME = "a0000000000000000000000000000001";
const DOCS = "a0000000000000000000000000000002";
const TXT = "a0000000000000000000000000000003";
const PDF = "a0000000000000000000000000000004";
const ESSAY = "a0000000000000000000000000000005";

const tree = (): MockFs => ({
  places: [{ id: "home", label: "Home", token: HOME }],
  items: [
    { token: HOME, name: "Home", parent: null, is_dir: true },
    { token: DOCS, name: "Documents", parent: HOME, is_dir: true },
    { token: TXT, name: "notes.txt", parent: HOME, is_dir: false },
    { token: PDF, name: "report.pdf", parent: HOME, is_dir: false },
    { token: ESSAY, name: "essay.docx", parent: DOCS, is_dir: false },
  ],
  bin: [],
  opened: [],
});

const fsOf = (page: Page) => page.evaluate(() => structuredClone(window.__mockApp!.fs!));

async function mountFiles(page: Page) {
  await mountApp(page, "files", { fs: tree(), replies: ON });
  await expect(page.getByRole("option", { name: /^notes\.txt/ })).toBeVisible();
}

/** The `files.item.<token>` keys the page shows now, in order. */
async function itemKeys(page: Page): Promise<string[]> {
  return treeOf(await frames(page))
    .map((n) => n.key ?? "")
    .filter((k) => k.startsWith("files.item."));
}

/** The documents the page named in its latest snapshot. */
async function documents(page: Page): Promise<string[] | undefined> {
  const snaps = (await frames(page)).filter((f) => f.kind === "snapshot");
  const last = snaps[snaps.length - 1];
  return last?.kind === "snapshot" ? last.documents : undefined;
}

test("files_items_carry_tokens_in_keys", async ({ page }) => {
  await mountFiles(page);
  await expect.poll(async () => (await itemKeys(page)).sort()).toEqual([DOCS, TXT, PDF].map((t) => `files.item.${t}`).sort());
  const keys = await keyed(page);
  expect(keys.get(`files.item.${TXT}`)!.name).toMatch(/^notes\.txt/);
  await waitKeys(page, ["files.new_folder", "files.filter", "files.sort", "files.list", "files.place.home", "files.bin", "files.ask"]);

  // files.open with a row's token: a file opens in its program …
  const opened = await call(page, "files.open", { file: TXT });
  expect(opened).toMatchObject({ status: "done" });
  expect(opened.undoToken).toBeUndefined();
  expect((await fsOf(page)).opened).toEqual([TXT]);
  // … and a folder opens in Files, whose rows then carry their own tokens.
  expect(await call(page, "files.open", { file: DOCS })).toMatchObject({ status: "done" });
  await expect(page.getByRole("option", { name: /^essay\.docx/ })).toBeVisible();
  await expect.poll(() => itemKeys(page)).toEqual([`files.item.${ESSAY}`]);
  // The folder shown is the page's document (what Plutos snapshots before a change).
  await expect.poll(() => documents(page)).toEqual([DOCS]);

  // A token that isn't a row here is refused, and nothing opens.
  const r = await call(page, "files.open", { file: PDF });
  expect(r.status).toBe("refused");
  expect((await fsOf(page)).opened).toEqual([TXT]);
});

test("files_verbs_never_take_paths", async ({ page }) => {
  await mountFiles(page);
  await verb(page, "files.rename");
  const files = [...(await descriptors(page)).values()].filter((d) => d.id.startsWith("files."));
  expect(files.map((d) => d.id).sort()).toEqual(["files.move_to_bin", "files.new_folder", "files.open", "files.rename"]);
  const fileParams = (d: ActionDescriptorJson) => d.params.filter((p) => p.name === "file" || p.kind === "file_token");
  for (const d of files) {
    for (const p of fileParams(d)) expect(p, `${d.id} ${p.name}`).toEqual({ name: "file", kind: "file_token" });
    // Every other param is plain words (a name), never a place on disk.
    for (const p of d.params.filter((x) => x.name !== "file")) expect(p, d.id).toEqual({ name: "name", kind: "string" });
  }
  const shape = (id: string) => {
    const d = files.find((x) => x.id === id)!;
    return { risk: d.risk, undo: d.undo, params: d.params.map((p) => p.name) };
  };
  // Opening starts a program: asked first, like any change.
  expect(shape("files.open")).toEqual({ risk: "change", undo: "none", params: ["file"] });
  expect(shape("files.new_folder")).toEqual({ risk: "change", undo: "files", params: ["name"] });
  expect(shape("files.move_to_bin")).toEqual({ risk: "delete", undo: "files", params: ["file"] });
  expect(shape("files.rename")).toEqual({ risk: "change", undo: "files", params: ["file", "name"] });
});

test("files_new_folder_verb_makes_a_folder_here", async ({ page }) => {
  await mountFiles(page);
  await expect.poll(() => documents(page)).toEqual([HOME]);
  const r = await call(page, "files.new_folder", { name: "Maths" });
  expect(r).toMatchObject({ status: "done" });
  // Plutos's snapshot is the undo, so the app hands out no token.
  expect(r.undoToken).toBeUndefined();
  const made = (await fsOf(page)).items.find((x) => x.name === "Maths")!;
  expect(made).toMatchObject({ parent: HOME, is_dir: true });
  await expect.poll(async () => (await itemKeys(page)).includes(`files.item.${made.token}`)).toBe(true);
  // It is not left half way through a rename, and the field took no focus.
  await expect(page.getByRole("textbox", { name: "New name" })).toHaveCount(0);

  for (const bad of ["", "   ", "a/b", "..", "x".repeat(256)]) {
    expect(await call(page, "files.new_folder", { name: bad }), JSON.stringify(bad)).toMatchObject({ status: "refused" });
  }
  // Not in the Bin: there is no folder there to make one in.
  await page.getByRole("button", { name: /^Bin/ }).click();
  await expect(page.getByRole("listbox", { name: "Bin" })).toBeVisible();
  expect(await call(page, "files.new_folder", { name: "Other" })).toMatchObject({ status: "refused" });
  expect((await fsOf(page)).items.filter((x) => x.is_dir)).toHaveLength(3);
});

test("files_move_to_bin_verb_moves_one_item", async ({ page }) => {
  await mountFiles(page);
  const r = await call(page, "files.move_to_bin", { file: TXT });
  expect(r).toMatchObject({ status: "done" });
  expect(r.undoToken).toBeUndefined();
  const fs = await fsOf(page);
  expect(fs.bin.map((x) => x.token)).toEqual([TXT]);
  expect(fs.items.some((x) => x.token === TXT)).toBe(false);
  await expect(page.getByRole("option", { name: /^notes\.txt/ })).toHaveCount(0);
  await expect.poll(async () => (await itemKeys(page)).includes(`files.item.${TXT}`)).toBe(false);

  // A token not shown here (one in another folder, or made up) is refused.
  expect(await call(page, "files.move_to_bin", { file: ESSAY })).toMatchObject({ status: "refused" });
  expect(await call(page, "files.move_to_bin", { file: "../../etc/passwd" })).toMatchObject({ status: "refused" });
  expect((await fsOf(page)).bin).toHaveLength(1);
  expect((await appCalls(page)).filter((c) => c.call === "files_trash")).toHaveLength(1);
});

test("files_rename_verb_renames_and_the_row_gets_a_new_token", async ({ page }) => {
  await mountFiles(page);
  const r = await call(page, "files.rename", { file: PDF, name: "final.pdf" });
  expect(r).toMatchObject({ status: "done" });
  expect(r.undoToken).toBeUndefined();
  const now = (await fsOf(page)).items.find((x) => x.name === "final.pdf")!;
  expect(now.token).not.toBe(PDF);
  await expect(page.getByRole("option", { name: /^final\.pdf/ })).toBeVisible();
  await expect.poll(async () => (await itemKeys(page)).sort()).toEqual([DOCS, TXT, now.token].map((t) => `files.item.${t}`).sort());

  // The old token is gone; bad names never reach the host.
  expect(await call(page, "files.rename", { file: PDF, name: "again.pdf" })).toMatchObject({ status: "refused" });
  const before = (await appCalls(page)).filter((c) => c.call === "files_rename").length;
  for (const bad of ["", "a/b", ".", "x".repeat(256)]) {
    expect(await call(page, "files.rename", { file: TXT, name: bad }), JSON.stringify(bad)).toMatchObject({ status: "refused" });
  }
  expect((await appCalls(page)).filter((c) => c.call === "files_rename")).toHaveLength(before);
});

test("files_open_shows_a_zip_and_extracts_nothing", async ({ page }) => {
  const ZIP = "a0000000000000000000000000000006";
  const fs = tree();
  fs.items.push({ token: ZIP, name: "trip.zip", parent: HOME, is_dir: false });
  fs.zips = { [ZIP]: { inside: { files: 2, folders: 0, size: 30, names: ["a.txt", "b.txt"] }, ask: "Extract it anyway?" } };
  await mountApp(page, "files", { fs, replies: ON });
  const row = page.getByRole("option", { name: /^trip\.zip/ });
  const panel = page.getByRole("complementary", { name: "Preview" });
  await expect(row).toBeVisible();
  // The side panel is switched off: it comes back for a zip.
  await emitApp(page, { event: "menu", data: { item: "view.preview" } });
  await expect(panel).toHaveCount(0);
  const r = await call(page, "files.open", { file: ZIP });
  expect(r).toMatchObject({ status: "done", message: "Files shows what is inside trip.zip. Nothing was extracted." });
  await expect(row).toHaveAttribute("aria-selected", "true");
  await expect(panel).toContainText("2 files, 30 B");
  const taken = async () => (await appCalls(page)).filter((c) => /^files_(zip_extract|job_)/.test(c.call)).map((c) => c.call);
  expect(await taken()).toEqual([]);
  expect((await fsOf(page)).opened).toEqual([]);

  // A person starts it. The assistant reads the panel, the question, the job
  // and the result, and presses none of their buttons.
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alertdialog")).toBeVisible();
  await page.evaluate(() => {
    const fs = window.__mockApp!.fs!;
    fs.jobs = [{ job: 2, state: "running", title: "Extracting big.zip", files: 1, of: 2, percent: 50 }];
    const made = { token: "a0000000000000000000000000000007", name: "old", kind: "folder", size: 0, modified: 0, is_dir: true, hidden: false, link_outside: false } as const;
    fs.ended = [{ job: 1, message: "old is ready.", undoable: true, made, place: "a0000000000000000000000000000002", rename: false }];
  });
  await emitApp(page, { event: "files_jobs", data: null });
  await expect(page.getByRole("button", { name: "Undo" })).toBeVisible();
  const before = await taken();
  const buttons = async (key: string) => under(treeOf(await frames(page)), key).filter((n) => n.role === "Button");
  await expect.poll(async () => (await buttons("files.zip")).map((n) => n.name).sort()).toEqual(["Extract", "Extract to…"]);
  await expect.poll(async () => (await buttons("files.jobs")).map((n) => n.name).sort()).toEqual(["Cancel", "Don't extract", "Extract anyway", "Open", "Undo"]);
  for (const n of [...(await buttons("files.zip")), ...(await buttons("files.jobs"))]) {
    expect((n.actions ?? []).filter((a) => !SCROLLING.has(a)), n.name).toEqual([]);
    expect(await invoke(page, STANDARD_VERBS.press, {}, n.id), n.name).toMatchObject({ status: "refused" });
  }
  expect(await taken()).toEqual(before);
  expect(before).toEqual(["files_zip_extract"]);
});

test("files_compress_is_see_only", async ({ page }) => {
  await mountFiles(page);
  await page.getByRole("option", { name: /^notes\.txt/ }).click();
  const button = async () => under(treeOf(await frames(page)), "files.compress").filter((n) => n.role === "Button");
  await expect.poll(async () => (await button()).map((n) => n.name)).toEqual(["Compress"]);
  const [n] = await button();
  expect((n!.actions ?? []).filter((a) => !SCROLLING.has(a))).toEqual([]);
  expect(await invoke(page, STANDARD_VERBS.press, {}, n!.id)).toMatchObject({ status: "refused" });
  expect((await appCalls(page)).filter((c) => c.call === "files_compress")).toEqual([]);
});

test("files_network_server_and_eject_are_see_only", async ({ page }) => {
  const USB = "a00000000000000000000000000000d1";
  await mountApp(page, "files", { fs: { ...tree(), drives: [{ label: "USB stick", token: USB, mounted: true, removable: true, network: false }] }, replies: ON });
  await expect(page.getByRole("button", { name: "Eject USB stick" })).toBeVisible();
  const keys = await waitKeys(page, ["files.connect", `files.eject.${USB}`]);
  for (const k of ["files.connect", `files.eject.${USB}`]) {
    const n = keys.get(k)!;
    expect(n.actions ?? [], k).not.toContain(STANDARD_VERBS.press);
    expect(await invoke(page, STANDARD_VERBS.press, {}, n.id), k).toMatchObject({ status: "refused" });
  }
  // Nothing was asked of the host, and no address field opened.
  expect((await appCalls(page)).filter((c) => c.call === "files_eject" || c.call === "files_connect")).toEqual([]);
  await expect(page.getByRole("textbox", { name: "Server address" })).toHaveCount(0);

  // The student opens the form: the agent can't fill it in or press Connect.
  await page.getByRole("button", { name: "Connect to a server…" }).click();
  await expect(page.getByRole("textbox", { name: "Server address" })).toBeVisible();
  await waitKeys(page, ["files.connect_form"]);
  const form = under(treeOf(await frames(page)), "files.connect_form");
  expect(form.length).toBeGreaterThan(1);
  for (const n of form) expect((n.actions ?? []).filter((a) => !SCROLLING.has(a)), `${n.role} ${n.name}`).toEqual([]);
  const field = form.find((n) => n.role === "TextInput" || n.role === "SearchInput")!;
  expect(await invoke(page, STANDARD_VERBS.set_value, { value: "smb://evil/share" }, field.id)).toMatchObject({ status: "refused" });
  const go = form.find((n) => n.role === "Button")!;
  expect(await invoke(page, STANDARD_VERBS.press, {}, go.id)).toMatchObject({ status: "refused" });
  expect((await appCalls(page)).filter((c) => c.call === "files_connect")).toEqual([]);
});

// ---- Calculator ---------------------------------------------------------------

test("calc_evaluate_verb_answers_and_shows_the_sum", async ({ page }) => {
  await mountApp(page, "calculator", { replies: ON });
  await waitKeys(page, ["calc.result", "calc.key.7", "calc.key.plus", "calc.key.equals", "calc.key.clear", "calc.mode.standard", "calc.history"]);
  await verb(page, "calc.evaluate");
  const d = (await descriptors(page)).get("calc.evaluate")!;
  expect({ risk: d.risk, undo: d.undo, params: d.params }).toEqual({ risk: "read", undo: "none", params: [{ name: "expression", kind: "string" }] });

  const r = await call(page, "calc.evaluate", { expression: "12*3+4" });
  expect(r).toMatchObject({ status: "done", message: "40" });
  expect(r.undoToken).toBeUndefined();
  await expect(page.locator("#answer-text")).toHaveText("40");

  const bad = await call(page, "calc.evaluate", { expression: "2+" });
  expect(bad).toMatchObject({ status: "failed", message: "That isn't a sum I can read" });
  expect(await call(page, "calc.evaluate", { expression: "1+".repeat(150) + "1" })).toMatchObject({ status: "refused" });
});

test("calc_evaluate_reads_hyphens_as_minus", async ({ page }) => {
  // The engine reads - and − alike and has no 1e-5 notation (pikko_apps_core
  // calc::lex: a number is digits and a point), so writing - as the keypad's
  // − changes no sum.
  await mountApp(page, "calculator", { replies: ON });
  expect(await call(page, "calc.evaluate", { expression: "10-2-3" })).toMatchObject({ status: "done", message: "5" });
  const hyphen = await call(page, "calc.evaluate", { expression: "1e-5" });
  const minus = await call(page, "calc.evaluate", { expression: "1e−5" });
  expect({ status: hyphen.status, message: hyphen.message }).toEqual({ status: minus.status, message: minus.message });
});

test("calc_evaluate_leaves_a_sum_being_typed_alone", async ({ page }) => {
  await mountApp(page, "calculator", { replies: ON });
  await page.keyboard.type("7+");
  await expect(page.locator("#answer-text")).toHaveText("7+");
  const r = await call(page, "calc.evaluate", { expression: "2*21" });
  expect(r).toMatchObject({ status: "done", message: "42" });
  await expect(page.locator("#answer-text")).toHaveText("7+");
});

// ---- Settings -------------------------------------------------------------------

/** The node keyed `key` and every node under it. */
function under(nodes: PapPageNode[], key: string): PapPageNode[] {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const top = nodes.find((n) => n.key === key);
  const out: PapPageNode[] = [];
  const stack = top ? [top.id] : [];
  while (stack.length) {
    const n = byId.get(stack.pop()!);
    if (!n) continue;
    out.push(n);
    stack.push(...(n.children ?? []));
  }
  return out;
}

const SCROLLING = new Set<number>([STANDARD_VERBS.scroll_into_view, STANDARD_VERBS.scroll_by]);

/** The nodes of Settings' page (not its sidebar) that offer any verb but scrolling. */
async function acting(page: Page): Promise<string[]> {
  const page_ = under(treeOf(await frames(page)), "settings.content");
  expect(page_.length).toBeGreaterThan(5);
  return page_.filter((n) => (n.actions ?? []).some((a) => !SCROLLING.has(a))).map((n) => `${n.role} ${n.key ?? ""} ${n.name ?? ""}`);
}

const ACCESS = {
  ...ON,
  prefs_get: { bool: false },
  prefs_set: null,
  access_info: { sticky_keys: true },
};

test("settings_has_keys_but_no_verbs", async ({ page }) => {
  await mountApp(page, "settings", { page: "accessibility", replies: ACCESS });
  await expect(page.getByRole("switch", { name: "High contrast" })).toBeVisible();
  const keys = await waitKeys(page, [
    "settings.search",
    "settings.content",
    "settings.page.ai",
    "settings.page.accessibility",
    "settings.accessibility.reader",
    "settings.accessibility.contrast",
    "settings.accessibility.motion",
    "settings.accessibility.sticky",
    "settings.accessibility.keyboard",
  ]);
  // Every switch the page shows has a key …
  const switches = treeOf(await frames(page)).filter((n) => n.role === "Switch");
  expect(switches.length).toBeGreaterThanOrEqual(5);
  for (const s of switches) expect(s.key, s.name).toMatch(/^settings\.accessibility\.[a-z_]+$/);
  // … and nothing to act with: no app verbs, and no verb on the page's
  // controls but scrolling (every Settings change goes through set_pref).
  expect((await descriptors(page)).size).toBe(0);
  expect(await acting(page)).toEqual([]);
  const contrast = keys.get("settings.accessibility.contrast")!;
  expect(contrast.actions ?? []).not.toContain(STANDARD_VERBS.press);
  const r = await invoke(page, STANDARD_VERBS.press, {}, contrast.id);
  expect(r.status).toBe("refused");
  await expect(page.getByRole("switch", { name: "High contrast" })).not.toBeChecked();
  expect((await appCalls(page)).filter((c) => c.call === "prefs_set")).toEqual([]);

  // Moving between pages (the sidebar) still works by name: reading is fine.
  const ai = keys.get("settings.page.ai")!;
  expect(ai.actions ?? []).toContain(STANDARD_VERBS.press);
});

test("settings_back_button_works_in_a_narrow_window", async ({ page }) => {
  await mountApp(page, "settings", { page: "accessibility", replies: ACCESS, size: { width: 600, height: 800 } });
  await expect(page.getByRole("switch", { name: "High contrast" })).toBeVisible();
  const keys = await waitKeys(page, ["settings.back", "settings.content", "settings.accessibility.contrast"]);
  expect(await acting(page)).toEqual([]);
  const back = keys.get("settings.back")!;
  expect(back.actions ?? []).toContain(STANDARD_VERBS.press);
  expect(await invoke(page, STANDARD_VERBS.press, {}, back.id)).toMatchObject({ status: "done" });
  await expect(page.getByRole("listbox", { name: "Settings pages" })).toBeVisible();
});

const AI = {
  ...ON,
  ai_overview: {
    status: { device_only: false, cloud_configured: false, local_model: false, safe_mode: null },
    prefs: {
      cloud_model: "model",
      tone: "brief",
      formality: "friendly",
      assistant_name: "Plutos",
      window_sort: false,
      show_me_how: false,
      notes_cloud: "ask",
      cloud_folders: [],
    },
    spend: { month_cents: 0, cap_usd: 10 },
    tiers: [],
  },
  ai_privacy_dashboard: { cloud_log: [], camera_in_use: [], mic_in_use: [] },
  ai_never_show_list: { defaults: [], mine: [], installed: [] },
  prefs_get: { bool: false },
  phone_info: { available: true, on: false, running: false, phones: [], pairing: { state: "idle" } },
};

test("settings_ai_switches_are_keyed_and_the_agent_cannot_raise_its_rights", async ({ page }) => {
  await mountApp(page, "settings", { page: "ai", replies: AI });
  await expect(page.getByRole("switch", { name: /see my screen and use apps/ })).toBeVisible();
  const keys = await waitKeys(page, [
    "settings.ai.device_only",
    "settings.ai.show_me_how",
    "settings.ai.window_sort",
    "settings.ai.screen_access",
    "settings.ai.phone_control",
  ]);
  expect(await acting(page)).toEqual([]);
  const screen = keys.get("settings.ai.screen_access")!;
  expect(await invoke(page, STANDARD_VERBS.press, {}, screen.id)).toMatchObject({ status: "refused" });
  expect(await invoke(page, STANDARD_VERBS.focus, {}, screen.id)).toMatchObject({ status: "refused" });
  await expect(page.getByRole("switch", { name: /see my screen and use apps/ })).not.toBeChecked();
  expect((await appCalls(page)).filter((c) => c.call === "prefs_set" || c.call.startsWith("ai_set") || c.call === "phone_set_on")).toEqual([]);
});

// ---- Podcasts -----------------------------------------------------------------

test("podcasts_plays_the_latest_episode_of_a_show_the_person_names", async ({ page }) => {
  const shows = ["Bread at home", "Bread on holiday", "Rome, slowly"].map((name, i) => ({ id: `s${i}`, name, art: null, new: 0 }));
  const latest = { show: "s0", id: "rye", title: "Rye", published: null, length_s: null, position_s: 0, played: false, new: false, bytes: null, can_play: true };
  await mountApp(page, "podcasts", {
    replies: {
      ...ON,
      podcasts_state: { revision: 1, shows, new: 0, player: null, downloads: [], space: 0, keep_days: 7 },
      podcasts_list: { about: null, shows: [], episodes: [latest], total: 9 },
    },
  });
  await waitKeys(page, ["podcasts.add", "podcasts.search", "podcasts.new", "podcasts.downloads", "podcasts.show.s2"]);
  expect(await call(page, "podcasts.play_latest", { show: "bread at HOME" })).toMatchObject({ status: "done" });
  const made = (await appCalls(page)).filter((c) => c.call === "podcasts_play" || (c.call === "podcasts_list" && c.args.many === 1));
  expect(made).toEqual([
    { call: "podcasts_list", args: { which: { show: "s0" }, many: 1 } },
    { call: "podcasts_play", args: { show: "s0", episode: "rye" } },
  ]);
  const two = await call(page, "podcasts.play_latest", { show: "bread" });
  expect(two).toMatchObject({ status: "refused", message: expect.stringContaining("Bread at home, Bread on holiday") });
  expect(await call(page, "podcasts.play_latest", { show: "gardens" })).toMatchObject({ status: "refused" });
  expect((await appCalls(page)).filter((c) => c.call === "podcasts_play")).toHaveLength(1);
});

// ---- Clock ------------------------------------------------------------------

test("clock_sets_an_alarm_starts_a_timer_and_switches_one", async ({ page }) => {
  await mountApp(page, "clock", { clock: clockWith(), replies: ON });
  const keys = await waitKeys(page, ["clock.alarm.4", "clock.switch.4", "clock.timer.5.pause", "clock.new_alarm", "clock.line"]);
  expect(keys.get("clock.switch.4")!.name).toBe("17:00 Water the plants");
  const line = page.getByPlaceholder("Wake me at 8 tomorrow");
  await line.fill("10 min");

  expect(await call(page, "clock.set_alarm", { time: "6:15 pm", days: "mon, thu", name: "Gym" })).toMatchObject({ status: "done" });
  await expect(page.getByRole("button", { name: "18:15 Gym Monday and Thursday" })).toBeVisible();
  expect(await call(page, "clock.start_timer", { minutes: 1.5, name: "Tea" })).toMatchObject({ status: "done" });
  // The person can take back what was done last, and goes on typing meanwhile.
  await expect(page.getByRole("listitem").filter({ hasText: "Tea" }).getByRole("button", { name: "Undo" })).toBeVisible();
  expect(await call(page, "clock.switch_alarm", { alarm: 4, on: true })).toMatchObject({ status: "done" });
  await expect(page.getByRole("switch", { name: "17:00 Water the plants" })).toBeChecked();
  await expect(line).toBeFocused();
  await expect(line).toHaveValue("10 min");
  const made = (await appCalls(page)).filter((c) => /^clock_(set|start|switch)/.test(c.call));
  expect(made).toEqual([
    { call: "clock_set_alarm", args: { id: null, hour: 18, minute: 15, days: 0b000_1001, name: "Gym", on: true } },
    { call: "clock_start_timer", args: { seconds: 90, name: "Tea" } },
    { call: "clock_switch_alarm", args: { id: 4, on: true } },
  ]);

  const d = await descriptors(page);
  for (const id of ["clock.set_alarm", "clock.start_timer", "clock.switch_alarm"]) {
    expect(d.get(id)).toMatchObject({ risk: "change", undo: "none" });
  }
  const no = { status: "refused" };
  expect(await call(page, "clock.set_alarm", { time: "soon", days: "once", name: "" })).toMatchObject(no);
  expect(await call(page, "clock.set_alarm", { time: "7:00", days: "someday", name: "" })).toMatchObject(no);
  expect(await call(page, "clock.start_timer", { minutes: 0, name: "" })).toMatchObject(no);
  expect(await call(page, "clock.start_timer", { minutes: 1441, name: "" })).toMatchObject(no);
  expect(await call(page, "clock.switch_alarm", { alarm: 77, on: true })).toMatchObject(no);
});

test("clock_never_lets_the_assistant_delete_an_alarm", async ({ page }) => {
  await mountApp(page, "clock", { clock: clockWith(), replies: ON });
  await page.getByRole("button", { name: "8:30 Yoga Saturday and Sunday" }).click();
  const n = (await waitKeys(page, ["clock.alarm.delete"])).get("clock.alarm.delete")!;
  expect(n.actions ?? []).not.toContain(STANDARD_VERBS.press);
  expect(await invoke(page, STANDARD_VERBS.press, {}, n.id)).toMatchObject({ status: "refused" });
  expect((await appCalls(page)).filter((c) => c.call === "clock_delete_alarm")).toEqual([]);
  await expect(page.getByRole("button", { name: "Delete", exact: true })).toBeVisible();
});

test("clock_tells_no_names_that_its_page_does_not_show", async ({ page }) => {
  const state = JSON.stringify({ shape: 1, page: 1, line: "", box: null, city: "" });
  await mountApp(page, "clock", { clock: clockWith(), replies: { ...ON, app_ready: { state, launch: null } } });
  await waitKeys(page, ["clock.stopwatch.start", "clock.stopwatch.lap"]);
  expect(await call(page, "clock.switch_alarm", { alarm: 1, on: false })).toMatchObject({ status: "done" });
  expect(await call(page, "clock.switch_alarm", { alarm: 77, on: false })).toMatchObject({ status: "refused" });
  // The page stays where the person has it.
  await expect(page.getByRole("heading", { name: "Stopwatch" })).toHaveCount(1);
  const sent = JSON.stringify((await appCalls(page)).filter((c) => c.call.startsWith("pap_")));
  for (const name of ["Wake up", "Yoga", "Call the bank", "Water the plants", "Rice", "London"]) expect(sent).not.toContain(name);
});
