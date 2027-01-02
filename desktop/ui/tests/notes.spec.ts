// The Notes app page (Task 6): list with pinned first, an editor that sends
// drafts (at most every 300 ms), checklist boxes the host toggles, Summarise
// with its where-tag, and a 10 second Undo for Delete. The page works nothing
// out and keeps nothing: every answer comes from the host, here
// src/lib/mock-appbridge.ts (the real one is Rust, tested in the app host and
// in the rig, docker/app-tests/t_notes.sh).
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp, type MockNote } from "./harness";

const SHOP = "00000000-0000-4000-8000-000000000001";
const TRIP = "00000000-0000-4000-8000-000000000002";
const HTML = "00000000-0000-4000-8000-000000000003";
// 2026-12-04 10:30 UTC, in seconds.
const T0 = 1_796_380_200;

const NOTES: MockNote[] = [
  { id: SHOP, body: "Shopping list\n- [ ] Milk\n- [x] Eggs\n- [ ] Bread", pinned: true, updated: T0 },
  { id: TRIP, body: "Trip plan\nBook the train to Coimbatore", pinned: false, updated: T0 - 3600 },
  { id: HTML, body: "<img src=http://x/y>\n<b>not bold</b>", pinned: false, updated: T0 - 7200 },
];

const note = (page: Page) => page.getByRole("textbox", { name: "Note" });
const footer = (page: Page) => page.getByRole("status", { name: "Save state" });
const open = (page: Page, title: string) => page.getByRole("button", { name: new RegExp(`^${title}`) }).click();
const actions = (page: Page) => page.getByRole("button", { name: "Note actions" });
/** Presses `name` in the note's menu. */
async function act(page: Page, name: string) {
  await actions(page).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
}
/** What the note's menu offers now. */
async function offered(page: Page): Promise<string[]> {
  await actions(page).click();
  const names = await page.getByRole("menu", { name: "Note actions" }).getByRole("menuitem").allTextContents();
  await page.keyboard.press("Escape");
  return names;
}

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

test("typing sends drafts at most every 300 ms", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Trip plan");
  await expect(note(page)).toHaveValue(/^Trip plan/);
  await note(page).press("Control+End");
  const text = " and then a long walk by the river";
  const started = Date.now();
  await page.keyboard.type(text, { delay: 25 });
  const elapsed = Date.now() - started;
  await page.waitForTimeout(700);
  const drafts = (await appCalls(page)).filter((c) => c.call === "notes_draft");
  // 35 keys went in over about a second; the page sends one at once, then at
  // most one per 300 ms with everything typed so far.
  expect(drafts.length).toBeGreaterThanOrEqual(2);
  expect(drafts.length).toBeLessThanOrEqual(Math.floor(elapsed / 300) + 2);
  const last = drafts.at(-1);
  expect(last).toEqual({
    call: "notes_draft",
    args: { id: TRIP, body: `Trip plan\nBook the train to Coimbatore${text}` },
  });
});

test("footer says saved only after commit", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Trip plan");
  // What the file holds is saved: its time is shown.
  await expect(footer(page)).toHaveText(/^Saved on this device · \d\d:\d\d$/);
  await note(page).press("Control+End");
  await page.keyboard.type("!");
  await expect(footer(page)).toHaveText("Not saved yet");
  // Time passes and drafts go out, but nothing says it was committed.
  await page.waitForTimeout(800);
  await expect(footer(page)).toHaveText("Not saved yet");
  await emitApp(page, { event: "saved", data: { id: TRIP, at: T0 } });
  await expect(footer(page)).toHaveText(/^Saved on this device · \d\d:\d\d$/);
  // A commit of another note says nothing about this one.
  await page.keyboard.type("?");
  await expect(footer(page)).toHaveText("Not saved yet");
  await emitApp(page, { event: "saved", data: { id: SHOP, at: T0 } });
  await expect(footer(page)).toHaveText("Not saved yet");
});

test("leaving the field commits at once", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Trip plan");
  await note(page).press("Control+End");
  await page.keyboard.type("!");
  await act(page, "Pin note");
  const saves = (await appCalls(page)).filter((c) => c.call === "notes_save");
  expect(saves.at(-1)).toEqual({
    call: "notes_save",
    args: { id: TRIP, body: "Trip plan\nBook the train to Coimbatore!", pinned: true },
  });
  await expect(footer(page)).toHaveText(/^Saved on this device/);
  expect(await offered(page)).toEqual(["Unpin note", "Summarise", "Delete note"]);
});

test("checkbox click sends notes_toggle_item", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Shopping list");
  const milk = page.getByRole("checkbox", { name: "Milk" });
  const eggs = page.getByRole("checkbox", { name: "Eggs" });
  await expect(milk).not.toBeChecked();
  await expect(eggs).toBeChecked();
  await milk.click();
  const toggles = (await appCalls(page)).filter((c) => c.call === "notes_toggle_item");
  // The line is the one in the note (0 is "Shopping list").
  expect(toggles).toEqual([{ call: "notes_toggle_item", args: { id: SHOP, line: 1 } }]);
  await expect(milk).toBeChecked();
  await eggs.click();
  await expect(eggs).not.toBeChecked();
  // The note's own text has the change.
  await act(page, "Edit text");
  await expect(note(page)).toHaveValue("Shopping list\n- [x] Milk\n- [ ] Eggs\n- [ ] Bread");
});

test("a note with ticks is shown as drawn, and Edit text opens its text", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Shopping list");
  const sheet = page.getByRole("region", { name: "Note" });
  // The first line is a heading, then the ticks; no "- [ ]" is shown.
  await expect(sheet.getByRole("heading", { name: "Shopping list" })).toBeVisible();
  await expect(sheet).not.toContainText("[ ]");
  await expect(note(page)).toHaveCount(0);
  // Edit text: the note's own text, with the person in it; Done goes back.
  await act(page, "Edit text");
  await expect(note(page)).toBeFocused();
  await expect(note(page)).toHaveValue("Shopping list\n- [ ] Milk\n- [x] Eggs\n- [ ] Bread");
  await note(page).press("Control+End");
  await page.keyboard.type("\n- [ ] Butter");
  await page.getByRole("button", { name: "Done" }).click();
  await expect(actions(page)).toBeFocused();
  await expect(page.getByRole("checkbox", { name: "Butter" })).not.toBeChecked();
  const saves = (await appCalls(page)).filter((c) => c.call === "notes_save");
  expect(saves.at(-1)?.args).toMatchObject({ id: SHOP, body: "Shopping list\n- [ ] Milk\n- [x] Eggs\n- [ ] Bread\n- [ ] Butter" });
  // A note without ticks is its text, as before, with no Edit text in its menu.
  await open(page, "Trip plan");
  await expect(note(page)).toHaveValue(/^Trip plan/);
  expect(await offered(page)).not.toContain("Edit text");
  expect(await serious(page)).toEqual([]);
});

test("summary shows where tag", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Shopping list");
  // Nothing is sent until the person presses Summarise.
  await page.waitForTimeout(300);
  expect((await appCalls(page)).filter((c) => c.call === "notes_summarise")).toEqual([]);
  await act(page, "Summarise");
  const summary = page.getByRole("region", { name: "Summary" });
  await expect(summary).toContainText("Milk, eggs and bread.");
  await expect(summary.getByText("on this device")).toBeVisible();
  expect((await appCalls(page)).filter((c) => c.call === "notes_summarise")).toEqual([
    { call: "notes_summarise", args: { id: SHOP } },
  ]);
  await page.evaluate(() => {
    window.__mockApp!.summary = { kind: "done", message: "Pretend cloud words.", place: "cloud" };
  });
  await act(page, "Summarise");
  await expect(summary).toContainText("Pretend cloud words.");
  await expect(summary.getByText("Sent to the cloud")).toBeVisible();
  // Another note starts without a summary of the last.
  await open(page, "Trip plan");
  await expect(page.getByRole("region", { name: "Summary" })).toHaveCount(0);
});

test("needs approval reply shows the stopped message and sends decline", async ({ page }) => {
  const stopped = "Plutos wanted to do something instead of summarising, so I stopped. Nothing was changed.";
  await mountApp(page, "notes", { notes: NOTES });
  await page.evaluate((message) => {
    window.__mockApp!.summary = { kind: "stopped", message };
  }, stopped);
  await open(page, "Shopping list");
  await act(page, "Summarise");
  await expect(page.getByRole("region", { name: "Summary" })).toContainText(stopped);
  // The decline of the approval is the host's, to agentd (tested in the app
  // host and the rig); the page never approves or declines anything itself,
  // and shows no approval card.
  const calls = await appCalls(page);
  expect(calls.filter((c) => c.call.startsWith("agent_"))).toEqual([]);
  await expect(page.getByRole("button", { name: /go ahead|approve/i })).toHaveCount(0);
  await page.evaluate(() => {
    window.__mockApp!.summary = { kind: "down", message: "Plutos's assistant isn't running." };
  });
  await act(page, "Summarise");
  await expect(page.getByRole("region", { name: "Summary" })).toContainText("Plutos's assistant isn't running.");
});

test("markup in a note stays text", async ({ page }) => {
  const requests: string[] = [];
  page.on("request", (r) => requests.push(r.url()));
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "<img src=http://x/y>");
  await expect(note(page)).toHaveValue("<img src=http://x/y>\n<b>not bold</b>");
  // In the list it is text too.
  await expect(page.getByRole("button", { name: /^<img src=http:\/\/x\/y>/ })).toBeVisible();
  expect(await page.locator("img[src*='x/y'], b").count()).toBe(0);
  await page.waitForTimeout(300);
  expect(requests.filter((u) => u.includes("x/y"))).toEqual([]);
  // A summary is text as well.
  await page.evaluate(() => {
    window.__mockApp!.summary = { kind: "done", message: "<img src=http://x/z> done", place: null };
  });
  await act(page, "Summarise");
  await expect(page.getByRole("region", { name: "Summary" })).toContainText("<img src=http://x/z> done");
  expect(await page.locator("img[src*='x/']").count()).toBe(0);
  expect(requests.filter((u) => u.includes("x/z"))).toEqual([]);
});

test("delete offers undo for 10 seconds", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await page.clock.install();
  await open(page, "Trip plan");
  await act(page, "Delete note");
  const toast = page.getByRole("status", { name: "Deleted" });
  await expect(toast).toContainText("Note deleted");
  await expect(page.getByRole("button", { name: /^Trip plan/ })).toHaveCount(0);
  expect((await appCalls(page)).filter((c) => c.call === "notes_delete")).toEqual([
    { call: "notes_delete", args: { id: TRIP } },
  ]);
  // Still there after 9 seconds ...
  await page.clock.fastForward(9_000);
  await expect(toast.getByRole("button", { name: "Undo" })).toBeVisible();
  await page.clock.fastForward(1_500);
  await expect(page.getByRole("status", { name: "Deleted" })).toHaveCount(0);
  // ... and an Undo in time brings the note back.
  await open(page, "Shopping list");
  await act(page, "Delete note");
  await page.getByRole("button", { name: "Undo" }).click();
  expect((await appCalls(page)).filter((c) => c.call === "notes_restore")).toEqual([
    { call: "notes_restore", args: { id: SHOP } },
  ]);
  await expect(page.getByRole("button", { name: /^Shopping list/ })).toBeVisible();
});

test("search filters the list by title, pinned stay first", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  const names = async () =>
    page
      .getByRole("list", { name: "Notes" })
      .getByRole("button")
      .evaluateAll((els) => els.map((e) => e.getAttribute("data-title")));
  expect(await names()).toEqual(["Shopping list", "Trip plan", "<img src=http://x/y>"]);
  await page.getByRole("searchbox", { name: "Search notes" }).fill("TRIP");
  expect(await names()).toEqual(["Trip plan"]);
  await page.getByRole("searchbox", { name: "Search notes" }).fill("zzz");
  await expect(page.getByText("No notes match.")).toBeVisible();
});

test("a recovery says what it kept and shows the earlier text read-only", async ({ page }) => {
  const notes = [{ ...NOTES[1]!, body: "Trip plan\nthe text typed before the crash", backup: "Trip plan\nBook the train" }, NOTES[0]!];
  await mountApp(page, "notes", {
    notes,
    recovered: [{ id: TRIP, earlier_title: "Trip plan", has_backup: true }],
  });
  await expect(page.getByRole("status", { name: "Recovery" })).toHaveText(
    "I kept your unsaved text. The earlier version is in Trip plan (before recovery).",
  );
  const backup = page.getByRole("button", { name: "Trip plan (before recovery)" });
  await backup.click();
  const text = page.getByRole("textbox", { name: "Earlier version, read only" });
  await expect(text).toHaveValue("Trip plan\nBook the train");
  await expect(text).toHaveAttribute("readonly", "");
  // Nothing typed there is sent.
  await text.press("End");
  await page.keyboard.type("x");
  await page.waitForTimeout(400);
  expect((await appCalls(page)).filter((c) => c.call === "notes_draft")).toEqual([]);
});

test("a new note opens empty and focused", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await page.getByRole("button", { name: "New note" }).click();
  await expect(note(page)).toBeFocused();
  await expect(note(page)).toHaveValue("");
  expect((await appCalls(page)).filter((c) => c.call === "notes_new")).toHaveLength(1);
  await page.keyboard.type("Fresh");
  await expect(page.getByRole("button", { name: /^Fresh/ })).toBeVisible();
});

test("Notes is a white window: the chosen note on the chosen fill, dates quiet, ticks blue", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Shopping list");
  await expect(page.getByRole("checkbox", { name: "Milk" })).toBeVisible();
  const look = await page.evaluate(() => {
    const css = (sel: string) => getComputedStyle(document.querySelector(sel)!);
    return {
      frame: css(".app-frame").backgroundColor,
      rail: css(".rail").width,
      chosen: css('.row[aria-current="true"]').backgroundColor,
      // On the chosen fill the date is ink (--quiet there is 4.46:1).
      chosenDate: css('.row[aria-current="true"] .row-meta').color,
      date: css('.row:not([aria-current="true"]) .row-meta').color,
      title: [css(".sheet-title").fontSize, css(".sheet-title").fontWeight],
      noteText: css(".sheet").color,
      tick: [css(".tick.done .box").backgroundColor, css(".tick.done .box").borderRadius, css(".tick:not(.done) .box").borderTopColor],
      done: [css(".tick.done").color, css(".tick.done > span[dir]").textDecorationLine],
      open: css(".tick:not(.done) > span[dir]").textDecorationLine,
      newNote: [css(".primary").backgroundColor, css(".primary").color],
    };
  });
  expect(look).toEqual({
    frame: "rgb(255, 255, 255)",
    rail: "220px",
    chosen: "rgb(231, 238, 252)",
    chosenDate: "rgb(18, 21, 28)",
    date: "rgb(102, 109, 124)",
    title: ["17px", "600"],
    noteText: "rgb(18, 21, 28)",
    tick: ["rgb(31, 79, 196)", "5px", "rgb(102, 109, 124)"],
    done: ["rgb(102, 109, 124)", "line-through"],
    open: "none",
    newNote: ["rgb(31, 79, 196)", "rgb(255, 255, 255)"],
  });
});

test("the note's menu works by the keyboard, and gives the button back", async ({ page }) => {
  await mountApp(page, "notes", { notes: NOTES });
  await open(page, "Shopping list");
  await actions(page).press("Enter");
  const item = (name: string) => page.getByRole("menuitem", { name, exact: true });
  await expect(item("Edit text")).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(item("Unpin note")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(actions(page)).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  expect((await appCalls(page)).filter((c) => c.call === "notes_save").at(-1)?.args).toMatchObject({ id: SHOP, pinned: false });
  await expect(actions(page)).toBeFocused();
});

test.describe("on the day of the drawing", () => {
  test.use({ timezoneId: "UTC" });
  test("notes golden", async ({ page }) => {
    await page.clock.setFixedTime((T0 + 600) * 1000);
    const DAY = 86_400;
    await mountApp(page, "notes", { notes: NOTES.map((n, i) => ({ ...n, updated: T0 - [0, DAY, 4 * DAY][i]! })) });
    await expect(page.locator(".row [data-time]")).toHaveText(["10:30", "Yesterday", "Monday"]);
    await open(page, "Shopping list");
    await expect(page.getByRole("checkbox", { name: "Milk" })).toBeVisible();
    await act(page, "Summarise");
    await expect(page.getByRole("region", { name: "Summary" })).toContainText("Milk, eggs and bread.");
    // Off every button, so none is drawn hovered.
    await page.mouse.move(0, 0);
    await expect(page).toHaveScreenshot("notes.png");
    expect(await serious(page)).toEqual([]);
  });
});

test("a list that can't be read says so, and Try again shows the notes", async ({ page }) => {
  const asked = async () => (await appCalls(page)).filter((c) => c.call === "notes_list").length;
  await mountApp(page, "notes", { notes: NOTES, replies: { notes_list: { err: "The notes folder can't be read." } } });
  await expect(page.getByRole("alert")).toContainText("The notes folder can't be read.");
  await expect(page.getByRole("alert")).toContainText("Your notes can't be shown right now");
  // Mark this alert: a second failure must be a new one, so it is announced again.
  await page.getByRole("alert").evaluate((el) => el.setAttribute("data-first", "1"));
  const retry = page.locator(".list-failed button");
  await retry.focus();
  await page.keyboard.press("Enter");
  await expect.poll(asked).toBe(2);
  await expect(page.locator("[data-first]")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(1);
  await expect(page.getByRole("alert")).toContainText("The notes folder can't be read.");
  await expect(retry).toBeFocused();
  await expect(retry).not.toHaveAttribute("aria-disabled", "true");
  // The third time the host can read them, but slowly: the button is busy, and a second press asks nothing.
  await page.evaluate(() => {
    delete window.__mockApp!.replies["notes_list"];
    window.__mockApp!.delays["notes_list"] = 1500;
  });
  await page.keyboard.press("Enter");
  await expect(retry).toHaveAttribute("aria-disabled", "true");
  await expect(retry).toHaveText("Trying again…");
  await page.keyboard.press("Enter");
  await retry.click({ force: true });
  await expect(page.getByRole("button", { name: "New note" })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(await asked()).toBe(3);
});
