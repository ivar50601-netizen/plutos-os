// Plutos Browser's chrome as a PAP source (Task 45g): the chrome publishes its
// own tree on the app bridge, with stable keys on its controls, and a private
// window's chrome never does. The page in a tab is never here: the browser
// reads it from a script world of its own (desktop/apps/browser/src/inject.rs,
// tested in the rig: desktop/docker/cc-tests/t_browser_pap.sh). The host is
// src/lib/mock-appbridge.ts.
import { expect, test, type Page } from "@playwright/test";
import type { BrowserState } from "../src/gen/apps/BrowserState";
import type { TabView } from "../src/gen/apps/TabView";
import type { ActionDescriptorJson, PapPageFrame, PapPageNode, PapPageResult } from "@plutos/app/pap/types";
import { FIRST_APP_VERB } from "@plutos/app/pap/types";
import { appCalls, emitApp, mountApp } from "./harness";

const tab = (t: Partial<TabView> = {}): TabView => ({
  id: 1,
  title: "Example Domain",
  url: "https://example.com/",
  loading: false,
  security: "secure",
  can_back: true,
  can_forward: true,
  ...t,
});

const state = (s: Partial<BrowserState> = {}): BrowserState => ({
  tabs: [tab(), tab({ id: 2, title: "Second", url: "https://second.example/" })],
  front: 1,
  refused: false,
  ...s,
});

function frames(page: Page): Promise<PapPageFrame[]> {
  return page.evaluate(
    () => structuredClone(window.__mockApp!.calls.flatMap((c) => (c.call === "pap_frame" ? [c.args.frame] : []))) as PapPageFrame[],
  );
}

/** The keys in the last whole snapshot and the diffs after it. */
async function keys(page: Page): Promise<string[]> {
  const nodes = new Map<number, PapPageNode>();
  for (const f of await frames(page)) {
    if (f.kind === "snapshot") {
      if (f.seq === 1 || nodes.size === 0) nodes.clear();
      for (const n of f.nodes) nodes.set(n.id, { ...n });
    } else if (f.kind === "diff") {
      for (const u of f.upserts) nodes.set(u.id, { ...nodes.get(u.id), ...u });
      for (const id of f.removed) nodes.delete(id);
    }
  }
  return [...nodes.values()].flatMap((n) => (n.key ? [n.key] : [])).sort();
}

test("the chrome's controls reach the assistant by their keys", async ({ page }) => {
  await mountApp(page, "browser", { replies: { browser_ready: state(), pap_open: { on: true } } });
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "pap_open"));
  const open = (await appCalls(page)).find((c) => c.call === "pap_open");
  expect(open?.call === "pap_open" && /^[0-9a-f]{32}$/.test(open.args.token)).toBe(true);
  await emitApp(page, { event: "pap_observed", data: { on: true } });
  await expect
    .poll(() => keys(page))
    .toEqual(
      expect.arrayContaining([
        "browser.address",
        "browser.back",
        "browser.forward",
        "browser.new_tab",
        "browser.reload",
        "browser.tab.0",
        "browser.tab.1",
      ]),
    );
});

/** The node keyed `key` in the last whole snapshot and the diffs after it. */
async function keyed(page: Page, key: string): Promise<PapPageNode | undefined> {
  const nodes = new Map<number, PapPageNode>();
  for (const f of await frames(page)) {
    if (f.kind === "snapshot") {
      if (f.seq === 1 || nodes.size === 0) nodes.clear();
      for (const n of f.nodes) nodes.set(n.id, { ...n });
    } else if (f.kind === "diff") {
      for (const u of f.upserts) nodes.set(u.id, { ...nodes.get(u.id), ...u });
      for (const id of f.removed) nodes.delete(id);
    }
  }
  return [...nodes.values()].find((n) => n.key === key);
}

// Task 45h: the host marks each tab readable when its page's site is one the
// person allowed. A tab that isn't keeps its key, so it can be switched to,
// but its title (its words and its hover text) never reaches the assistant.
test("a tab on a site that isn't allowed has no title for the assistant", async ({ page }) => {
  const tabs = [
    tab({ title: "Allowed news", readable: true }),
    tab({ id: 2, title: "Private bank", url: "https://bank.example/", readable: false }),
  ];
  await mountApp(page, "browser", { replies: { browser_ready: state({ tabs }), pap_open: { on: true } } });
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "pap_open"));
  await emitApp(page, { event: "pap_observed", data: { on: true } });
  await expect.poll(async () => (await keyed(page, "browser.tab.1"))?.key).toBe("browser.tab.1");
  expect((await keyed(page, "browser.tab.0"))?.name).toBe("Allowed news");
  expect((await keyed(page, "browser.tab.1"))?.name ?? "").toBe("");
  expect(JSON.stringify(await frames(page))).not.toContain("Private bank");
  // The person still sees every title.
  await expect(page.getByRole("tab", { name: "Private bank" })).toBeVisible();
  // The site is allowed now: the next state names it.
  await emitApp(page, {
    event: "browser_state",
    data: state({ tabs: [tabs[0]!, { ...tabs[1]!, readable: true }] }),
  });
  await expect.poll(async () => (await keyed(page, "browser.tab.1"))?.name).toBe("Private bank");
});

test("a private window's chrome publishes no tree", async ({ page }) => {
  await mountApp(page, "browser", { replies: { browser_ready: state({ private: true }), pap_open: { on: true } } });
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "browser_ready"));
  await page.waitForTimeout(500);
  expect((await appCalls(page)).filter((c) => c.call.startsWith("pap_"))).toEqual([]);
});

// ---- The assistant's verbs (Task 45m) ---------------------------------------

async function descriptors(page: Page): Promise<Map<string, ActionDescriptorJson>> {
  const out = new Map<string, ActionDescriptorJson>();
  for (const f of await frames(page)) {
    const acts = f.kind === "snapshot" || f.kind === "diff" ? (f.actions ?? []) : [];
    for (const a of acts) out.set(a.id, a);
  }
  return out;
}

async function mountVerbs(page: Page, replies: Record<string, unknown> = {}) {
  await mountApp(page, "browser", { replies: { browser_ready: state(), pap_open: { on: true }, ...replies } });
  await page.waitForFunction(() => window.__mockApp!.calls.some((c) => c.call === "pap_open"));
  await emitApp(page, { event: "pap_observed", data: { on: true } });
  await expect.poll(async () => (await descriptors(page)).get("browser.open")?.index ?? 0).toBeGreaterThanOrEqual(FIRST_APP_VERB);
}

let nextRequest = 1;

async function call(page: Page, id: string, params: Record<string, string | number | boolean> = {}): Promise<PapPageResult> {
  const action = (await descriptors(page)).get(id)!.index;
  const requestId = nextRequest++;
  await emitApp(page, { event: "pap_invoke", data: { requestId, action, params, deadlineUnixMs: String(Date.now() + 20_000) } });
  let result: PapPageResult | undefined;
  await expect
    .poll(async () => {
      const r = (await appCalls(page)).find((c) => c.call === "pap_result" && c.args.result.requestId === requestId);
      result = r?.call === "pap_result" ? r.args.result : undefined;
      return result !== undefined;
    })
    .toBe(true);
  return result!;
}

test("the chrome's verbs say their risk and undo, and none reaches a password or a private window", async ({ page }) => {
  await mountVerbs(page);
  const d = await descriptors(page);
  const shape = (id: string) => {
    const x = d.get(id)!;
    return { risk: x.risk, undo: x.undo, params: x.params };
  };
  expect(shape("browser.open")).toEqual({
    risk: "change",
    undo: "app",
    params: [
      { name: "url", kind: "string" },
      { name: "new_tab", kind: "boolean" },
    ],
  });
  expect(shape("browser.download")).toEqual({ risk: "change", undo: "none", params: [{ name: "link", kind: "string" }] });
  expect(shape("browser.print")).toEqual({ risk: "send", undo: "none", params: [] });
  expect(shape("browser.open_in_firefox")).toEqual({ risk: "change", undo: "none", params: [] });
  expect(shape("browser.undo")).toEqual({ risk: "change", undo: "none", params: [{ name: "token", kind: "string" }] });
  const ids = [...d.keys()].filter((id) => id.startsWith("browser."));
  expect(ids.sort()).toEqual(["browser.download", "browser.open", "browser.open_in_firefox", "browser.print", "browser.undo"]);
});

test("browser.open asks the browser to open the address, and its token takes it back", async ({ page }) => {
  await mountVerbs(page, { browser_open: { token: '{"tab":3,"new":true}' }, browser_undo: null });
  const r = await call(page, "browser.open", { url: "https://news.example/today", new_tab: true });
  expect(r).toMatchObject({ status: "done", undoToken: '{"tab":3,"new":true}' });
  const sent = (await appCalls(page)).filter((c) => c.call === "browser_open");
  expect(sent).toEqual([{ call: "browser_open", args: { address: "https://news.example/today", new_tab: true } }]);
  expect(await call(page, "browser.undo", { token: '{"tab":3,"new":true}' })).toMatchObject({ status: "done" });
  expect((await appCalls(page)).filter((c) => c.call === "browser_undo")).toEqual([
    { call: "browser_undo", args: { token: '{"tab":3,"new":true}' } },
  ]);
});

test("the browser's refusal is the verb's", async ({ page }) => {
  const words = "I can open only a website's address: https, or a page on this computer.";
  await mountVerbs(page, { browser_open: { err: words } });
  expect(await call(page, "browser.open", { url: "file:///etc/hostname", new_tab: false })).toMatchObject({
    status: "refused",
    message: words,
  });
});

test("print and open in Firefox go through the menu's own items", async ({ page }) => {
  await mountVerbs(page, { browser_menu: null });
  expect(await call(page, "browser.print")).toMatchObject({ status: "done" });
  expect(await call(page, "browser.open_in_firefox")).toMatchObject({ status: "done" });
  expect((await appCalls(page)).filter((c) => c.call === "browser_menu")).toEqual([
    { call: "browser_menu", args: { item: "print" } },
    { call: "browser_menu", args: { item: "open_in_firefox" } },
  ]);
});
