// Command bar: Enter pressed before the results for what was typed have
// come waits for them, and never opens an older search's result (#418).
import { expect, test, type Page } from "@playwright/test";
import type { Call } from "../src/gen/Call";
import type { Event } from "../src/gen/Event";
import type { ResultGroup } from "../src/gen/ResultGroup";
import { calls, clearCalls, emit, mount } from "./harness";

const GROUPS: ResultGroup[] = [
  {
    kind: "apps",
    items: [
      { token: "t-app", title: "TestApp", detail: "Application", open_with: [], copyable: false, pinnable: true },
      { token: "t-edit", title: "Text Editor", detail: "Application", open_with: [], copyable: false, pinnable: false },
    ],
  },
];

function results(groups: ResultGroup[], queryId = 3): Event {
  return { event: "results", data: { query_id: queryId, groups } };
}

/** The calls of one kind, in order. */
async function named(page: Page, name: Call["call"]) {
  return (await calls(page)).filter((c) => c.call === name);
}

const field = (page: Page) => page.getByRole("combobox", { name: "Search" });

/** The bar as the host opens it: empty, then the results for what is typed. */
async function open(page: Page) {
  await mount(page, "cmdbar", [results([], 0)]);
  await expect(field(page)).toBeFocused();
  await field(page).fill("te");
  // Its search has gone out, so none comes later than the test expects.
  await expect.poll(() => named(page, "search_query")).toHaveLength(1);
  await emit(page, results(GROUPS));
  await expect(page.getByRole("option")).toHaveCount(2);
}

test("Enter right after typing waits for what was typed, and opens its top result", async ({ page }) => {
  await open(page);
  // The host answers the new search a moment later.
  await page.evaluate(() => {
    window.__mockBridge!.replies.search_query = { ok: true, delayMs: 300 };
  });
  await clearCalls(page);
  await field(page).fill("firefox");
  await page.keyboard.press("Enter");
  // The search goes out at once, and the old top result (TestApp) isn't opened.
  await expect.poll(() => named(page, "search_query")).toEqual([{ call: "search_query", args: { text: "firefox", mode: "all" } }]);
  const firefox: ResultGroup[] = [
    { kind: "apps", items: [{ token: "t-ff", title: "Firefox", detail: "Application", open_with: [], copyable: false, pinnable: true }] },
  ];
  await emit(page, results(firefox, 4));
  await expect.poll(() => named(page, "search_open")).toEqual([{ call: "search_open", args: { token: "t-ff" } }]);
  await page.waitForTimeout(200);
  expect(await named(page, "search_open")).toHaveLength(1);
});

test("typing on after Enter, before the results come, opens nothing", async ({ page }) => {
  await open(page);
  await page.evaluate(() => {
    window.__mockBridge!.replies.search_query = { ok: true, delayMs: 300 };
  });
  await clearCalls(page);
  await field(page).fill("fire");
  await page.keyboard.press("Enter");
  await page.keyboard.type("fox");
  await page.waitForTimeout(700);
  expect(await named(page, "search_open")).toEqual([]);
});
