// Zip files in Files (#78). The side panel shows what is inside the zip that is
// chosen; a double-click or Enter takes its files out; a line at the bottom says
// how far that is, asks about a zip that grows huge, and gives the result with
// Open and Undo. A zip another program opened is only shown. Compress makes a
// zip of what is chosen, and opens its name for changing. The host is
// src/lib/mock-appbridge.ts: what may come out of a zip, and where it goes, is
// Rust, tested in pikko-apps-core, in the app host and in the rig
// (docker/app-tests/t_files_zip.sh). What the assistant can do is in
// pap-apps.spec.ts.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { Entry } from "../src/gen/apps/Entry";
import type { JobEnd } from "../src/gen/apps/JobEnd";
import type { JobView } from "../src/gen/apps/JobView";
import type { ZipView } from "../src/gen/apps/ZipView";
import { appCalls, emitApp, mountApp, setReply, type MockFs, type MockZip } from "./harness";

const HOME = "b0000000000000000000000000000001";
const DOWNLOADS = "b0000000000000000000000000000002";
const BILL = "b0000000000000000000000000000003";
const FILMS = "b0000000000000000000000000000004";
const TRIP = "b0000000000000000000000000000005";
/** The folder that comes out of Goa trip.zip. */
const MADE = "b0000000000000000000000000000006";
/** A zip in a mail program's own folder. */
const OUTSIDE = "b0000000000000000000000000000007";
/** The zip that is made of Electricity bill.pdf. */
const PACKED = "b000000000000000000000000000000a";

const GOA: ZipView = {
  files: 120,
  folders: 3,
  size: 486_000_000,
  names: ["Beach at sunrise.jpg", "Boat ride.mp4", "Hotel booking.pdf", "Old Goa church.jpg", "Spice farm.jpg", "Train tickets.pdf", "Trip plan.docx"],
};
const HUGE = "This 2 MB zip holds 40 GB. Extract it anyway?";

const home = (zips: Record<string, MockZip> = {}): MockFs => ({
  places: [
    { id: "home", label: "Home", token: HOME },
    { id: "downloads", label: "Downloads", token: DOWNLOADS },
  ],
  items: [
    { token: HOME, name: "Home", parent: null, is_dir: true },
    { token: DOWNLOADS, name: "Downloads", parent: HOME, is_dir: true },
    { token: BILL, name: "Electricity bill.pdf", parent: HOME, is_dir: false },
    { token: FILMS, name: "Films.zip", parent: HOME, is_dir: false },
    { token: TRIP, name: "Goa trip.zip", parent: HOME, is_dir: false },
  ],
  bin: [],
  opened: [],
  zips: { [TRIP]: { inside: GOA }, [FILMS]: { inside: { files: 2, folders: 0, size: 9_400_000_000, names: ["One.mkv", "Two.mkv"] } }, ...zips },
});

const entry = (token: string, name: string, is_dir = false): Entry => ({
  token,
  name,
  kind: is_dir ? "folder" : "archive",
  size: is_dir ? 0 : 480_000_000,
  modified: 1_700_000_000,
  is_dir,
  hidden: false,
  link_outside: false,
  items: null,
});

const running: JobView = { job: 1, state: "running", title: "Extracting Goa trip.zip", files: 42, of: 120, percent: 35 };
const ready: JobEnd = { job: 1, message: "Goa trip is ready.", undoable: true, made: entry(MADE, "Goa trip", true), place: HOME, rename: false };
const failed: JobEnd = { job: 1, message: "Stopped. Nothing was extracted.", undoable: false, made: null, place: null, rename: false };
const packing: JobView = { job: 5, state: "running", title: "Compressing Electricity bill.pdf", files: 0, of: 0, percent: 0 };
const packed: JobEnd = { job: 5, message: "Electricity bill.zip is ready.", undoable: true, made: entry(PACKED, "Electricity bill.zip"), place: HOME, rename: true };

// ---- the page, as a person finds things on it ---------------------------------

const row = (page: Page, name: string) => page.getByRole("option", { name: `${name},` });
const panel = (page: Page) => page.getByRole("complementary", { name: "Preview" });
const lines = (page: Page) => page.getByRole("region", { name: "Zip files" });
const question = (page: Page) => page.getByRole("alertdialog", { name: HUGE });
/** The line for messages that aren't about a job. */
const message = (page: Page) => page.getByRole("status", { name: "Files" });
const folder = (page: Page) => page.getByRole("navigation", { name: "Where you are" }).locator('[aria-current="page"]');

async function mountFiles(page: Page, fs: MockFs = home()) {
  await mountApp(page, "files", { fs });
  await expect(row(page, "Goa trip.zip")).toBeVisible();
}

/** Opens Files as the host does for another program: `zip` is what that program opened. */
async function mountFor(page: Page, zip: { entry: Entry; into: string | null }, opts: { state?: object; zips?: Record<string, MockZip> } = {}) {
  const launch = { place: null, folder: zip.into === null ? HOME : null, notice: null, zip };
  const state = opts.state ? JSON.stringify(opts.state) : null;
  await mountApp(page, "files", { fs: home(opts.zips), replies: { app_ready: { state, launch } } });
  await expect(row(page, "Goa trip.zip")).toBeVisible();
}

/** The calls `pattern` names, in order. */
const calls = async (page: Page, pattern: RegExp) => (await appCalls(page)).filter((c) => pattern.test(c.call));
const extracts = (page: Page) => calls(page, /^files_zip_extract/);
const beside = (token: string, anyway = false) => ({ call: "files_zip_extract", args: { token, anyway } });
const compresses = (page: Page) => calls(page, /^files_compress$/);
const pack = (...tokens: string[]) => ({ call: "files_compress", args: { tokens } });
const menu = (page: Page, item: string) => emitApp(page, { event: "menu", data: { item } });

/** The button in the side panel that makes a zip, and the name it opens. */
const compress = (page: Page) => panel(page).getByRole("button", { name: "Compress" });
const newName = (page: Page) => page.getByRole("textbox", { name: "New name" });
const list = (page: Page) => page.getByRole("listbox", { name: "Files" });

/** Files, where `Electricity bill.pdf` was just compressed: the new zip is
 * there, with its name open. */
async function mountPacked(page: Page) {
  await mountFiles(page, home({ [PACKED]: { inside: { files: 1, folders: 0, size: 1_200, names: ["Electricity bill.pdf"] } } }));
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  await expect.poll(() => compresses(page)).toEqual([pack(BILL)]);
  await news(page, [], [packed]);
  await expect(newName(page)).toBeFocused();
}

/** The host has news: these jobs are there, and these are over. */
async function news(page: Page, jobs: JobView[], ended: JobEnd[] = []) {
  await page.evaluate(
    ([jobs, ended]) => {
      const fs = window.__mockApp!.fs!;
      fs.jobs = jobs;
      fs.ended = ended;
      for (const { made, place } of ended) {
        if (made) fs.items.push({ token: made.token, name: made.name, parent: place, is_dir: made.is_dir });
      }
    },
    [jobs, ended] as const,
  );
  await emitApp(page, { event: "files_jobs", data: null });
}

/** Long enough for anything the page would do by itself to have happened. */
const settle = (page: Page) => page.waitForTimeout(400);

async function serious(page: Page, except: string[] = []) {
  const r = await new AxeBuilder({ page }).disableRules(except).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

// ---- what is inside -------------------------------------------------------------

test("a zip that is chosen shows what is inside, and nothing is taken out", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Goa trip.zip").click();
  await expect(panel(page)).toContainText("120 files, 486 MB");
  await expect(panel(page).getByRole("heading")).toHaveText("Goa trip.zip");
  await expect(panel(page).getByRole("listitem")).toHaveText([...GOA.names, "and 113 more"]);
  await expect(panel(page).getByRole("button")).toHaveText(["Extract", "Extract to…"]);
  await settle(page);
  expect(await calls(page, /^files_zip/)).toEqual([{ call: "files_zip_look", args: { token: TRIP } }]);
  // Another file has the panel it always had.
  await row(page, "Electricity bill.pdf").click();
  await expect(panel(page)).toContainText("PDF");
  await expect(panel(page).getByRole("button")).toHaveText(["Compress"]);
});

test("what is inside is said in plain words", async ({ page }) => {
  await mountFiles(page);
  const seven = ["1", "2", "3", "4", "5", "6", "7"];
  const cases: [ZipView, string, string[]][] = [
    [{ files: 1, folders: 0, size: 12, names: ["note.txt"] }, "1 file, 12 B", ["note.txt"]],
    [{ files: 8, folders: 2, size: 1_500, names: seven }, "8 files, 1.5 KB", [...seven, "and 1 more"]],
    [{ files: 0, folders: 1, size: 0, names: ["Empty"] }, "1 folder", ["Empty"]],
    [{ files: 0, folders: 9, size: 0, names: seven }, "9 folders", [...seven, "and 2 more"]],
  ];
  for (const [inside, words, names] of cases) {
    await row(page, "Electricity bill.pdf").click();
    await page.evaluate(([t, inside]) => (window.__mockApp!.fs!.zips![t] = { inside }), [TRIP, inside] as const);
    await row(page, "Goa trip.zip").click();
    await expect(panel(page).getByText(words, { exact: true })).toBeVisible();
    await expect(panel(page).getByRole("listitem")).toHaveText(names);
  }
});

test("a zip that can't be opened says why, and has no buttons", async ({ page }) => {
  const why = "This zip has a password. Plutos can't open those yet.";
  await mountFiles(page, home({ [TRIP]: { inside: { err: why } } }));
  await row(page, "Goa trip.zip").click();
  await expect(panel(page)).toContainText(why);
  await expect(panel(page).getByRole("button")).toHaveCount(0);
});

test("a name from inside a zip is only text", async ({ page }) => {
  const names = ['<img src=x onerror="window.__bad=1">.txt', "a‮gpj.exe"];
  await mountFiles(page, home({ [TRIP]: { inside: { files: 2, folders: 0, size: 2, names } } }));
  await row(page, "Goa trip.zip").click();
  await expect(panel(page).getByRole("listitem")).toHaveText(names);
  await expect(panel(page).locator("img")).toHaveCount(0);
  // Text that runs backwards stays in its own line.
  await expect(panel(page).getByRole("listitem").first()).toHaveCSS("unicode-bidi", "isolate");
});

test("a zip that is only passed isn't looked at, and moving on ends a look", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-17T10:00:00") });
  await mountFiles(page);
  await page.clock.pauseAt(new Date("2026-12-17T10:30:00"));
  await page.evaluate(() => (window.__mockApp!.delays.files_zip_look = 5_000));
  await row(page, "Electricity bill.pdf").click();
  await page.clock.runFor(1_000);
  // Films.zip for a moment, then Goa trip.zip.
  await page.keyboard.press("ArrowRight");
  await page.clock.runFor(200);
  await page.keyboard.press("ArrowRight");
  await page.clock.runFor(200);
  expect(await calls(page, /^files_zip/)).toEqual([]);
  await page.clock.runFor(400);
  expect(await calls(page, /^files_zip/)).toEqual([{ call: "files_zip_look", args: { token: TRIP } }]);
  // A look that takes long says so.
  await expect(panel(page)).not.toContainText("Looking inside…");
  await page.clock.runFor(1_000);
  await expect(panel(page)).toContainText("Looking inside…");
  await page.keyboard.press("Home");
  await page.clock.runFor(1_000);
  expect((await calls(page, /^files_zip/)).map((c) => c.call)).toEqual(["files_zip_look", "files_zip_look_stop"]);
});

// ---- taking the files out ----------------------------------------------------------

test("a double-click takes the files out at once", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Goa trip.zip").dblclick();
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP)]);
  await settle(page);
  expect(await extracts(page)).toHaveLength(1);
  // No question, and no other program.
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  expect(await page.evaluate(() => window.__mockApp!.fs!.opened)).toEqual([]);
});

test("Enter takes the files out, once however long it is held", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Goa trip.zip").click();
  for (let i = 0; i < 5; i++) await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP)]);
  await settle(page);
  expect(await extracts(page)).toHaveLength(1);
});

test("the panel's buttons take the files out, with the keyboard too", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Goa trip.zip").click();
  // A double-click on the button is one press.
  await panel(page).getByRole("button", { name: "Extract", exact: true }).dblclick();
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP)]);
  // From the list, Tab reaches the buttons.
  await list(page).focus();
  await page.keyboard.press("Tab");
  await expect(panel(page).getByRole("button", { name: "Extract", exact: true })).toBeFocused();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  const picked = { call: "files_zip_extract_to", args: { token: TRIP, anyway: false } };
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP), picked]);
});

test("closing the folder dialog says nothing", async ({ page }) => {
  await mountFiles(page, home({ [TRIP]: { inside: GOA, closed: true } }));
  await row(page, "Goa trip.zip").click();
  await panel(page).getByRole("button", { name: "Extract to…" }).click();
  await expect.poll(() => extracts(page)).toHaveLength(1);
  await settle(page);
  await expect(message(page)).toHaveCount(0);
  await expect(lines(page)).toHaveCount(0);
});

test("the File menu takes them out too, and wants a zip", async ({ page }) => {
  await mountFiles(page);
  await menu(page, "file.extract");
  await expect(message(page)).toContainText("Choose a zip file first.");
  await row(page, "Electricity bill.pdf").click();
  await expect(panel(page)).toContainText("No preview.");
  await menu(page, "file.extract_to");
  await settle(page);
  expect(await extracts(page)).toEqual([]);
  await row(page, "Goa trip.zip").click();
  await expect(panel(page).getByRole("button")).toHaveCount(2);
  await menu(page, "file.extract");
  await menu(page, "file.extract_to");
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP), { call: "files_zip_extract_to", args: { token: TRIP, anyway: false } }]);
});

test("a zip that doesn't fit says why and isn't asked about", async ({ page }) => {
  const why = "This zip needs 40 GB, and only 12 GB is free.";
  await mountFiles(page, home({ [TRIP]: { inside: GOA, refuse: why, ask: HUGE } }));
  await row(page, "Goa trip.zip").dblclick();
  await expect(message(page)).toContainText(why);
  await expect(question(page)).toHaveCount(0);
});

test("a zip that grows huge is asked about first", async ({ page }) => {
  await mountFiles(page, home({ [TRIP]: { inside: GOA, ask: HUGE } }));
  const no = question(page).getByRole("button", { name: "Don't extract" });

  // The answer that does nothing is the one at hand, for Enter and for Esc.
  await row(page, "Goa trip.zip").dblclick();
  await expect(no).toBeFocused();
  await expect(no).toHaveClass(/\bgo\b/);
  await page.keyboard.press("Enter");
  await expect(question(page)).toHaveCount(0);
  await expect(list(page)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(no).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(question(page)).toHaveCount(0);
  await expect(list(page)).toBeFocused();
  expect(await extracts(page)).toEqual([beside(TRIP), beside(TRIP)]);

  await page.keyboard.press("Enter");
  await expect(no).toBeFocused();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(question(page)).toHaveCount(0);
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP), beside(TRIP), beside(TRIP), beside(TRIP, true)]);

  // "Extract to…" asks the same, and "anyway" is still for the folder picked.
  await panel(page).getByRole("button", { name: "Extract to…" }).click();
  await question(page).getByRole("button", { name: "Extract anyway" }).click();
  await expect.poll(async () => (await extracts(page)).slice(4)).toEqual([
    { call: "files_zip_extract_to", args: { token: TRIP, anyway: false } },
    { call: "files_zip_extract_to", args: { token: TRIP, anyway: true } },
  ]);
});

test("the question leaves the field someone types in alone", async ({ page }) => {
  await mountFiles(page, home({ [TRIP]: { inside: GOA, ask: HUGE } }));
  await page.evaluate(() => (window.__mockApp!.delays.files_zip_extract = 400));
  await row(page, "Goa trip.zip").dblclick();
  const ask = page.getByRole("textbox", { name: "Ask Files" });
  await ask.focus();
  await expect(question(page)).toBeVisible();
  await expect(ask).toBeFocused();
});

/** The background colour of Files' main button (`btn go`), as the page draws it now. */
async function mainButtonColour(page: Page): Promise<string> {
  return page.evaluate(() => {
    const go = document.createElement("button");
    go.className = "btn go";
    document.body.append(go);
    const colour = getComputedStyle(go).backgroundColor;
    go.remove();
    return colour;
  });
}

// ---- while it runs ---------------------------------------------------------------------

test("a job has one line: what it does, how far it is, and Cancel", async ({ page }) => {
  await mountFiles(page);
  await news(page, [running]);
  const line = lines(page).getByRole("group", { name: "Extracting Goa trip.zip" });
  await expect(line).toContainText("42 of 120 files");
  await expect(line.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "35");
  // Read out once, not again with every file.
  await expect(line.getByRole("status")).toHaveText("Extracting Goa trip.zip");
  // The thin line is as long as the job is far.
  const part = await line.getByRole("progressbar").evaluate((bar) => {
    const whole = bar.getBoundingClientRect();
    for (const a of bar.getAnimations({ subtree: true })) a.finish();
    return (bar.firstElementChild!.getBoundingClientRect().right - whole.left) / whole.width;
  });
  expect(part).toBeCloseTo(0.35, 2);
  // It is drawn in the main button's colour: a colour name that is gone would leave it empty.
  const fill = await line.getByRole("progressbar").evaluate((bar) => getComputedStyle(bar.firstElementChild!).backgroundColor);
  expect(fill).not.toBe("rgba(0, 0, 0, 0)");
  expect(fill).toBe(await mainButtonColour(page));
  // The list is above it, not under it, and goes on working.
  const bottom = await page.locator(".listwrap").evaluate((el) => el.getBoundingClientRect().bottom);
  expect(bottom).toBeLessThanOrEqual((await lines(page).boundingBox())!.y);
  await page.getByRole("button", { name: "Downloads" }).click();
  await expect(folder(page)).toHaveText("Downloads");
  await expect(line).toBeVisible();

  await line.getByRole("button", { name: "Cancel" }).click();
  expect(await calls(page, /^files_job_/)).toEqual([{ call: "files_job_cancel", args: { job: 1 } }]);
  // It stops when the host says so, and can't be pressed twice.
  await emitApp(page, { event: "files_jobs", data: null });
  await expect(line).toContainText("Stopping…");
  await expect(line.getByRole("button")).toHaveCount(0);
  await news(page, [], [failed]);
  await expect(line).toHaveCount(0);
  await expect(lines(page)).toContainText("Stopped. Nothing was extracted.");
  await expect(lines(page).getByRole("button")).toHaveCount(0);
});

test("a second job waits its turn and says so", async ({ page }) => {
  await mountFiles(page);
  await news(page, [running, { job: 2, state: "waiting", title: "Extracting Films.zip", files: 0, of: 2, percent: 0 }]);
  const second = lines(page).getByRole("group", { name: "Extracting Films.zip" });
  await expect(second).toContainText("Waiting its turn");
  await expect(second.getByRole("progressbar")).toHaveCount(0);
  await second.getByRole("button", { name: "Cancel" }).click();
  expect(await calls(page, /^files_job_/)).toEqual([{ call: "files_job_cancel", args: { job: 2 } }]);
});

test("progress doesn't draw the list again", async ({ page }) => {
  await mountFiles(page);
  await news(page, [running]);
  await expect(lines(page)).toContainText("42 of 120 files");
  await page.evaluate(() => {
    const w = window as unknown as { __drawn: number };
    w.__drawn = 0;
    // Sorting the names is what every drawing of the list begins with.
    const compare = String.prototype.localeCompare as (this: string, ...a: unknown[]) => number;
    String.prototype.localeCompare = function (this: string, ...a: unknown[]) {
      w.__drawn += 1;
      return compare.apply(this, a);
    };
  });
  for (const files of [50, 60, 70]) {
    await news(page, [{ ...running, files }]);
    await expect(lines(page)).toContainText(`${files} of 120 files`);
  }
  expect(await page.evaluate(() => (window as unknown as { __drawn: number }).__drawn)).toBe(0);
});

// ---- when it is done ---------------------------------------------------------------------

test("the result has Open and Undo, and the new folder is chosen", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Goa trip.zip").click();
  await news(page, [running]);
  await news(page, [], [ready]);
  await expect(lines(page)).toContainText("Goa trip is ready.");
  await expect(lines(page).getByRole("button")).toHaveText(["Open", "Undo"]);
  await expect(lines(page).getByRole("progressbar")).toHaveCount(0);
  // The dot and Open are in the main button's colour too.
  const accent = await mainButtonColour(page);
  expect(await lines(page).locator(".l-dot").evaluate((dot) => getComputedStyle(dot).backgroundColor)).toBe(accent);
  expect(await lines(page).getByRole("button", { name: "Open" }).evaluate((open) => getComputedStyle(open).color)).toBe(accent);
  await expect(row(page, "Goa trip")).toHaveAttribute("aria-selected", "true");
  await expect(row(page, "Goa trip.zip")).toHaveAttribute("aria-selected", "false");

  await lines(page).getByRole("button", { name: "Open" }).click();
  await expect(folder(page)).toHaveText("Goa trip");
  // Its own job is taken back, and nobody is left in a folder that is gone.
  await lines(page).getByRole("button", { name: "Undo" }).click();
  await expect(folder(page)).toHaveText("Home");
  await expect(message(page)).toContainText("Undone.");
  await expect(lines(page)).toHaveCount(0);
  await expect(row(page, "Goa trip.zip")).toBeVisible();
  await expect(row(page, "Goa trip")).toHaveCount(0);
  expect(await calls(page, /^files_(job_)?undo$/)).toEqual([{ call: "files_job_undo", args: { job: 1 } }]);
});

test("two results have a line each, and each Undo is for its own", async ({ page }) => {
  await mountFiles(page);
  const films: JobEnd = { ...failed, job: 2, message: "This zip is damaged, so nothing was extracted." };
  await news(page, [], [ready]);
  await news(page, [], [films]);
  // A later result doesn't take the first one's Undo away, nor hide a failure.
  await expect(lines(page)).toContainText("Goa trip is ready.");
  await expect(lines(page)).toContainText(films.message);
  await lines(page).getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => calls(page, /^files_job_undo$/)).toEqual([{ call: "files_job_undo", args: { job: 1 } }]);
  await expect(row(page, "Goa trip")).toHaveCount(0);
  await expect(lines(page)).toContainText(films.message);
});

test("a result chooses nothing for someone who is doing something else", async ({ page }) => {
  await mountFiles(page);
  // Several chosen by hand.
  await row(page, "Electricity bill.pdf").click();
  await row(page, "Films.zip").click({ modifiers: ["ControlOrMeta"] });
  await news(page, [], [ready]);
  await expect(row(page, "Goa trip")).toHaveAttribute("aria-selected", "false");
  await expect(row(page, "Electricity bill.pdf")).toHaveAttribute("aria-selected", "true");
  await expect(row(page, "Films.zip")).toHaveAttribute("aria-selected", "true");

  // A name being changed.
  await row(page, "Electricity bill.pdf").click();
  await page.keyboard.press("F2");
  const name = page.getByRole("textbox", { name: "New name" });
  await expect(name).toBeFocused();
  const second = "b0000000000000000000000000000008";
  await news(page, [], [{ ...ready, job: 2, made: entry(second, "Films", true) }]);
  await expect(row(page, "Films")).toHaveAttribute("aria-selected", "false");
  await expect(name).toBeFocused();
  await page.keyboard.press("Escape");

  // Another folder.
  await page.getByRole("button", { name: "Downloads" }).click();
  await expect(folder(page)).toHaveText("Downloads");
  const third = "b0000000000000000000000000000009";
  await news(page, [], [{ ...ready, job: 3, message: "Films (2) is ready.", made: entry(third, "Films (2)", true) }]);
  await expect(lines(page)).toContainText("Films (2) is ready.");
  await expect(page.getByRole("option")).toHaveCount(0);
});

test("a new folder isn't listed twice when the rest of a long list comes", async ({ page }) => {
  await mountFiles(page);
  const part = (entries: Entry[], next_offset: number | null) => ({ crumbs: [{ label: "Home", token: HOME }], entries, next_offset, stopped: null });
  await setReply(page, "files_list", part([entry(TRIP, "Goa trip.zip")], 1));
  await page.getByRole("button", { name: "Home" }).first().click();
  await expect(page.getByRole("option")).toHaveCount(1);
  await news(page, [], [ready]);
  await expect(row(page, "Goa trip")).toHaveAttribute("aria-selected", "true");
  await setReply(page, "files_list", part([entry(MADE, "Goa trip", true), entry(FILMS, "Films.zip")], null));
  await page.getByRole("button", { name: "Show more" }).click();
  await expect(page.getByRole("option")).toHaveCount(3);
});

test("a result stays until someone has had time to read it", async ({ page }) => {
  await page.clock.install({ time: new Date("2026-12-17T10:00:00") });
  await page.addInitScript(() => {
    (window as unknown as { __looking: boolean }).__looking = false;
    document.hasFocus = () => (window as unknown as { __looking: boolean }).__looking;
  });
  await mountFiles(page);
  await news(page, [], [ready]);
  await expect(lines(page)).toContainText("Goa trip is ready.");
  // The window is behind another one.
  await page.clock.fastForward(60_000);
  await expect(lines(page)).toContainText("Goa trip is ready.");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.clock.fastForward(9_000);
  await expect(lines(page)).toContainText("Goa trip is ready.");
  await page.clock.fastForward(2_000);
  await expect(lines(page)).toHaveCount(0);
});

// ---- making a zip ----------------------------------------------------------------------------

test("Compress is in the menu and the panel", async ({ page }) => {
  await mountFiles(page);
  await menu(page, "file.compress");
  await expect(message(page)).toContainText("Choose a file or folder first.");
  await expect(compress(page)).toHaveCount(0);

  // A double-click on the button is one press.
  await row(page, "Electricity bill.pdf").click();
  await compress(page).dblclick();
  await expect.poll(() => compresses(page)).toEqual([pack(BILL)]);
  await settle(page);
  expect(await compresses(page)).toHaveLength(1);
  await row(page, "Downloads").click();
  await expect(panel(page)).toContainText("Folder");
  await compress(page).click();
  // The panel of a zip is for taking its files out. The menu does both.
  await row(page, "Goa trip.zip").click();
  await expect(panel(page).getByRole("button")).toHaveText(["Extract", "Extract to…"]);
  await menu(page, "file.compress");
  // Several: the first one in the list is the first, not the first clicked.
  await row(page, "Downloads").click({ modifiers: ["ControlOrMeta"] });
  await expect(panel(page)).toContainText("2 items selected");
  await compress(page).click();
  await expect.poll(async () => (await compresses(page)).slice(1)).toEqual([pack(DOWNLOADS), pack(TRIP), pack(DOWNLOADS, TRIP)]);
  // Without the side panel, the menu still has it, and why it didn't work is said.
  await menu(page, "view.preview");
  await setReply(page, "files_compress", { err: "That item isn't there any more." });
  await menu(page, "file.compress");
  await expect(message(page)).toContainText("That item isn't there any more.");
  expect(await extracts(page)).toEqual([]);
});

test("things in the Bin aren't compressed", async ({ page }) => {
  const fs = home();
  fs.bin.push({ token: PACKED, name: "old.txt", parent: HOME, is_dir: false });
  await mountFiles(page, fs);
  await menu(page, "go.bin");
  await page.getByRole("option", { name: "old.txt," }).click();
  await expect(panel(page).getByRole("heading")).toHaveText("old.txt");
  await expect(compress(page)).toHaveCount(0);
  await menu(page, "file.compress");
  await expect(message(page)).toContainText("Things in the Bin can't be compressed.");
  expect(await compresses(page)).toEqual([]);
});

test("the new zip's name is ready to change, with the keyboard alone", async ({ page }) => {
  await mountFiles(page);
  await list(page).focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  await expect(panel(page).getByRole("heading")).toHaveText("Electricity bill.pdf");
  await page.keyboard.press("Tab");
  await expect(compress(page)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect.poll(() => compresses(page)).toEqual([pack(BILL)]);
  await expect(list(page)).toBeFocused();
  // How much there is isn't known at once.
  const line = lines(page).getByRole("group", { name: packing.title });
  await news(page, [packing]);
  await expect(line).toContainText("Getting ready…");
  await news(page, [{ ...packing, files: 1, of: 3, percent: 30 }]);
  await expect(line).toContainText("1 of 3 files");
  await expect(line.getByRole("button")).toHaveText(["Cancel"]);

  await news(page, [], [packed]);
  await expect(lines(page)).toContainText("Electricity bill.zip is ready.");
  await expect(newName(page)).toBeFocused();
  await expect(newName(page)).toHaveValue("Electricity bill.zip");
  await expect(page.getByRole("option", { selected: true })).toHaveCount(1);
  // Typing replaces the name and keeps its ending.
  await page.keyboard.type("For Priya");
  await page.keyboard.press("Enter");
  await expect(row(page, "For Priya.zip")).toHaveAttribute("aria-selected", "true");
  await expect(row(page, "Electricity bill.zip")).toHaveCount(0);
  expect(await calls(page, /^files_rename$/)).toEqual([{ call: "files_rename", args: { token: PACKED, name: "For Priya.zip" } }]);
  // That Enter was for the name only.
  await expect(list(page)).toBeFocused();
  await settle(page);
  expect(await extracts(page)).toEqual([]);
});

test("Open shows the new zip and Undo takes it back, whatever it is called now", async ({ page }) => {
  await mountPacked(page);
  await page.keyboard.type("For Priya");
  await page.keyboard.press("Enter");
  await expect(row(page, "For Priya.zip")).toBeVisible();
  await menu(page, "view.preview");
  await page.getByRole("button", { name: "Downloads" }).click();
  await expect(folder(page)).toHaveText("Downloads");

  await expect(lines(page).getByRole("button")).toHaveText(["Open", "Undo"]);
  await lines(page).getByRole("button", { name: "Open" }).click();
  await expect(folder(page)).toHaveText("Home");
  await expect(row(page, "For Priya.zip")).toHaveAttribute("aria-selected", "true");
  await expect(row(page, "For Priya.zip")).toHaveCount(1);
  await expect(panel(page)).toContainText("1 file, 1.2 KB");
  await settle(page);
  expect(await extracts(page)).toEqual([]);

  await lines(page).getByRole("button", { name: "Undo" }).click();
  await expect(message(page)).toContainText("Undone.");
  await expect(row(page, "For Priya.zip")).toHaveCount(0);
  await expect(row(page, "Electricity bill.pdf")).toBeVisible();
  expect(await calls(page, /^files_(job_)?undo$/)).toEqual([{ call: "files_job_undo", args: { job: 5 } }]);
});

test("what is pressed while a new name is on its way is about the new name", async ({ page }) => {
  await mountPacked(page);
  const order = async () => (await calls(page, /^files_(rename|compress|job_undo)$/)).map((c) => c.call).slice(1);
  await page.evaluate(() => (window.__mockApp!.delays.files_rename = 2_000));
  await page.keyboard.type("For Priya");
  await menu(page, "file.compress");
  await settle(page);
  expect(await order()).toEqual(["files_rename"]);
  await lines(page).getByRole("button", { name: "Undo" }).click();
  await settle(page);
  expect(await order()).toEqual(["files_rename"]);
  await expect(message(page)).toContainText("Undone.");
  expect(await order()).toEqual(["files_rename", "files_compress", "files_job_undo"]);
  // Both were about the zip that is called For Priya now.
  const gone = await page.evaluate(() => window.__mockApp!.fs!.bin.map(({ token, name }) => ({ token, name })));
  expect(gone.map((x) => x.name)).toEqual(["For Priya.zip"]);
  expect((await compresses(page))[1]).toEqual(pack(gone[0]!.token));
});

test("an old name that something else has now is about that", async ({ page }) => {
  await mountPacked(page);
  await page.keyboard.type("For Priya");
  await page.keyboard.press("Enter");
  await expect(row(page, "For Priya.zip")).toBeVisible();
  // The same name again, and so the same token, as the host gives them.
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  await news(page, [], [{ ...packed, job: 6 }]);
  await expect(newName(page)).toHaveValue("Electricity bill.zip");
  await page.keyboard.press("Escape");
  await menu(page, "file.compress");
  await expect.poll(() => compresses(page)).toEqual([pack(BILL), pack(BILL), pack(PACKED)]);
  const open = lines(page).getByRole("button", { name: "Open" });
  await open.first().click();
  await expect(row(page, "For Priya.zip")).toHaveAttribute("aria-selected", "true");
  await open.last().click();
  await expect(row(page, "Electricity bill.zip")).toHaveAttribute("aria-selected", "true");
});

test("the name opens only for someone who is still waiting for the zip", async ({ page }) => {
  await mountFiles(page);
  const zip = (job: number, name: string): JobEnd => ({ ...packed, job, message: `${name} is ready.`, made: entry(`b00000000000000000000000000000f${job}`, name) });
  // Several that are still chosen give way to their zip.
  await row(page, "Downloads").click();
  await row(page, "Electricity bill.pdf").click({ modifiers: ["ControlOrMeta"] });
  await compress(page).click();
  await news(page, [], [zip(1, "Archive.zip")]);
  await expect(newName(page)).toHaveValue("Archive.zip");
  await page.keyboard.press("Escape");
  await expect(row(page, "Archive.zip")).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("option", { selected: true })).toHaveCount(1);

  // Something else is chosen by now, and stays chosen.
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  await row(page, "Downloads").click();
  await news(page, [], [zip(2, "Two.zip")]);
  await expect(row(page, "Two.zip")).toHaveAttribute("aria-selected", "false");
  await expect(row(page, "Downloads")).toHaveAttribute("aria-selected", "true");
  await expect(newName(page)).toHaveCount(0);

  // Someone types in another field.
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  const ask = page.getByRole("textbox", { name: "Ask Files" });
  await ask.focus();
  await news(page, [], [zip(3, "Three.zip")]);
  await expect(row(page, "Three.zip")).toHaveAttribute("aria-selected", "true");
  await expect(newName(page)).toHaveCount(0);
  await expect(ask).toBeFocused();

  // Another zip is still being made, and its own name opens when it is there.
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  await news(page, [packing], [zip(4, "Four.zip")]);
  await expect(row(page, "Four.zip")).toHaveAttribute("aria-selected", "true");
  await expect(newName(page)).toHaveCount(0);
  await news(page, [], [packed]);
  await expect(newName(page)).toHaveValue("Electricity bill.zip");
  await page.keyboard.press("Escape");

  // Two are ready at once: it is the last one's.
  await menu(page, "file.compress");
  await news(page, [], [zip(7, "Seven.zip"), zip(8, "Eight.zip")]);
  await expect(newName(page)).toHaveValue("Eight.zip");
  await page.keyboard.press("Escape");

  // Another folder is shown.
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  await page.getByRole("button", { name: "Downloads" }).click();
  await expect(folder(page)).toHaveText("Downloads");
  await news(page, [], [zip(6, "Six.zip")]);
  await expect(lines(page)).toContainText("Six.zip is ready.");
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(newName(page)).toHaveCount(0);
});

test("a zip that is ready doesn't take the place of what was chosen meanwhile", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Electricity bill.pdf").click();
  await compress(page).click();
  await expect.poll(() => compresses(page)).toEqual([pack(BILL)]);
  await row(page, "Downloads").click();
  await news(page, [], [packed]);
  await expect(row(page, "Electricity bill.zip")).toHaveAttribute("aria-selected", "false");
  await expect(newName(page)).toHaveCount(0);
  // Delete is for what was chosen, not for the new zip.
  await page.keyboard.press("Delete");
  await expect.poll(() => calls(page, /^files_trash$/)).toEqual([{ call: "files_trash", args: { tokens: [DOWNLOADS] } }]);
});

test("one zip is of at most 1,800 things, and the page says so first", async ({ page }) => {
  const fs = home();
  for (let i = 1; i <= 1_797; i++) {
    fs.items.push({ token: `c${String(i).padStart(31, "0")}`, name: `photo ${i}.jpg`, parent: HOME, is_dir: false });
  }
  await mountFiles(page, fs);
  await menu(page, "edit.select_all");
  await expect(page.getByRole("option", { selected: true })).toHaveCount(1_801);
  await menu(page, "file.compress");
  await expect(message(page)).toContainText("Choose at most 1,800 things, or compress the folder they are in.");
  await settle(page);
  expect(await compresses(page)).toEqual([]);
  await row(page, "Electricity bill.pdf").click({ modifiers: ["ControlOrMeta"] });
  await expect(page.getByRole("option", { selected: true })).toHaveCount(1_800);
  await menu(page, "file.compress");
  const sent = async () => (await compresses(page)).map((c) => (c as { args: { tokens: string[] } }).args.tokens.length);
  await expect.poll(sent).toEqual([1_800]);
});

// ---- opened by another program ---------------------------------------------------------------

test("a zip another program opened is shown, not extracted", async ({ page }) => {
  await mountFor(page, { entry: entry(TRIP, "Goa trip.zip"), into: null });
  await expect(row(page, "Goa trip.zip")).toHaveAttribute("aria-selected", "true");
  await expect(panel(page)).toContainText("120 files, 486 MB");
  await settle(page);
  expect(await extracts(page)).toEqual([]);
  // Then it is like any other.
  await page.keyboard.press("Enter");
  await expect.poll(() => extracts(page)).toEqual([beside(TRIP)]);
});

test("a zip from a place Files can't show has the same panel", async ({ page }) => {
  const zips = { [OUTSIDE]: { inside: GOA } };
  const zip = { entry: entry(OUTSIDE, "Invoices.zip"), into: "Downloads" };
  await mountFor(page, zip, { zips });
  await expect(folder(page)).toHaveText("Home");
  await expect(panel(page).getByRole("heading")).toHaveText("Invoices.zip");
  await expect(panel(page)).toContainText("120 files, 486 MB");
  await expect(panel(page).getByRole("button")).toHaveText(["Extract to Downloads", "Extract to…"]);
  await settle(page);
  expect(await extracts(page)).toEqual([]);
  // Choosing something else shows that, and the zip comes back after.
  await row(page, "Electricity bill.pdf").click();
  await expect(panel(page).getByRole("heading")).toHaveText("Electricity bill.pdf");
  await row(page, "Electricity bill.pdf").click({ modifiers: ["ControlOrMeta"] });
  await expect(panel(page).getByRole("heading")).toHaveText("Invoices.zip");
  await list(page).focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => extracts(page)).toEqual([beside(OUTSIDE)]);
  await expect(panel(page)).toContainText("Select a file to see it here.");
  // Enter again is for nothing.
  await page.keyboard.press("Enter");
  await settle(page);
  expect(await extracts(page)).toHaveLength(1);

  // Files was hidden, and its page starts again.
  const saved = (await calls(page, /^app_save_state$/)).at(-1) as { args: { state: string } };
  expect(JSON.parse(saved.args.state)).toEqual({ token: HOME, zip_done: true });
});

test("Files that comes back shows such a zip again, unless it was extracted", async ({ page }) => {
  const zips = { [OUTSIDE]: { inside: GOA } };
  const zip = { entry: entry(OUTSIDE, "Invoices.zip"), into: "Downloads" };
  await mountFor(page, zip, { zips, state: { token: HOME } });
  await expect(panel(page).getByRole("heading")).toHaveText("Invoices.zip");
  await mountFor(page, zip, { zips, state: { token: HOME, zip_done: true } });
  await expect(panel(page)).toContainText("Select a file to see it here.");
});

test("Files that comes back asks for its jobs", async ({ page }) => {
  const fs = home();
  fs.items.push({ token: MADE, name: "Goa trip", parent: HOME, is_dir: true });
  await mountFiles(page, { ...fs, jobs: [{ ...running, job: 2, title: "Extracting Films.zip" }], ended: [ready] });
  await expect(lines(page)).toContainText("Goa trip is ready.");
  await expect(lines(page).getByRole("group", { name: "Extracting Films.zip" })).toContainText("42 of 120 files");
  await expect(row(page, "Goa trip")).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("option", { name: "Goa trip," })).toHaveCount(1);
});

test("a zip the assistant found is looked at first", async ({ page }) => {
  await mountFiles(page);
  const found = { token: TRIP, name: "Goa trip.zip", folder: "Home", size: 480_000_000, modified: 1_700_000_000 };
  await setReply(page, "agent_ask", { kind: "files", data: { message: "I found 1 file.", place: "device", hidden: 0, results: [found] } });
  await page.getByRole("textbox", { name: "Ask Files" }).fill("find my trip");
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: /^Goa trip\.zip/ }).focus();
  await page.keyboard.press("Enter");
  await expect(row(page, "Goa trip.zip")).toHaveAttribute("aria-selected", "true");
  await expect(panel(page)).toContainText("120 files, 486 MB");
  await settle(page);
  expect(await extracts(page)).toEqual([]);
});

// ---- accessibility ----------------------------------------------------------------------------

test("axe: the panel, the question, a job and its result", async ({ page }) => {
  await mountFiles(page, home({ [TRIP]: { inside: GOA, ask: HUGE } }));
  await row(page, "Goa trip.zip").click();
  await expect(panel(page)).toContainText("120 files, 486 MB");
  await page.keyboard.press("Enter");
  await expect(question(page)).toBeVisible();
  await news(page, [{ ...running, job: 2 }, { ...running, job: 3, title: "Extracting Films.zip", state: "waiting" }], [{ ...ready, place: DOWNLOADS }]);
  await expect(lines(page).getByRole("button", { name: "Undo" })).toBeVisible();
  await expect(panel(page).getByRole("button")).toHaveCount(2);
  expect(await serious(page)).toEqual([]);
  // High contrast, which has other colours.
  await page.evaluate(() => document.documentElement.setAttribute("data-hc", ""));
  expect(await serious(page)).toEqual([]);
});

test("axe: Compress, and the name of the new zip", async ({ page }) => {
  await mountFiles(page);
  await row(page, "Electricity bill.pdf").click();
  await expect(compress(page)).toBeVisible();
  await news(page, [packing]);
  await expect(lines(page)).toContainText("Getting ready…");
  expect(await serious(page)).toEqual([]);
  await compress(page).click();
  await news(page, [], [packed]);
  await expect(newName(page)).toBeFocused();
  // The field stands in its row of the list, as for every new name in Files.
  expect(await serious(page, ["nested-interactive"])).toEqual([]);
  await page.keyboard.press("Escape");
  await row(page, "Electricity bill.pdf").click({ modifiers: ["ControlOrMeta"] });
  await expect(panel(page)).toContainText("2 items selected");
  await page.evaluate(() => document.documentElement.setAttribute("data-hc", ""));
  expect(await serious(page)).toEqual([]);
});

test("with larger text in a small window everything can still be reached", async ({ page }) => {
  await mountFor(page, { entry: entry(OUTSIDE, "Invoices.zip"), into: "Downloads" }, { zips: { [OUTSIDE]: { inside: GOA, ask: HUGE } } });
  await page.setViewportSize({ width: 960, height: 640 });
  await page.evaluate(() => document.documentElement.style.setProperty("--text-scale", "1.5"));
  await expect(panel(page)).toContainText("120 files, 486 MB");
  await page.keyboard.press("Enter");
  await expect(question(page)).toBeVisible();
  await news(page, [{ ...running, job: 2 }], [{ ...ready, place: DOWNLOADS }]);
  await expect(lines(page).getByRole("button", { name: "Undo" })).toBeVisible();
  const buttons = [...(await panel(page).getByRole("button").all()), ...(await lines(page).getByRole("button").all()), page.getByRole("button", { name: "Ask", exact: true })];
  expect(buttons).toHaveLength(8);
  for (const b of buttons) {
    await b.scrollIntoViewIfNeeded();
    const box = (await b.boundingBox())!;
    const name = await b.textContent();
    expect(box.x, name!).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width, name!).toBeLessThanOrEqual(960);
    expect(box.y + box.height, name!).toBeLessThanOrEqual(640);
    // Nothing lies over it.
    const hit = await b.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    });
    expect(hit, name!).toBe(true);
  }
});
