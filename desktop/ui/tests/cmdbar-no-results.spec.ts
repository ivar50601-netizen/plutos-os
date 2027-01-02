// Command bar: an empty search is announced as "No results." by a status
// region that is always on the page (#348).
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import type { ResultGroup } from "../src/gen/ResultGroup";
import type { MockReply } from "../src/lib/mock-bridge";
import { calls, emit, mount } from "./harness";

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

const field = (page: Page) => page.getByRole("combobox", { name: "Search" });

const found = (page: Page) => page.locator('[role="status"].found');
const modeButton = (page: Page, name: string) => page.getByRole("group", { name: "Modes" }).getByRole("button", { name });

/** Waits until the bar has asked the host about `text`. */
async function asked(page: Page, text: string) {
  await expect
    .poll(async () => (await calls(page)).some((c) => c.call === "search_query" && (c.args as { text: string }).text === text))
    .toBe(true);
}

test("an empty search is announced as No results, and the announcement goes with results", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  // The region is on the page before anything is typed, so a screen reader
  // hears what is put in it later.
  const found = page.locator('[role="status"].found');
  await expect(found).toHaveCount(1);
  await expect(found).toHaveText("");
  await field(page).fill("zzz");
  await asked(page, "zzz");
  await emit(page, results([]));
  await expect(found).toHaveText("No results.");
  await field(page).fill("te");
  await emit(page, results(GROUPS, 4));
  await expect(page.getByRole("option")).toHaveCount(2);
  await expect(found).toHaveText("");
});

test("No results is said only once the host has answered what is typed", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  await field(page).fill("te");
  await asked(page, "te");
  // Asked, not answered: a screen reader hears nothing yet.
  await page.waitForTimeout(400);
  await expect(found(page)).toHaveText("");
  await emit(page, results([]));
  await expect(found(page)).toHaveText("No results.");
  // Typing on is a new question: nothing is said until it is answered.
  await field(page).fill("tex");
  await expect(found(page)).toHaveText("");
  await asked(page, "tex");
  await page.waitForTimeout(200);
  await expect(found(page)).toHaveText("");
  await emit(page, results([], 4));
  await expect(found(page)).toHaveText("No results.");
});

test("No results is not said again for what was typed before the bar closed", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  await field(page).fill("zz");
  await asked(page, "zz");
  await emit(page, results([]));
  await expect(found(page)).toHaveText("No results.");
  await emit(page, results([], 0));
  await expect(field(page)).toHaveValue("");
  await field(page).fill("zz");
  await expect(found(page)).toHaveText("");
});

for (const [mode, list] of [
  ["Clipboard", "clip_list"],
  ["Snippets", "snippet_list"],
  ["Windows", "windows_list"],
] as const) {
  test(`${mode} mode says No results only once its search is answered`, async ({ page }) => {
    // A new list each time, as the host's replies are.
    const empty = () => (mode === "Windows" ? { windows: [], place: false } : { items: [] });
    const replies: Record<string, MockReply> = { [list]: { ok: empty() }, search_query: { ok: empty(), delayMs: 1500 } };
    await mount(page, "cmdbar", [results([], 0)], { replies });
    await modeButton(page, mode).click();
    await expect(modeButton(page, mode)).toHaveAttribute("aria-pressed", "true");
    await field(page).fill("zzz");
    await asked(page, "zzz");
    await expect(found(page)).toHaveText("");
    await expect(found(page)).toHaveText("No results.", { timeout: 5000 });
  });
}
