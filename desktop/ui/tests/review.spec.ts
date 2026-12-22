// Agent mode's Review card in the home: the list of a job's changes, Undo on one, Undo all and
// Accept all, the states, the panel for one change, and a card that comes back after a
// restart. The page is real; the host's answers are canned.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { HomeJob } from "../src/gen/HomeJob";
import type { HomeReview } from "../src/gen/HomeReview";
import type { HomeReviewLine } from "../src/gen/HomeReviewLine";
import { calls, clearCalls, emit, mount } from "./harness";

const J = "11111111-1111-4111-8111-111111111111";
const RUN = "44444444-4444-4444-8444-444444444444";
const id = (n: number) => `0000000${n}-0000-4000-8000-000000000000`;
const KEEP = Math.floor(new Date(2027, 0, 12).getTime() / 1000);

const line = (n: number, over: Partial<HomeReviewLine>): HomeReviewLine => ({
  id: id(n),
  what: "moved",
  label: "file",
  app: "Files",
  state: "kept",
  summary_line: "Moved",
  from_dir: "Downloads",
  to_dir: "Documents/Physics",
  size_kb: null,
  preview: null,
  ...over,
});

const LINES: HomeReviewLine[] = [
  line(1, { what: "created", label: "Physics", summary_line: "New folder", from_dir: null, to_dir: "Documents" }),
  line(2, { label: "lab-3-data.pdf", size_kb: 340 }),
  line(3, { label: "pendulum.png", size_kb: 1200 }),
  line(4, { what: "trashed", label: "old-notes.txt", summary_line: "Moved to the undo area", from_dir: "Downloads", to_dir: null, size_kb: 2, preview: "Week 1\nSwing it 10 times\nWrite the mean" }),
  line(5, { what: "created", label: "Lab 3 summary.txt", summary_line: "New file", from_dir: null, to_dir: "Documents/Physics", size_kb: 1, preview: "Lab 3\nMean period 1.41 s" }),
];

const review = (over: Partial<HomeReview> = {}): HomeReview => ({
  run: RUN,
  job: J,
  label: "Downloads tidy-up",
  state: "open",
  lines: LINES,
  damaged: false,
  keep_until_unix: null,
  ask: null,
  notice: "",
  ...over,
});

const THREAD = {
  v: 1,
  items: [
    { id: "a1", at: 1, kind: "assistant", text: "Done. I tidied your Downloads." },
    { id: `review-${RUN}`, at: 2, kind: "review", run: RUN, job: J, name: "Downloads tidy-up", rev: 0 },
  ],
};

const JOB: HomeJob = {
  id: J,
  name: "Downloads tidy-up",
  what: "Tidy Downloads",
  schedule: { kind: "daily", at: "08:00" },
  looks_at: ["files"],
  does: "",
  asks_first: [],
  never: [],
  builtin: null,
  state: "idle",
  step: null,
  of: null,
  status: "",
  last_run_unix: null,
  next_run_unix: null,
};

const ASSISTANT = {
  event: "home_assistant" as const,
  data: { mode: "cloud" as const, name: "Plutos", provider: "Gemini", person: "Asha", cloud_configured: true, online: true },
};

const reply = (page: Page, name: string, ok: unknown) =>
  page.evaluate(([n, v]) => {
    window.__mockBridge!.replies[n as "review_open"] = { ok: v };
  }, [name, ok] as const);

async function open(page: Page, r: HomeReview = review()) {
  await page.clock.setFixedTime(new Date(2026, 11, 13, 18, 12));
  await mount(page, "home", [ASSISTANT, { event: "home_jobs", data: { jobs: [] } }], {
    replies: {
      home_thread_load: { ok: { json: JSON.stringify(THREAD), damaged: false } },
      review_open: { ok: r },
    },
  });
  await expect(page.getByRole("region", { name: "Changes from Downloads tidy-up" })).toBeVisible();
}

const card = (page: Page) => page.getByRole("region", { name: "Changes from Downloads tidy-up" });

test("a saved review comes back after a restart and lists every change", async ({ page }) => {
  await open(page);
  expect((await calls(page)).filter((c) => c.call === "review_open")).toContainEqual({ call: "review_open", args: { run: RUN } });
  await expect(card(page).getByRole("heading", { name: "5 changes to check" })).toBeVisible();
  const rows = card(page).getByRole("list", { name: "Changes" }).getByRole("listitem");
  await expect(rows).toHaveCount(5);
  await expect(rows.nth(0)).toContainText("Created Physics in Documents");
  await expect(rows.nth(1)).toContainText("Moved lab-3-data.pdf to Documents › Physics");
  await expect(rows.nth(1)).toContainText("From Downloads");
  await expect(rows.nth(3)).toContainText("Moved old-notes.txt to the undo area");
  await expect(card(page).getByRole("button", { name: "Accept all" })).toBeVisible();
  await expect(card(page).getByRole("button", { name: "Undo all" })).toBeVisible();
  await expect(page).toHaveScreenshot("review-open.png");
});

test("Undo on one line puts back that change and the card stays open", async ({ page }) => {
  await open(page);
  clearCalls(page);
  await reply(
    page,
    "review_undo",
    review({ lines: LINES.map((l) => (l.id === id(2) ? { ...l, state: "undone", summary_line: "Put back" } : l)), notice: "Put back 1 change." }),
  );
  await card(page).getByRole("button", { name: "Undo lab-3-data.pdf" }).click();
  await expect(card(page).getByText("Put back 1 change.")).toBeVisible();
  expect(await calls(page)).toContainEqual({ call: "review_undo", args: { run: RUN, line: id(2), confirm: false, choice: null } });
  const row = card(page).getByRole("listitem").nth(1);
  await expect(row).toContainText("Put back");
  await expect(row.getByRole("button", { name: /Undo/ })).toHaveCount(0);
  await expect(card(page).getByRole("heading", { name: "5 changes to check" })).toBeVisible();
  await expect(page).toHaveScreenshot("review-one-undone.png");
});

test("Undo all asks with the count, then puts everything back", async ({ page }) => {
  await open(page);
  clearCalls(page);
  await card(page).getByRole("button", { name: "Undo all" }).click();
  await expect(card(page).getByText(/Put back all 5 changes\?/)).toBeVisible();
  expect((await calls(page)).filter((c) => c.call === "review_undo")).toEqual([]);
  await card(page).getByRole("button", { name: "Keep them" }).click();
  await expect(card(page).getByRole("button", { name: "Accept all" })).toBeVisible();
  await reply(
    page,
    "review_undo",
    review({ state: "all_undone", lines: LINES.map((l) => ({ ...l, state: "undone" as const, summary_line: "Put back" })) }),
  );
  await card(page).getByRole("button", { name: "Undo all" }).click();
  await card(page).getByRole("button", { name: "Yes, put them back" }).click();
  await expect(card(page).getByRole("heading", { name: "5 changes put back" })).toBeVisible();
  await expect(card(page).getByText("Everything was put back.")).toBeVisible();
  expect(await calls(page)).toContainEqual({ call: "review_undo", args: { run: RUN, line: null, confirm: false, choice: null } });
});

test("Accept all closes the card and says how long Undo still works", async ({ page }) => {
  await open(page);
  clearCalls(page);
  await reply(page, "review_accept", review({ state: "accepted", keep_until_unix: KEEP }));
  await card(page).getByRole("button", { name: "Accept all" }).click();
  await expect(card(page).getByRole("heading", { name: "5 changes accepted" })).toBeVisible();
  await expect(card(page).getByText(/Accepted\. Undo still works until (12 January 2027|January 12, 2027)\./)).toBeVisible();
  await expect(card(page).getByRole("button", { name: "Accept all" })).toHaveCount(0);
  await expect(card(page).getByRole("button", { name: "Undo pendulum.png" })).toBeVisible(); // still undoable
  expect(await calls(page)).toContainEqual({ call: "review_accept", args: { run: RUN } });
  await expect(page).toHaveScreenshot("review-accepted.png");
});

test("a change asks first when undoing it also puts back later ones", async ({ page }) => {
  await open(page);
  clearCalls(page);
  await reply(page, "review_undo", review({ ask: { line: id(1), also: 2 } }));
  await card(page).getByRole("button", { name: "Undo Physics" }).click();
  await expect(card(page).getByText(/This also puts back 2 later changes/)).toBeVisible();
  await reply(page, "review_undo", review({ notice: "Put back 3 changes." }));
  await card(page).getByRole("button", { name: "Put them back too" }).click();
  expect((await calls(page)).filter((c) => c.call === "review_undo").at(-1)).toEqual({
    call: "review_undo",
    args: { run: RUN, line: id(1), confirm: true, choice: null },
  });
});

test("a file the person changed shows both choices, and the choice is sent", async ({ page }) => {
  const conflict = LINES.map((l) => (l.id === id(5) ? { ...l, state: "conflict" as const, summary_line: "You changed this after I did." } : l));
  await open(page, review({ lines: conflict }));
  const row = card(page).getByRole("listitem").nth(4);
  await expect(row).toContainText("You changed this after I did.");
  clearCalls(page);
  await reply(page, "review_undo", review({ lines: conflict.map((l) => (l.id === id(5) ? { ...l, state: "kept" as const } : l)) }));
  await row.getByRole("button", { name: /Keep mine/ }).click();
  expect(await calls(page)).toContainEqual({ call: "review_undo", args: { run: RUN, line: id(5), confirm: false, choice: "keep_mine" } });
  await expect(row.getByRole("button", { name: /Put the original back/ })).toHaveCount(0);
});

test("a change that could not be put back says why and offers another try", async ({ page }) => {
  const failed = LINES.map((l) => (l.id === id(3) ? { ...l, state: "failed_to_undo" as const, summary_line: "It's open in another app." } : l));
  await open(page, review({ lines: failed }));
  const row = card(page).getByRole("listitem").nth(2);
  await expect(row).toContainText("It's open in another app.");
  await expect(row.getByRole("button", { name: "Try to undo pendulum.png" })).toBeVisible();
});

test("Open shows a moved file as before and after, with Undo this and Keep, next", async ({ page }) => {
  await open(page);
  await card(page).getByRole("button", { name: "Open lab-3-data.pdf" }).click();
  const panel = page.getByRole("region", { name: /Change 2 of 5: lab-3-data.pdf/ });
  await expect(panel).toBeVisible();
  await expect(panel.getByLabel("Taken out")).toContainText("Downloads › lab-3-data.pdf");
  await expect(panel.getByLabel("Added")).toContainText("Documents › Physics › lab-3-data.pdf");
  await expect(panel.getByText("Change 2 of 5")).toBeVisible();
  await expect(page).toHaveScreenshot("review-diff-moved.png");
  clearCalls(page);
  await reply(page, "review_undo", review({ lines: LINES.map((l) => (l.id === id(2) ? { ...l, state: "undone" as const } : l)) }));
  await panel.getByRole("button", { name: "Undo this" }).click();
  expect(await calls(page)).toContainEqual({ call: "review_undo", args: { run: RUN, line: id(2), confirm: false, choice: null } });
  await page.getByRole("button", { name: "Keep, next" }).click();
  await expect(page.getByRole("region", { name: /Change 3 of 5: pendulum.png/ })).toBeVisible();
  await page.getByRole("button", { name: "‹ Review" }).click();
  await expect(card(page)).toBeVisible();
  await expect(page.getByRole("button", { name: "Open pendulum.png" })).toBeFocused();
});

test("a trashed file shows its name, size and a preview with the date it can be put back until", async ({ page }) => {
  await open(page, review({ keep_until_unix: KEEP }));
  await card(page).getByRole("button", { name: "Open old-notes.txt" }).click();
  const panel = page.getByRole("region", { name: /old-notes.txt/ });
  await expect(panel.getByText("2 KB")).toBeVisible();
  await expect(panel.getByLabel("Taken out")).toContainText("Swing it 10 times");
  await expect(panel.getByText(/Moved to the undo area\. Back in 30 days: (12 January 2027|January 12, 2027)/)).toBeVisible();
});

test("a created file shows where it is and what it starts with", async ({ page }) => {
  await open(page);
  await card(page).getByRole("button", { name: "Open Lab 3 summary.txt" }).click();
  const panel = page.getByRole("region", { name: /Lab 3 summary.txt/ });
  await expect(panel.getByText("Documents › Physics")).toBeVisible();
  await expect(panel.getByLabel("Added")).toContainText("Mean period 1.41 s");
});

test("the run's own events make the card and refresh it as it grows", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 11, 13, 18, 12));
  await mount(page, "home", [ASSISTANT, { event: "home_jobs", data: { jobs: [JOB] } }], {
    replies: { home_thread_load: { ok: { json: JSON.stringify({ v: 1, items: [] }), damaged: false } }, review_open: { ok: review({ lines: LINES.slice(0, 1) }) } },
  });
  await emit(page, { event: "home_job_event", data: { id: J, run: RUN, kind: "review", text: "1 change", lines: [], step: null, of: null, approval: null } });
  await expect(card(page).getByRole("heading", { name: "1 change to check" })).toBeVisible();
  await reply(page, "review_open", review());
  await emit(page, { event: "home_job_event", data: { id: J, run: RUN, kind: "review", text: "5 changes", lines: [], step: null, of: null, approval: null } });
  await expect(card(page).getByRole("heading", { name: "5 changes to check" })).toBeVisible();
  await expect(page.getByRole("region", { name: /Changes from/ })).toHaveCount(1);
});

test("a review the host can't read says so and can be tried again", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 11, 13, 18, 12));
  await mount(page, "home", [ASSISTANT, { event: "home_jobs", data: { jobs: [] } }], {
    replies: { home_thread_load: { ok: { json: JSON.stringify(THREAD), damaged: false } }, review_open: { err: "Plutos's assistant isn't running." } },
  });
  await expect(card(page).getByText("Plutos's assistant isn't running.")).toBeVisible();
  await reply(page, "review_open", review());
  await card(page).getByRole("button", { name: "Try again" }).click();
  await expect(card(page).getByRole("heading", { name: "5 changes to check" })).toBeVisible();
});

test("the card and its panel have no accessibility violations and work by keyboard", async ({ page }) => {
  await open(page);
  let r = await new AxeBuilder({ page }).analyze();
  expect(r.violations).toEqual([]);
  const undo = card(page).getByRole("button", { name: "Undo lab-3-data.pdf" });
  await undo.focus();
  await expect(undo).toBeFocused();
  await card(page).getByRole("button", { name: "Open lab-3-data.pdf" }).focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: /Change 2 of 5/ })).toBeVisible();
  r = await new AxeBuilder({ page }).analyze();
  expect(r.violations).toEqual([]);
});
