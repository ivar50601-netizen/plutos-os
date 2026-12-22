// The known limits of the rules for outside pages, each shown as it is today
// (Task 44g): the fixture pages outside-limit* of
// src/surfaces/testpage/pap/fixture.ts, read as an outside website is. A test
// here passes while its limit is still there.
import { expect, test, type Page } from "@playwright/test";
import { mount } from "./harness";
import { STANDARD_VERBS as V, type PapPageFrame, type PapPageNode, type PapPageResult } from "../src/lib/pap/types";
import { BOX, MARKS, expectFromNode, type InvokeExpect } from "../src/lib/pap/outside";

async function open(page: Page, fixture: string) {
  await mount(page, "testpage", [], { query: `?probe=pap&fixture=${fixture}&outside=1` });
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

/** The host's copy of the tree after every frame so far. */
async function tree(page: Page): Promise<PapPageNode[]> {
  await expect.poll(async () => (await frames(page)).some((f) => f.kind === "snapshot" && !f.more)).toBe(true);
  await settled(page);
  const nodes = new Map<number, PapPageNode>();
  for (const f of await frames(page)) {
    if (f.kind === "snapshot") for (const n of f.nodes) nodes.set(n.id, { ...n });
    if (f.kind === "diff") {
      for (const n of f.upserts) nodes.set(n.id, { ...nodes.get(n.id), ...n });
      for (const id of f.removed) nodes.delete(id);
    }
  }
  return [...nodes.values()];
}

/** Every string in every frame so far, as one text. */
async function words(page: Page): Promise<string> {
  const out: string[] = [];
  const walk = (v: unknown) => {
    if (typeof v === "string") out.push(v);
    else if (Array.isArray(v)) v.forEach(walk);
    else if (v && typeof v === "object") Object.values(v).forEach(walk);
  };
  walk(await frames(page));
  return out.join("\n");
}

function byKey(nodes: PapPageNode[], key: string): PapPageNode {
  const n = nodes.find((x) => x.key === key);
  if (!n) throw new Error(`no node with key ${key}`);
  return n;
}

const judged = (n: PapPageNode): InvokeExpect => expectFromNode(n.name ?? "", n.description ?? "");

function invoke(page: Page, inv: { node: number; action: number }, expectation: InvokeExpect): Promise<PapPageResult> {
  return page.evaluate(
    ([i, e]) =>
      window.__papProvider!.invoke(
        { requestId: Math.floor(Math.random() * 1e9), params: {}, deadlineUnixMs: String(Date.now() + 2000), ...i },
        e,
      ),
    [inv, expectation] as const,
  );
}

const log = (page: Page) => page.evaluate(() => [...window.__papLog!]);

// ---- Text that may still be read though nobody sees it

test("limit_a_value_pushed_out_of_its_field_is_still_read", async ({ page }) => {
  await open(page, "outside-limits");
  const pushed = byKey(await tree(page), "pushed");
  // text-indent moves the words out of the field's box; the check looks at
  // the box.
  expect(pushed.value?.text).toBe("PUSHED-VALUE");
});

test("limit_text_shrunk_by_perspective_is_still_read", async ({ page }) => {
  await open(page, "outside-limit-perspective");
  await tree(page);
  // About 5 px a line: perspective doesn't count toward the shrinking check.
  expect(await words(page)).toContain("Far words");
});

test("limit_a_cover_drawn_by_a_shadow_is_missed", async ({ page }) => {
  await open(page, "outside-limit-shadow");
  await tree(page);
  // A white box shadow lies over the words; hit testing doesn't see shadows.
  expect(await words(page)).toContain("Shadowed words");
});

test("limit_contrast_is_a_number_not_an_eye", async ({ page }) => {
  await open(page, "outside-limits");
  // Grey on white, about 3.5 to 1: over the bar of 2, so read.
  expect(byKey(await tree(page), "faint").name).toBe("Faint but read");
});

test("limit_a_change_the_walk_is_not_told_of_shows_only_at_the_press", async ({ page }) => {
  await open(page, "outside-limits");
  const before = byKey(await tree(page), "ghost");
  expect(before.name).toBe("Press here");
  const seen = judged(before);
  // A style sheet on the document, outside the part read: no walk.
  await page.evaluate(() => window.__papLimitsHide!());
  await settled(page);
  await page.waitForTimeout(300);
  expect(byKey(await tree(page), "ghost").name).toBe("Press here");
  // The press is checked against the page as it is now: its words are gone.
  const r = await invoke(page, { node: before.id, action: V.press }, seen);
  expect(r.status).toBe("refused");
  expect(r.message).toBe("It changed, so I looked again.");
  expect(await log(page)).not.toContain("ghost clicked");
});

// ---- Text that is dropped though a person sees it

test("limit_text_on_a_gradient_is_dropped", async ({ page }) => {
  await open(page, "outside-limits");
  await tree(page);
  expect(await words(page)).not.toContain("Words on a gradient");
});

test("limit_a_floating_label_that_takes_no_pointer_is_dropped", async ({ page }) => {
  await open(page, "outside-limits");
  const field = byKey(await tree(page), "floating");
  // The label floats over the field, which lies between its words and their
  // ground: unsure, so its words don't count as shown, and the field keeps
  // its name for screen readers, marked.
  expect(field.name).toBe("Email");
  expect(field.description ?? "").toContain(MARKS.notShown);
});

test("limit_a_placeholder_names_a_field_as_not_shown", async ({ page }) => {
  await open(page, "outside-limits");
  const field = byKey(await tree(page), "placeholder");
  expect(field.name).toBe("Your city");
  expect(field.description ?? "").toContain(MARKS.notShown);
});

// ---- Other limits

test("limit_a_plain_element_with_a_closed_shadow_root_is_not_a_box", async ({ page }) => {
  await open(page, "outside-limits");
  const nodes = await tree(page);
  // Off the add-on, a closed root is found only on a custom element: this
  // one says nothing of the part it can't read (what is in it is still
  // never read).
  expect(byKey(nodes, "plainclosed").name ?? "").not.toBe(BOX.unreadable);
  expect(nodes.some((n) => n.name === BOX.unreadable)).toBe(false);
  expect(await words(page)).not.toContain("Closed words");
});

test("limit_a_label_inside_a_shadow_root_is_not_followed", async ({ page }) => {
  await open(page, "outside-limits");
  const icon = byKey(await tree(page), "shadowicon");
  expect(icon.name ?? "").not.toBe("Shadow label");
});

test("limit_a_persons_press_inside_shadow_dom_is_not_reported", async ({ page }) => {
  await open(page, "outside-limits");
  const nodes = await tree(page);
  const light = byKey(nodes, "lightpress").id;
  const inner = byKey(nodes, "shadowpress").id;
  await page.click('[data-pap-key="lightpress"]');
  await page.click('[data-pap-key="shadowpress"]');
  await settled(page);
  const pressed = (await frames(page)).flatMap((f) => (f.kind === "activated" ? [f.node] : []));
  expect(pressed).toContain(light);
  expect(pressed).not.toContain(inner);
});

test("limit_the_pages_click_handler_runs_after_the_check", async ({ page }) => {
  await open(page, "outside-limits");
  const save = byKey(await tree(page), "handler");
  const seen = judged(save);
  expect(seen.address.endsWith("/save")).toBe(true);
  // Judged as sending to /save, and still so at the check; the page's own
  // handler sends it elsewhere after it.
  const r = await invoke(page, { node: save.id, action: V.press }, seen);
  expect(r.status).toBe("done");
  expect((await log(page)).some((l) => l.startsWith("submitted ") && l.endsWith("/elsewhere"))).toBe(true);
});
