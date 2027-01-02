// The text editor's page. The fake host keeps its own text from the changes it is told, so a test can
// compare the two.
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

declare global {
  interface Window {
    __host: { text: string; saved: string | null; broken: number };
  }
}

const FILE = { name: "notes.txt", saved: true, encoding: "UTF-8", lines: "unix", mixed: false, lossy: false };
const NEW = { ...FILE, name: "Untitled", saved: false };

interface Start {
  text?: string;
  file?: object;
  unsaved?: boolean;
  kept?: boolean;
  problem?: string | null;
  state?: object;
}

async function open(page: Page, { text = "", file = FILE, unsaved = false, kept = false, problem = null, state }: Start = {}) {
  await mountApp(page, "editor", {
    replies: {
      app_ready: { state: state ? JSON.stringify(state) : null, launch: null },
      editor_open: { file, text, unsaved, kept, problem },
      editor_check: "same",
      editor_new: null,
      editor_discard: null,
    },
  });
  await page.setViewportSize({ width: 960, height: 640 });
  await page.evaluate(
    ([text, unsaved, file]) => {
      const mock = window.__mockApp!;
      const host = { text, saved: unsaved ? null : text, broken: 0 };
      window.__host = host;
      const args = () => (mock.calls.at(-1) as { args: Record<string, never> }).args;
      const matches = () => {
        const { needle, match_case, whole_word } = args() as { needle: string; match_case: boolean; whole_word: boolean };
        const word = needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        return new RegExp(whole_word ? `\\b${word}\\b` : word, match_case ? "g" : "gi");
      };
      const answers: Record<string, () => unknown> = {
        editor_change() {
          if (host.broken > 0) {
            host.broken--;
            return { err: "It broke." };
          }
          const { at, del, text } = args() as { at: number; del: number; text: string };
          host.text = host.text.slice(0, at) + text + host.text.slice(at + del);
          return { len: host.text.length, unsaved: host.text !== host.saved };
        },
        editor_save() {
          host.saved = host.text;
          return { kind: "saved", file: { ...file, saved: true }, unsaved: false };
        },
        editor_take() {
          host.text = (mock.replies["editor_settle"] as { text: string }).text;
          host.saved = host.text;
          return null;
        },
        editor_find() {
          const at = [...host.text.matchAll(matches())].flatMap((m) => [m.index, m.index + m[0].length]);
          return { count: at.length / 2, at };
        },
        editor_replace_all() {
          const count = [...host.text.matchAll(matches())].length;
          host.text = host.text.replace(matches(), () => args().with);
          return { count, text: host.text };
        },
      };
      for (const [name, get] of Object.entries(answers)) Object.defineProperty(mock.replies, name, { get, configurable: true });
    },
    [text, unsaved, file] as const,
  );
  if (problem === null) await expect(box(page)).toBeFocused();
}

const box = (page: Page) => page.getByRole("textbox", { name: "Text", exact: true });
const host = (page: Page) => page.evaluate(() => window.__host.text);
const state = (page: Page) => page.locator(".footer .state");
const where = (page: Page) => page.locator(".footer .where");
const last = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call).at(-1);
const count = async (page: Page, call: string) => (await appCalls(page)).filter((c) => c.call === call).length;

/** What the page shows, with the line ends between its blocks. */
const shown = (page: Page) =>
  page.evaluate(() => [...document.querySelectorAll(".text > div")].map((b) => b.textContent).join("\n"));

async function both(page: Page, text: string) {
  await expect.poll(() => host(page)).toBe(text);
  expect(await shown(page)).toBe(text);
}

/** Answers a call from now on, in place of the fake host's own answer. */
function answer(page: Page, call: string, value: unknown) {
  return page.evaluate(
    ([call, value]) => Object.defineProperty(window.__mockApp!.replies, call as string, { value, configurable: true, writable: true }),
    [call, value] as const,
  );
}

const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i + 1}`).join("\n");

test("a new text: typing reaches the host, and Save says so", async ({ page }) => {
  await open(page, { file: NEW });
  await expect(page.getByRole("heading", { name: "Untitled" })).toBeVisible();
  await expect(box(page)).toHaveAttribute("aria-placeholder", "Type here");
  await expect(where(page)).toHaveText("Line 1, column 1");
  await page.keyboard.type("Milk\nEggs");
  await both(page, "Milk\nEggs");
  await expect(state(page)).toHaveText("Not saved yet");
  await expect(where(page)).toHaveText("Line 2, column 5");
  await expect(box(page)).not.toHaveAttribute("aria-placeholder");
  await expect.poll(async () => await last(page, "app_set_title")).toEqual({ call: "app_set_title", args: { title: "Untitled (not saved)" } });
  await page.keyboard.press("Control+s");
  await expect(state(page)).toHaveText("Saved");
  expect(await last(page, "editor_save")).toEqual({ call: "editor_save", args: { copy: false, answers: [] } });
  await page.keyboard.press("Control+Shift+s");
  await expect.poll(async () => await last(page, "editor_save")).toEqual({ call: "editor_save", args: { copy: true, answers: [] } });
});

test("a file is shown exactly as it is, never as markup", async ({ page }) => {
  const text = "<b>bold</b>\n\tשלום \u200Fעולם\nمرحبا\n\nவணக்கம் 👩‍👩‍👧\u00A0end\n";
  await open(page, { text });
  expect(await shown(page)).toBe(text);
  expect(await page.locator(".text b").count()).toBe(0);
  await page.keyboard.press("Control+End");
  await page.keyboard.type("x");
  await both(page, `${text}x`);
});

test("changes across lines, words and blocks", async ({ page }) => {
  const text = lines(450);
  await open(page, { text });
  await page.keyboard.press("Control+End");
  await expect(where(page)).toHaveText("Line 450, column 9");
  await expect(page.locator(".gutter")).toContainText("450");
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Control+Backspace");
  await both(page, text.slice(0, -"450".length));
  // From the start, down over the join of two blocks, then join and split them.
  await page.keyboard.press("Control+Home");
  for (let i = 0; i < 100; i++) await page.keyboard.press("ArrowDown");
  await expect(where(page)).toHaveText("Line 101, column 1");
  const before = await host(page);
  await page.keyboard.press("Backspace");
  await both(page, before.replace("line 100\nline 101", "line 100line 101"));
  await page.keyboard.press("Enter");
  await both(page, before);
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Delete");
  await both(page, "");
  await page.keyboard.press("Control+z");
  await both(page, before);
});

test("the footer follows an arrow key when the page draws before it hears of the move", async ({ page }) => {
  await open(page, { text: lines(5) });
  await page.keyboard.press("Control+Home");
  await expect(where(page)).toHaveText("Line 1, column 1");
  // The browser's word that the caret moved comes after two frames, as it can on a busy computer.
  await page.evaluate(() => {
    const later = (e: Event) => {
      if (!e.isTrusted) return;
      e.stopImmediatePropagation();
      requestAnimationFrame(() => requestAnimationFrame(() => document.dispatchEvent(new Event("selectionchange"))));
    };
    window.addEventListener("selectionchange", later, true);
  });
  await page.keyboard.press("ArrowDown");
  await expect(where(page)).toHaveText("Line 2, column 1");
});

test("undo and redo go by words", async ({ page }) => {
  await open(page);
  await page.keyboard.type("one two");
  await page.keyboard.press("Control+z");
  await both(page, "one ");
  await page.keyboard.press("Control+z");
  await both(page, "");
  await page.keyboard.press("Control+Shift+z");
  await page.keyboard.press("Control+y");
  await both(page, "one two");
});

test("cut, copy and paste keep lines, and a stray carriage return is a line end", async ({ page }) => {
  await open(page, { text: "one\ntwo\nthree" });
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Control+x");
  await both(page, "two\nthree");
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Control+v");
  await both(page, "two\nthreeone\n");
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.setData("text/plain", "a\r\nb\rc\0");
    document.querySelector(".text")!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  });
  await both(page, "two\nthreeone\na\nb\nc");
});

test("a long paste goes in pieces and arrives whole", async ({ page }) => {
  await open(page, { text: "start\nend" });
  const long = Array.from({ length: 6000 }, (_, i) => `row ${i} "é" 中`).join("\n");
  await page.keyboard.press("Control+a");
  await page.evaluate((t) => {
    const data = new DataTransfer();
    data.setData("text/plain", t);
    document.querySelector(".text")!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, long);
  await both(page, long);
  expect(await count(page, "editor_change")).toBeGreaterThan(2);
});

test("Tab types a tab, moves lines in and out, and Escape then Tab leaves", async ({ page }) => {
  await open(page, { text: "a\nb\nc" });
  await page.keyboard.press("Tab");
  await both(page, "\ta\nb\nc");
  await page.keyboard.press("Shift+Tab");
  await both(page, "a\nb\nc");
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Tab");
  await both(page, "\ta\n\tb\nc");
  await expect(box(page)).toHaveAccessibleDescription("Tab types a tab. To leave the text, press Escape, then Tab.");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Shift+Tab");
  await expect(page.getByRole("button", { name: "More" })).toBeFocused();
  await both(page, "\ta\n\tb\nc");
});

test("text from an input method is taken over once it is done", async ({ page }) => {
  await open(page, { text: "ab\ncd" });
  await page.keyboard.press("ArrowRight");
  await page.evaluate(() => {
    const text = document.querySelector(".text")!;
    const node = text.querySelector("div")!.firstChild as Text;
    text.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    node.insertData(1, "に");
    text.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertCompositionText" }));
    node.replaceData(1, 1, "日本");
    document.getSelection()!.collapse(node, 3);
  });
  expect(await count(page, "editor_change")).toBe(0);
  await page.evaluate(() => document.querySelector(".text")!.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true })));
  await both(page, "a日本b\ncd");
  await expect(where(page)).toHaveText("Line 1, column 4");
  await page.keyboard.press("Control+z");
  await both(page, "ab\ncd");
});

test("when a change fails the whole text is sent again; until then nothing is saved", async ({ page }) => {
  await open(page, { text: "one\ntwo" });
  await page.evaluate(() => (window.__host.broken = 1));
  await page.keyboard.type("x");
  await both(page, "xone\ntwo");
  await page.evaluate(() => (window.__host.broken = 99));
  await page.keyboard.type("y");
  await expect(page.getByRole("alert")).toContainText("your last changes aren't kept yet");
  await page.keyboard.press("Control+s");
  await expect(page.getByRole("alert").first()).toBeVisible();
  expect(await count(page, "editor_save")).toBe(0);
  await page.evaluate(() => (window.__host.broken = 0));
  await page.keyboard.press("Control+s");
  await expect.poll(() => count(page, "editor_save")).toBe(1);
  await both(page, "xyone\ntwo");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("find: a count, next and previous, match case and whole word, all by keyboard", async ({ page }) => {
  await open(page, { text: "Oven\nthe oven\novens\ncold" });
  await page.keyboard.press("Control+f");
  await page.keyboard.type("oven");
  const find = page.getByRole("textbox", { name: "Find" });
  const status = page.locator(".find .count");
  await expect(find).toHaveValue("oven");
  await expect(status).toHaveText("1 of 3");
  await page.keyboard.press("Enter");
  await expect(status).toHaveText("2 of 3");
  await expect(where(page)).toHaveText("Line 2, column 9");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.press("Shift+Enter");
  await expect(status).toHaveText("3 of 3");
  await page.keyboard.press("F3");
  await expect(status).toHaveText("1 of 3");
  await page.keyboard.press("Alt+w");
  await expect(status).toHaveText("1 of 2");
  await expect(page.getByRole("button", { name: "Whole word" })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("Alt+c");
  await expect(status).toHaveText("1 of 1");
  await find.fill("warm");
  await expect(status).toHaveText("No matches");
  await page.keyboard.press("Escape");
  await expect(find).toHaveCount(0);
  await expect(box(page)).toBeFocused();
});

test("find starts with the selected words, and follows changes to the text", async ({ page }) => {
  await open(page, { text: "tea and tea" });
  await page.keyboard.press("Control+Shift+ArrowRight");
  await page.keyboard.press("Control+f");
  await expect(page.getByRole("textbox", { name: "Find" })).toHaveValue(/^tea/);
  await page.getByRole("textbox", { name: "Find" }).fill("tea");
  await expect(page.locator(".find .count")).toHaveText("1 of 2");
  await box(page).click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" tea");
  await expect(page.locator(".find .count")).toHaveText("3 matches");
});

test("replace one, then all, and undo it in one step", async ({ page }) => {
  await open(page, { text: "cat cat\ncat" });
  await page.keyboard.press("Control+h");
  await page.getByRole("textbox", { name: "Find" }).fill("cat");
  await expect(page.locator(".find .count")).toHaveText("1 of 3");
  await page.getByRole("textbox", { name: "Replace with" }).fill("dog");
  await page.keyboard.press("Enter");
  await both(page, "dog cat\ncat");
  await page.getByRole("button", { name: "Replace all" }).click();
  await both(page, "dog dog\ndog");
  await expect(page.locator(".find .count")).toHaveText("Replaced 2 matches");
  await expect(state(page)).toHaveText("Not saved yet");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+z");
  await both(page, "dog cat\ncat");
});

test("word wrap, line numbers and zoom, from the keyboard and More, are kept", async ({ page }) => {
  await open(page, { text: `${"word ".repeat(200)}\nshort`, state: { zoom: 120, wrap: true, numbers: true, caret: 3 } });
  await expect(page.locator(".footer")).toContainText("120%");
  await expect(where(page)).toHaveText("Line 1, column 4");
  const wide = () => page.evaluate(() => document.querySelector(".scroll")!.scrollWidth > document.querySelector(".scroll")!.clientWidth);
  expect(await wide()).toBe(false);
  // The second line's number is beside it, below all the rows of the first.
  const level = await page.evaluate(() => {
    const block = document.querySelector(".text > div")!.getBoundingClientRect();
    const numbers = document.querySelector(".gutter > div")!;
    return [Math.round(numbers.getBoundingClientRect().height - block.height), numbers.textContent!.trim().endsWith("2")];
  });
  expect(level[1]).toBe(true);
  expect(Math.abs(level[0] as number)).toBeLessThan(30);
  await page.keyboard.press("Alt+z");
  expect(await wide()).toBe(true);
  await page.keyboard.press("Control+-");
  await page.keyboard.press("Control+0");
  await expect(page.locator(".footer")).not.toContainText("%");
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Hide line numbers" }).click();
  await expect(page.locator(".gutter")).toBeHidden();
  await expect(box(page)).toBeFocused();
  const kept = (await last(page, "app_save_state")) as { args: { state: string } };
  expect(JSON.parse(kept.args.state)).toEqual({ zoom: 100, wrap: false, numbers: false, caret: 3 });
});

test("the menu bar does what the keys do", async ({ page }) => {
  await open(page, { text: "abc" });
  const pick = (item: string) => emitApp(page, { event: "menu", data: { item } });
  await page.keyboard.type("x");
  await pick("edit.undo");
  await both(page, "abc");
  await pick("edit.redo");
  await both(page, "xabc");
  await pick("file.save");
  await expect(state(page)).toHaveText("Saved");
  await pick("edit.replace");
  await expect(page.getByRole("textbox", { name: "Replace with" })).toBeVisible();
  await page.keyboard.press("Control+n");
  await expect.poll(() => count(page, "editor_new")).toBe(1);
});

test("an unusual encoding is asked about before it is saved, and the answer goes back", async ({ page }) => {
  await open(page, { text: "café", file: { ...FILE, encoding: "windows-1252", lines: "windows" } });
  await expect(page.locator(".footer")).toContainText("Windows line ends");
  await answer(page, "editor_save", { kind: "encoding", encoding: "windows-1252" });
  await page.keyboard.press("Control+s");
  const ask = page.getByRole("alertdialog", { name: "Keep this file's encoding?" });
  await expect(ask).toBeVisible();
  await expect(ask.getByRole("button", { name: "Keep windows-1252" })).toBeFocused();
  await answer(page, "editor_save", { kind: "character", ch: "中", line: 22, encoding: "windows-1252" });
  await page.keyboard.press("Enter");
  const no = page.getByRole("alertdialog", { name: "This can't be saved as windows-1252" });
  await expect(no).toContainText('"中" on line 22');
  await answer(page, "editor_save", { kind: "saved", file: FILE, unsaved: false });
  await no.getByRole("button", { name: "Save as UTF-8" }).click();
  await expect(no).toHaveCount(0);
  expect(await last(page, "editor_save")).toEqual({ call: "editor_save", args: { copy: false, answers: ["keep_encoding", "utf8"] } });
  await expect(page.locator(".footer")).toContainText("UTF-8");
  await expect(box(page)).toBeFocused();
});

test("a character that shows as nothing is named by its number", async ({ page }) => {
  await open(page, { text: "a" });
  await answer(page, "editor_save", { kind: "character", ch: "\u200B", line: 1, encoding: "windows-1252" });
  await page.keyboard.press("Control+s");
  await expect(page.getByRole("alertdialog")).toContainText("The character U+200B on line 1");
});

for (const [kind, title, button, args] of [
  ["changed", "This file was changed by another program", "Replace it", { copy: false, answers: ["replace"] }],
  ["gone", "This file isn't there any more", "Save it again", { copy: false, answers: ["replace"] }],
  ["read_only", "You can't change this file", "Save as…", { copy: true, answers: [] }],
  ["lossy", "Some characters would be lost", "Save anyway", { copy: false, answers: ["lose_bytes"] }],
] as const) {
  test(`saving asks first: ${kind}`, async ({ page }) => {
    await open(page, { text: "a" });
    await answer(page, "editor_save", { kind });
    await page.keyboard.press("Control+s");
    const ask = page.getByRole("alertdialog", { name: title });
    await expect(ask).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(ask).toHaveCount(0);
    await expect(box(page)).toBeFocused();
    expect(await count(page, "editor_save")).toBe(1);
    await page.keyboard.press("Control+s");
    await expect(ask).toBeVisible();
    // The keyboard stays in the question.
    for (let i = 0; i < 4; i++) await page.keyboard.press("Tab");
    expect(await ask.evaluate((e) => e.contains(document.activeElement))).toBe(true);
    await answer(page, "editor_save", { kind: "saved", file: FILE, unsaved: false });
    await ask.getByRole("button", { name: button }).click();
    await expect(ask).toHaveCount(0);
    expect(await last(page, "editor_save")).toEqual({ call: "editor_save", args });
  });
}

test("a save that fails says so and keeps the text unsaved", async ({ page }) => {
  await open(page, { text: "a" });
  await page.keyboard.type("b");
  await expect(state(page)).toHaveText("Not saved yet");
  await answer(page, "editor_save", { err: "There isn't enough room to save this. Make some room, then save again." });
  await page.keyboard.press("Control+s");
  await expect(page.getByRole("alert")).toContainText("There isn't enough room");
  await expect(state(page)).toHaveText("Not saved yet");
});

test("closing with unsaved text asks: cancel, don't save, save", async ({ page }) => {
  await open(page, { text: "a" });
  await page.keyboard.type("b");
  await expect(state(page)).toHaveText("Not saved yet");
  const close = () => emitApp(page, { event: "close_requested", data: { unsaved: 1 } });
  const ask = page.getByRole("alertdialog", { name: "Save your changes?" });
  await close();
  await expect(ask.getByRole("button", { name: "Save", exact: true })).toBeFocused();
  // The host waits only for a page that answers.
  expect(await count(page, "editor_check")).toBeGreaterThan(0);
  await close();
  await expect(ask).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(ask).toHaveCount(0);
  expect(await count(page, "editor_discard")).toBe(0);
  await close();
  await ask.getByRole("button", { name: "Don't save" }).click();
  await expect.poll(() => count(page, "editor_discard")).toBe(1);
  await close();
  await page.keyboard.press("Enter");
  await expect.poll(() => count(page, "app_request_close")).toBe(1);
  expect(await count(page, "editor_save")).toBe(1);
});

test("Ctrl+W closes only once the host has everything typed", async ({ page }) => {
  await open(page);
  await page.evaluate(() => (window.__mockApp!.delays["editor_change"] = 50));
  await page.keyboard.type("abc");
  await page.keyboard.press("Control+w");
  await expect.poll(() => count(page, "app_request_close")).toBe(1);
  const calls = (await appCalls(page)).map((c) => c.call);
  expect(calls.indexOf("app_request_close")).toBeGreaterThan(calls.lastIndexOf("editor_change"));
  expect(await host(page)).toBe("abc");
});

const back = (page: Page) => page.evaluate(() => window.dispatchEvent(new Event("focus")));

test("another program changed the file: nothing unsaved, so it is shown as it is now", async ({ page }) => {
  await open(page, { text: "old" });
  await setReply(page, "editor_check", "changed");
  await setReply(page, "editor_settle", { file: FILE, text: "new text", unsaved: false, kept: false, problem: null });
  await back(page);
  await expect(page.getByRole("status").filter({ hasText: "Another program changed this file. This is how it is now." })).toBeVisible();
  expect(await shown(page)).toBe("new text");
  expect(await last(page, "editor_settle")).toEqual({ call: "editor_settle", args: { mine: false } });
});

test("another program changed the file: unsaved text is never taken away unasked", async ({ page }) => {
  await open(page, { text: "old" });
  await page.keyboard.type("my ");
  await expect(state(page)).toHaveText("Not saved yet");
  await setReply(page, "editor_check", "changed");
  await back(page);
  await expect(page.getByText("and you have changes that aren't saved")).toBeVisible();
  expect(await count(page, "editor_settle")).toBe(0);
  await setReply(page, "editor_settle", null);
  await page.getByRole("button", { name: "Keep my text" }).click();
  await expect.poll(async () => await last(page, "editor_settle")).toEqual({ call: "editor_settle", args: { mine: true } });
  await expect(page.getByText("and you have changes that aren't saved")).toHaveCount(0);
  expect(await shown(page)).toBe("my old");
});

test("text typed while the file's new version arrives is kept, and the person chooses", async ({ page }) => {
  await open(page, { text: "old" });
  await setReply(page, "editor_check", "changed");
  await setReply(page, "editor_settle", { file: FILE, text: "theirs", unsaved: false, kept: false, problem: null });
  await page.evaluate(() => (window.__mockApp!.delays["editor_settle"] = 300));
  await back(page);
  await expect.poll(() => count(page, "editor_settle")).toBe(1);
  await page.keyboard.type("my ");
  await expect(page.getByRole("button", { name: "Keep my text" })).toBeVisible();
  await both(page, "my old");
});

test("Save waits for the file's new version, and asks when text was typed meanwhile", async ({ page }) => {
  await open(page, { text: "old" });
  await setReply(page, "editor_check", "changed");
  await setReply(page, "editor_settle", { file: FILE, text: "theirs", unsaved: false, kept: false, problem: null });
  await page.evaluate(() => (window.__mockApp!.delays["editor_settle"] = 400));
  await back(page);
  await expect.poll(() => count(page, "editor_settle")).toBe(1);
  await page.keyboard.type("my ");
  await answer(page, "editor_save", { kind: "changed" });
  await page.keyboard.press("Control+s");
  await expect.poll(() => host(page)).toBe("my old");
  expect(await count(page, "editor_save")).toBe(0);
  await expect(page.getByRole("alertdialog", { name: "This file was changed by another program" })).toBeVisible();
  expect(await count(page, "editor_take")).toBe(0);
  await both(page, "my old");
});

test("the host takes the file's new version only once the page shows it", async ({ page }) => {
  await open(page, { text: "old" });
  await setReply(page, "editor_check", "changed");
  await setReply(page, "editor_settle", { file: FILE, text: "theirs", unsaved: false, kept: false, problem: null });
  await back(page);
  await expect.poll(() => shown(page)).toBe("theirs");
  await expect.poll(() => host(page)).toBe("theirs");
  await page.keyboard.type("not ");
  await both(page, "not theirs");
});

test("a close asked before the text is there is asked about once it is", async ({ page }) => {
  await open(page, { text: "kept text", unsaved: true, kept: true });
  await page.addInitScript(() => (window.__mockApp!.delays["editor_open"] = 400));
  await page.reload();
  await expect.poll(() => page.locator("main.editor").getAttribute("aria-busy")).toBe("true");
  await emitApp(page, { event: "close_requested", data: { unsaved: 0 } });
  await expect(page.getByRole("alertdialog", { name: "Save your changes?" })).toBeVisible();
});

test("a close asked the moment the page is there is not lost", async ({ page }) => {
  await open(page, { text: "kept text", unsaved: true, kept: true });
  await page.addInitScript(() => {
    window.__mockApp!.delays["editor_open"] = 400;
    const seen = new MutationObserver(() => {
      if (!document.querySelector("main.editor[aria-busy]")) return;
      seen.disconnect();
      window.__pikko!.onEvent(JSON.stringify({ event: "close_requested", data: { unsaved: 0 } }));
    });
    seen.observe(document, { childList: true, subtree: true });
  });
  await page.reload();
  await expect(page.getByRole("alertdialog", { name: "Save your changes?" })).toBeVisible();
});

test("a file that is gone says so and its text counts as unsaved", async ({ page }) => {
  await open(page, { text: "old" });
  await setReply(page, "editor_check", "gone");
  await back(page);
  await expect(page.getByText("This file isn't there any more. Your text stays here until you save it again.")).toBeVisible();
  await expect(state(page)).toHaveText("Not saved yet");
});

test("text kept from last time says so, and can give way to the saved file", async ({ page }) => {
  await open(page, { text: "kept text", unsaved: true, kept: true });
  await expect(page.getByText("I kept your unsaved text from last time.")).toBeVisible();
  await expect(state(page)).toHaveText("Not saved yet");
  await setReply(page, "editor_settle", { file: FILE, text: "saved text", unsaved: false, kept: false, problem: null });
  await page.getByRole("button", { name: "Go back to the saved file" }).click();
  await expect.poll(() => shown(page)).toBe("saved text");
  await expect(state(page)).toHaveText("Saved");
});

test("it says when a safety copy can't be kept, and when it can again", async ({ page }) => {
  await open(page, { text: "a" });
  await emitApp(page, { event: "editor_draft", data: { ok: false } });
  await expect(page.getByRole("alert")).toContainText("I can't keep a safety copy of your unsaved text. Save it soon.");
  await emitApp(page, { event: "editor_draft", data: { ok: true } });
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a file that can't be edited: the reason, another file, or a new text", async ({ page }) => {
  const why = "That file is too big to edit here. The most is 10 MB. You can still read it in Viewer.";
  await open(page, { file: NEW, problem: why });
  await expect(page.getByRole("alert")).toHaveText(why);
  await setReply(page, "editor_pick", null);
  await page.getByRole("button", { name: "Open another file" }).click();
  await expect.poll(() => count(page, "editor_pick")).toBe(1);
  await expect(page.getByRole("alert")).toHaveText(why);
  await page.getByRole("button", { name: "Start a new text" }).click();
  await expect(box(page)).toBeFocused();
});

test("Open shows the chosen file here", async ({ page }) => {
  await open(page, { file: NEW });
  await setReply(page, "editor_pick", { file: { ...FILE, name: "other.txt" }, text: "hello", unsaved: false, kept: false, problem: null });
  await page.keyboard.press("Control+o");
  await expect(page.getByRole("heading", { name: "other.txt" })).toBeVisible();
  await expect(box(page)).toBeFocused();
  expect(await shown(page)).toBe("hello");
});

test("a line that would get too long is refused and the text stays", async ({ page }) => {
  const text = `${"a".repeat(99_999)}\nb`;
  await open(page, { text });
  await page.keyboard.type("xy");
  await expect(page.getByRole("alert")).toContainText("That would make a line too long. The most is 100,000 characters in a line.");
  await both(page, `x${text}`);
  await page.keyboard.press("Backspace");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a click puts the caret where it lands, even from the find box", async ({ page }) => {
  await open(page, { text: "first\nsecond\nthird" });
  await page.keyboard.press("Control+f");
  await page.keyboard.type("third");
  await expect(page.locator(".find .count")).toHaveText("1 of 1");
  const at = await page.evaluate(() => {
    const r = document.createRange();
    r.setStart(document.querySelector(".text > div")!.firstChild!, 8);
    r.setEnd(document.querySelector(".text > div")!.firstChild!, 9);
    const b = r.getBoundingClientRect();
    return { x: b.left + 1, y: b.top + b.height / 2 };
  });
  await page.mouse.click(at.x, at.y);
  await expect(where(page)).toHaveText("Line 2, column 3");
  await page.keyboard.type("X");
  await both(page, "first\nseXcond\nthird");
});

test("Enter and Escape that end a composition do nothing in the find bar", async ({ page }) => {
  await open(page, { text: "tea tea tea" });
  await page.keyboard.press("Control+h");
  await page.keyboard.type("tea");
  await expect(page.getByText("1 of 3")).toBeVisible();
  const composed = (label: string, key: string, shiftKey = false) =>
    page
      .getByLabel(label, { exact: true })
      .evaluate((el, [key, shiftKey]) => el.dispatchEvent(new KeyboardEvent("keydown", { key, shiftKey, isComposing: true, bubbles: true, cancelable: true })), [key, shiftKey] as const);
  await composed("Replace with", "Enter");
  await composed("Find", "Enter", true);
  await composed("Find", "Escape");
  await composed("Replace with", "Escape");
  await expect(page.getByText("1 of 3")).toBeVisible();
  await both(page, "tea tea tea");
});
