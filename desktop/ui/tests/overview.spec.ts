// The overview (Super+Tab): renaming a space, moving a window to another
// space, and Put back from "Go back in time". Titles and app names are
// outside text; every answer is the host's.
import { expect, test, type Page } from "@playwright/test";
import type { Call } from "../src/gen/Call";
import type { Event } from "../src/gen/Event";
import type { SpaceTile } from "../src/gen/SpaceTile";
import type { TimelineEntry } from "../src/gen/TimelineEntry";
import { calls, clearCalls, mount } from "./harness";

const WORK: SpaceTile = {
  id: 1,
  name: "Work",
  current: true,
  windows: [
    { id: 11, app: "Text Editor", title: "notes.txt" },
    { id: 12, app: "Firefox", title: "Mail" },
  ],
};
const HOME: SpaceTile = { id: 2, name: "Home", current: false, windows: [{ id: 21, app: "Music", title: "Blue in Green" }] };
const PLAY: SpaceTile = { id: 3, name: "Play", current: false, windows: [] };

const MOVED: TimelineEntry = { label: "11:03", summary: "Moved 3 files to the Bin", change_id: "c-1", undoable: true };
const NOW: TimelineEntry = { label: "Now", summary: "Nothing else", change_id: null, undoable: false };

function overview(spaces: SpaceTile[], timeline: TimelineEntry[] = [MOVED, NOW]): Event {
  return { event: "overview", data: { spaces, timeline, note: null, local_model: false, can_undo_sort: false } };
}

async function named(page: Page, name: Call["call"]) {
  return (await calls(page)).filter((c) => c.call === name);
}

const notice = (page: Page) => page.locator(".notice[role=status]");

/** Waits until the page has drawn and run its effects, so a key goes to
 * what is open now. */
const settled = (page: Page) =>
  page.evaluate(() => new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 0)))));

test.describe("renaming a space", () => {
  test("F2 opens the name with it chosen; Enter renames once and gives the keyboard back", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])]);
    await page.getByRole("button", { name: "Go to Work" }).focus();
    await page.keyboard.press("F2");
    const field = page.getByRole("textbox", { name: "Space name" });
    await expect(field).toBeFocused();
    await expect(field).toHaveValue("Work");
    // Typing replaces the whole name, as it is chosen.
    await page.keyboard.type("Studies");
    await page.keyboard.press("Enter");
    await expect.poll(() => named(page, "spaces_rename")).toEqual([{ call: "spaces_rename", args: { id: 1, name: "Studies" } }]);
    await expect(field).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Rename Work" })).toBeFocused();
  });

  test("an empty name, the same name or a name of spaces only renames nothing", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])]);
    for (const typed of ["", "   ", "Work"]) {
      await page.getByRole("button", { name: "Rename Work" }).click();
      const field = page.getByRole("textbox", { name: "Space name" });
      await expect(field).toBeFocused();
      await field.fill(typed);
      await page.keyboard.press("Enter");
      await expect(field).toHaveCount(0);
    }
    await page.waitForTimeout(100);
    expect(await named(page, "spaces_rename")).toEqual([]);
  });

  test("Esc leaves the name as it was", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])]);
    await page.getByRole("button", { name: "Rename Work" }).click();
    await page.keyboard.type("Other");
    await settled(page);
    await page.keyboard.press("Escape");
    await expect(page.getByRole("textbox", { name: "Space name" })).toHaveCount(0);
    await page.waitForTimeout(100);
    expect(await named(page, "spaces_rename")).toEqual([]);
  });

  test("a rename the host refuses says why in its words", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])], { replies: { spaces_rename: { err: "That name is taken." } } });
    await page.getByRole("button", { name: "Rename Home" }).click();
    await page.keyboard.type("Work");
    await page.keyboard.press("Enter");
    await expect(notice(page)).toHaveText("That name is taken.");
  });
});

test.describe("moving a window", () => {
  test("M on a window asks where to, lists only the other spaces, and moves it once", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME, PLAY])]);
    const tile = page.locator('[data-window="12"]');
    await tile.focus();
    await page.keyboard.press("m");
    const chooser = page.getByRole("dialog", { name: "Move Mail to:" });
    await expect(chooser).toBeVisible();
    await expect(chooser.locator(".choices").getByRole("button")).toHaveText(["Home", "Play"]);
    // The first space has the keyboard.
    await expect(chooser.getByRole("button", { name: "Home" })).toBeFocused();
    await clearCalls(page);
    await page.keyboard.press("ArrowDown");
    await chooser.getByRole("button", { name: "Play" }).click();
    await expect.poll(() => named(page, "spaces_move")).toEqual([{ call: "spaces_move", args: { window: 12, to: 3 } }]);
    await expect(chooser).toHaveCount(0);
    await expect(tile).toBeFocused();
  });

  test("Cancel and Esc move nothing and give the keyboard back to the window", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])]);
    const tile = page.locator('[data-window="11"]');
    for (const shut of ["Cancel", "Escape"]) {
      await tile.focus();
      await page.keyboard.press("M");
      const chooser = page.getByRole("dialog", { name: "Move notes.txt to:" });
      await expect(chooser).toBeVisible();
      await settled(page);
      if (shut === "Cancel") await chooser.getByRole("button", { name: "Cancel" }).click();
      else await page.keyboard.press("Escape");
      await expect(chooser).toHaveCount(0);
      await expect(tile).toBeFocused();
    }
    expect(await named(page, "spaces_move")).toEqual([]);
  });

  test("with only one space, M says how to make more and moves nothing", async ({ page }) => {
    await mount(page, "overview", [overview([WORK])]);
    await page.locator('[data-window="11"]').focus();
    await page.keyboard.press("m");
    await expect(notice(page)).toHaveText("There's only one space. Group my windows by app makes more.");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    expect(await named(page, "spaces_move")).toEqual([]);
  });

  test("a move the host refuses says why in its words", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])], { replies: { spaces_move: { err: "That window has closed." } } });
    await page.locator('[data-window="11"]').focus();
    await page.keyboard.press("m");
    await page.getByRole("dialog").getByRole("button", { name: "Home" }).click();
    await expect(notice(page)).toHaveText("That window has closed.");
  });
});

test.describe("Put back", () => {
  test("Put back asks first, with Not now focused, and sends one call however often it is pressed", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])], {
      replies: { agent_undo: { ok: { kind: "done", message: "The 3 files are back.", place: "device", change_id: null }, delayMs: 200 } },
    });
    await page.getByRole("button", { name: "Moved 3 files to the Bin" }).click();
    const question = page.getByRole("alertdialog", { name: "Put back: Moved 3 files to the Bin? Your files and apps stay as they are." });
    await expect(question).toBeVisible();
    await expect(question.getByRole("button", { name: "Not now" })).toBeFocused();
    await question.getByRole("button", { name: "Put back" }).dblclick();
    await expect(notice(page)).toHaveText("The 3 files are back.");
    await expect(question).toHaveCount(0);
    expect(await named(page, "agent_undo")).toEqual([{ call: "agent_undo", args: { change_id: "c-1" } }]);
  });

  test("Not now, Esc and a press beside the question send nothing", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])]);
    const change = page.getByRole("button", { name: "Moved 3 files to the Bin" });
    const question = page.getByRole("alertdialog");
    await change.click();
    await question.getByRole("button", { name: "Not now" }).click();
    await expect(question).toHaveCount(0);
    await expect(change).toBeFocused();
    await change.click();
    await expect(question).toBeVisible();
    await settled(page);
    await page.keyboard.press("Escape");
    await expect(question).toHaveCount(0);
    await change.click();
    await expect(question).toBeVisible();
    await page.mouse.click(5, 5);
    await expect(question).toHaveCount(0);
    expect(await named(page, "agent_undo")).toEqual([]);
  });

  test("a Put back that fails says why and can be asked again", async ({ page }) => {
    await mount(page, "overview", [overview([WORK, HOME])], { replies: { agent_undo: { err: "Plutos's assistant isn't running." } } });
    const change = page.getByRole("button", { name: "Moved 3 files to the Bin" });
    await change.click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Put back" }).click();
    await expect(notice(page)).toHaveText("Plutos's assistant isn't running.");
    await change.click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Put back" }).click();
    await expect.poll(async () => (await named(page, "agent_undo")).length).toBe(2);
  });

  test("a change that can't be undone is plain text, with nothing to press", async ({ page }) => {
    await mount(page, "overview", [overview([WORK], [{ ...MOVED, undoable: false }, NOW])]);
    await expect(page.getByText("Moved 3 files to the Bin")).toBeVisible();
    await expect(page.getByRole("button", { name: "Moved 3 files to the Bin" })).toHaveCount(0);
  });
});
