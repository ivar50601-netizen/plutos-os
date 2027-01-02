// Writing on the slide: title, subtitle, points and columns are written where
// they show, the notes under the slide, and all of it is one line of undo. The
// host is src/lib/mock-appbridge.ts. What the show draws is SlideView's.
import AxeBuilder from "@axe-core/playwright";
import { expect, type Locator, test, type Page } from "@playwright/test";
import { appCalls, emitApp, fileCommand, mountApp, pickFrom } from "./harness";

const TOKEN = "c".repeat(32);
type Fmt = Partial<{ bold: boolean; italic: boolean; underline: boolean; font: string; size_pt: number; color: { r: number; g: number; b: number }; link: string }>;
const run = (text: string, on: Fmt = {}) => ({ text, bold: false, italic: false, underline: false, font: null, size_pt: null, color: null, link: null, ...on });
type R = ReturnType<typeof run>;
const slide = (layout: string, title: R[], body: R[][] = [], more: Record<string, unknown> = {}) => ({ layout, title, body, right: [] as R[][], image: null, notes: "", ...more });
const BAKERY = [
  slide("Title", [run("Opening day")], [[run("Saturday 6 March")]]),
  slide("TitleBody", [run("What we bake first")], [[run("Sourdough, 24 loaves a day")], [run("Seeded rye, 12 loaves a day")], [run("Focaccia, 10 trays a day")]], {
    notes: "Say why we start small.",
  }),
  slide("TwoColumn", [run("Who does what")], [[run("Asha bakes")]], { right: [[run("Ravi sells")]] }),
];

const deck = (page: Page) => page.frameLocator('iframe[title^="Presentation"]');
const box = (page: Page, name: string) => deck(page).getByRole("textbox", { name, exact: true });
const notes = (page: Page) => box(page, "Notes");
const points = (page: Page, name = "Text") => box(page, name).locator("li").allTextContents();
const thumb = (page: Page, n: number) => deck(page).locator(".sorter-item").nth(n - 1);
const tool = (page: Page, name: string) => deck(page).getByRole("toolbar", { name: "Text format" }).getByRole("button", { name, exact: true });
const inBar = (page: Page, name: string) => deck(page).getByRole("toolbar", { name: "Deck" }).getByRole("button", { name, exact: true });
/** Longer than the pause that ends a step of undo. */
const pause = (page: Page) => page.waitForTimeout(900);

async function open(page: Page, slides: unknown[] = BAKERY, theme = "Plain", at = 1) {
  const body = { format_version: 1, title: "", theme, slides };
  await page.route("**/__fixture/deck.js", (r) => r.fulfill({ contentType: "text/javascript", body: `window.__pikkoSlidesBody = ${JSON.stringify(body)};` }));
  await mountApp(page, "office", {
    replies: {
      office_recent: { files: [] },
      slides_open: { name: "Opening day", saved: true, body_url: "/__fixture/deck.js" },
      slides_save_begin: { upload: 1 },
      slides_save_end: { name: "Opening day", saved: true },
      slides_present: { mode: "show" },
    },
  });
  await expect.poll(async () => (await appCalls(page)).some((c) => c.call === "office_dirty")).toBe(true);
  await emitApp(page, { event: "office_open", data: { open: [{ token: TOKEN, name: "Opening day", kind: "slides" }], new: null } });
  await expect(deck(page).locator(".sorter-item")).toHaveCount(slides.length);
  if (at !== 1) await thumb(page, at).click();
  await expect(box(page, "Title")).toBeVisible();
}

/** Saves with Ctrl+S; the slides that were sent. */
async function saved(page: Page): Promise<ReturnType<typeof slide>[]> {
  const count = async () => (await appCalls(page)).filter((c) => c.call === "slides_save_end").length;
  const before = await count();
  await page.keyboard.press("Control+s");
  await expect.poll(count).toBe(before + 1);
  const calls = await appCalls(page);
  const from = calls.map((c) => c.call).lastIndexOf("slides_save_begin");
  const text = calls.slice(from).flatMap((c) => (c.call === "slides_save_chunk" ? [c.args.text] : [])).join("");
  return (JSON.parse(text) as { slides: ReturnType<typeof slide>[] }).slides;
}

/** Puts `data` on the clipboard event of a paste where the caret is. */
const paste = (page: Page, name: string, data: Record<string, string>) =>
  box(page, name).evaluate((el, d) => {
    const dt = new DataTransfer();
    for (const [type, text] of Object.entries(d)) dt.setData(type, text);
    const e = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: dt });
    // WebKit gives a made-up event no clipboard of its own.
    if (!e.clipboardData || e.clipboardData.getData("text/plain") === "") Object.defineProperty(e, "clipboardData", { value: dt });
    el.dispatchEvent(e);
  }, data);

const serious = async (page: Page) =>
  (await new AxeBuilder({ page }).include({ fromFrames: ['iframe[title^="Presentation"]', ".slides"] }).analyze()).violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);

test("title, subtitle, points and columns are written on the slide, and the list follows", async ({ page }) => {
  await open(page);
  await box(page, "Title").click();
  await page.keyboard.press("End");
  await page.keyboard.type(" at last");
  await expect(thumb(page, 1)).toHaveAccessibleName("Slide 1: Opening day at last");
  await box(page, "Subtitle").click();
  await page.keyboard.press("End");
  await page.keyboard.type(", 9:00");
  await thumb(page, 3).click();
  await box(page, "Left column").click();
  await page.keyboard.press("End");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Meera delivers");
  await box(page, "Right column").click();
  await page.keyboard.press("End");
  await page.keyboard.type(" and counts");
  const s = await saved(page);
  expect(s[0]).toEqual(slide("Title", [run("Opening day at last")], [[run("Saturday 6 March, 9:00")]]));
  expect(s[1]).toEqual(BAKERY[1]);
  expect(s[2]).toEqual(slide("TwoColumn", [run("Who does what")], [[run("Asha bakes")], [run("Meera delivers")]], { right: [[run("Ravi sells and counts")]] }));
  // There is no form any more, and no other field than the notes.
  await expect(deck(page).locator(".stage input, .stage textarea")).toHaveCount(1);
});

test("Enter, Backspace, Delete and Tab in the points", async ({ page }) => {
  await open(page, BAKERY, "Plain", 2);
  const first = box(page, "Text").locator("li").first();
  await first.click();
  // For 200 ms after it gets the keyboard, ProseMirror takes a jump to the very
  // start for a slip of the browser and puts the caret back.
  await page.waitForTimeout(300);
  // In the middle: two points.
  await page.keyboard.press("Home");
  for (let i = 0; i < 9; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Enter");
  expect(await points(page)).toEqual(["Sourdough", ", 24 loaves a day", "Seeded rye, 12 loaves a day", "Focaccia, 10 trays a day"]);
  // Backspace at the start joins it to the one before, Delete at the end the one after.
  await page.keyboard.press("Backspace");
  expect(await points(page)).toEqual(BAKERY[1]!.body.map((l) => l[0]!.text));
  await page.keyboard.press("End");
  await page.keyboard.press("Delete");
  expect((await points(page))[0]).toBe("Sourdough, 24 loaves a daySeeded rye, 12 loaves a day");
  // At the very start Backspace does nothing, however often.
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Backspace");
  for (let i = 0; i < 3; i++) await page.keyboard.press("Backspace");
  expect(await points(page)).toEqual([""]);
  await expect(box(page, "Title")).toHaveText("What we bake first");
  await page.keyboard.type("One");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Two");
  expect((await saved(page))[1]!.body).toEqual([[run("One")], [], [run("Two")]]);
  // Tab isn't text: it goes on to the notes.
  await page.keyboard.press("Tab");
  await expect(notes(page)).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(box(page, "Text")).toBeFocused();
  expect(await points(page)).toEqual(["One", "", "Two"]);
});

test("the keyboard alone: from the list to the slide, its toolbar, the bar and back", async ({ page }) => {
  await open(page);
  await thumb(page, 2).focus();
  await page.keyboard.press("Enter");
  await expect(thumb(page, 2)).toHaveAttribute("aria-current", "true");
  for (let i = 0; i < 12 && !(await box(page, "Title").evaluate((e) => e === document.activeElement)); i++) await page.keyboard.press("Tab");
  await expect(box(page, "Title")).toBeFocused();
  // Enter in the title goes on to the text.
  await page.keyboard.press("Enter");
  await expect(box(page, "Text")).toBeFocused();
  await expect(box(page, "Title")).toHaveText("What we bake first");
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Alt+F10");
  await expect(tool(page, "Bold")).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(tool(page, "Italic")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(tool(page, "Italic")).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("Escape");
  await expect(box(page, "Text")).toBeFocused();
  await expect(box(page, "Text").locator("em")).toHaveCount(3);
  // Esc goes up to the bar, and from there back to the slide.
  await page.keyboard.press("Escape");
  expect(await deck(page).locator(":focus").evaluate((e) => e.closest(".edbar") !== null)).toBe(true);
  await page.keyboard.press("Escape");
  await expect(box(page, "Title")).toBeFocused();
  // Away from the texts, the toolbar goes.
  await notes(page).focus();
  await expect(deck(page).getByRole("toolbar", { name: "Text format" })).toHaveCount(0);
  // A new slide is written on at once.
  await deck(page).getByRole("button", { name: "New slide" }).press("Enter");
  await expect(box(page, "Title")).toBeFocused();
  await page.keyboard.type("Prices");
  await expect(thumb(page, 3)).toHaveAccessibleName("Slide 3: Prices");
});

test("bold, italic and underline: with the toolbar and with the keys, in the file and in the show", async ({ page }) => {
  await open(page, BAKERY, "Plain", 2);
  await box(page, "Text").locator("li").first().dblclick({ position: { x: 20, y: 10 } });
  await tool(page, "Bold").click();
  await expect(tool(page, "Bold")).toHaveAttribute("aria-pressed", "true");
  await expect(box(page, "Text")).toBeFocused();
  await page.keyboard.press("Control+u");
  await page.keyboard.press("End");
  await expect(tool(page, "Bold")).toHaveAttribute("aria-pressed", "false");
  await page.keyboard.press("Control+i");
  await page.keyboard.type("!");
  const [first] = (await saved(page))[1]!.body;
  expect(first).toEqual([run("Sourdough", { bold: true, underline: true }), run(", 24 loaves a day"), run("!", { italic: true })]);
  await inBar(page, "Present").click();
  await showing(page);
  await page.keyboard.press("ArrowRight");
  const shown = deck(page).getByTestId("slideshow").locator("li").first();
  await expect(shown).toHaveText("Sourdough, 24 loaves a day!");
  await expect(shown.locator("span").first()).toHaveCSS("font-weight", "700");
  await expect(shown.locator("span").first()).toHaveCSS("text-decoration-line", "underline");
});

test("undo and redo are one line for texts, notes, formats, slides and the theme", async ({ page }) => {
  await open(page);
  const word = async (name: string, text: string) => {
    await box(page, name).click();
    await page.keyboard.press("Control+End");
    await page.keyboard.type(text);
    await pause(page);
  };
  await word("Title", " today");
  await word("Subtitle", " at 9");
  await word("Notes", "Smile");
  await box(page, "Title").click();
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+b");
  await pickFrom(deck(page), "Theme", "Dark");
  await thumb(page, 2).click();
  await deck(page).getByRole("button", { name: "Move up" }).click();
  await word("Title", "?");
  const all = await saved(page);
  expect(all[0]!.title).toEqual([run("What we bake first?")]);

  const undo = () => page.keyboard.press("Control+z");
  await undo();
  await expect(box(page, "Title")).toHaveText("What we bake first");
  // The keyboard is still in the title, with the caret after its words.
  await expect(box(page, "Title")).toBeFocused();
  await undo();
  await expect(thumb(page, 1)).toHaveAccessibleName("Slide 1: Opening day today");
  await undo();
  await expect(deck(page).getByRole("combobox", { name: "Theme" })).toHaveText("Plain");
  await expect(box(page, "Title").locator("strong")).toHaveText("Opening day today");
  await undo();
  await expect(box(page, "Title").locator("strong")).toHaveCount(0);
  // From another slide an undo shows the one it changes, and from the notes it is the same line.
  await thumb(page, 3).click();
  await notes(page).focus();
  await undo();
  await expect(thumb(page, 1)).toHaveAttribute("aria-current", "true");
  await expect(notes(page)).toHaveValue("");
  await undo();
  await expect(box(page, "Subtitle")).toHaveText("Saturday 6 March");
  await undo();
  await expect(box(page, "Title")).toHaveText("Opening day");
  await expect(inBar(page, "Undo")).toHaveAttribute("aria-disabled", "true");
  for (let i = 0; i < 7; i++) await page.keyboard.press(i % 2 ? "Control+y" : "Control+Shift+z");
  await expect(inBar(page, "Redo")).toHaveAttribute("aria-disabled", "true");
  expect(await saved(page)).toEqual(all);
});

test("only plain text is pasted: a line a point, one line in a title, and nothing that runs", async ({ page }) => {
  await open(page, BAKERY, "Plain", 2);
  await box(page, "Text").click();
  await page.keyboard.press("Control+a");
  await paste(page, "Text", {
    "text/plain": "Rye\r\nOats\tand <b>nuts</b>\u0007\n<img src=x onerror=\"window.bad=1\">\n",
    "text/html": '<ul><li><b>Rye</b></li></ul><img src=x onerror="window.bad=1"><script>window.bad=1</script><a href="javascript:window.bad=1">Oats</a>',
  });
  expect(await points(page)).toEqual(["Rye", "Oats and <b>nuts</b> ", '<img src=x onerror="window.bad=1">']);
  await expect(box(page, "Text").locator("img, script, a, b, strong")).toHaveCount(0);
  await box(page, "Title").click();
  await page.keyboard.press("Control+a");
  await paste(page, "Title", { "text/plain": "Two\nlines", "text/html": "<h1>Two<br>lines</h1>" });
  await expect(box(page, "Title")).toHaveText("Two lines");
  // Formatted text without a plain copy brings nothing.
  await paste(page, "Title", { "text/html": "<b>Only markup</b>" });
  await expect(box(page, "Title")).toHaveText("Two lines");
  const s = await saved(page);
  expect(s[1]!.title).toEqual([run("Two lines")]);
  expect(s[1]!.body).toEqual([[run("Rye")], [run("Oats and <b>nuts</b> ")], [run('<img src=x onerror="window.bad=1">')]]);
  expect(await box(page, "Title").evaluate(() => (window as unknown as { bad?: number }).bad)).toBeUndefined();
  // A paste is one step of undo.
  await page.keyboard.press("Control+z");
  await expect(box(page, "Title")).toHaveText("What we bake first");
});

// An input method writes a word in steps, each in place of the last. The
// browser does that part; the page must not undo, redraw or cut it up.
for (const [name, steps] of [
  ["Tamil", ["வ", "வண", "வணக்", "வணக்கம்"]],
  ["Hindi", ["न", "नम", "नमस्", "नमस्ते"]],
  ["Japanese", ["ｋ", "か", "かん", "かんじ", "漢字"]],
] as const) {
  test(`an input method composes ${name} in a point, whole`, async ({ page }) => {
    await open(page, BAKERY, "Plain", 2);
    await box(page, "Text").locator("li").nth(1).click();
    await page.keyboard.press("End");
    await box(page, "Text").evaluate(async (root, words) => {
      const next = () => new Promise((ok) => setTimeout(ok, 60));
      const at = getSelection()!;
      const text = at.focusNode as Text;
      const from = at.focusOffset;
      let last = "";
      root.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      for (const w of words) {
        root.dispatchEvent(new CompositionEvent("compositionupdate", { bubbles: true, data: w }));
        text.replaceData(from, last.length, w);
        at.collapse(text, from + w.length);
        root.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertCompositionText", data: w, isComposing: true }));
        last = w;
        await next();
        // The same piece of text is still there: nothing redrew it.
        if (at.focusNode !== text || !text.isConnected) throw new Error(`the page took "${w}" apart`);
      }
      // Undo in the middle of a word is the input method's, not the deck's.
      root.dispatchEvent(new KeyboardEvent("keydown", { key: "z", ctrlKey: true, bubbles: true, cancelable: true, isComposing: true }));
      root.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: last }));
      await next();
    }, [...steps]);
    const word = steps.at(-1)!;
    await expect(box(page, "Text").locator("li").nth(1)).toHaveText(`Seeded rye, 12 loaves a day${word}`);
    await expect(thumb(page, 2).locator("li").nth(1)).toHaveText(`Seeded rye, 12 loaves a day${word}`);
    expect((await saved(page))[1]!.body[1]).toEqual([run(`Seeded rye, 12 loaves a day${word}`)]);
    await page.keyboard.press("Control+z");
    expect(await points(page)).toEqual(BAKERY[1]!.body.map((l) => l[0]!.text));
  });
}

/** The show is up and takes keys (it listens just after it is drawn). */
const showing = async (page: Page) => {
  await expect(deck(page).getByTestId("slideshow")).toBeVisible();
  await page.waitForTimeout(200);
};

const LOOK = { font: "Arial", size_pt: 30, color: { r: 200, g: 0, b: 0 } };

test("a file isn't changed by opening it, and formatting that doesn't show stays with its words", async ({ page }) => {
  const old = [
    slide("TitleBody", [run("Dear "), run("[name]", { bold: true, ...LOOK })], [[run("a"), run("b")], [], [run("site", { link: "https://example.org/", underline: true }), run(" and more")]], { right: [[run("kept")]] }),
    slide("Section", [], [[run("never on a slide")]]),
  ];
  await open(page, old);
  for (const n of [2, 1]) await thumb(page, n).click();
  await box(page, "Text").click();
  await box(page, "Title").click();
  await box(page, "Title").blur();
  await expect(deck(page).locator(".edfoot")).toContainText("Saved");
  await expect(inBar(page, "Undo")).toHaveAttribute("aria-disabled", "true");
  expect(await saved(page)).toEqual(old);
  // One point is changed: the others, and the words around, are as they were.
  await box(page, "Text").locator("li").nth(2).click();
  await page.keyboard.press("End");
  await page.keyboard.type("!");
  let now = await saved(page);
  expect(now[0]).toEqual({ ...old[0], body: [old[0]!.body[0], [], [old[0]!.body[2]![0], run(" and more!")]] });
  // The marked words are written over: what comes instead has no colour nobody sees.
  await box(page, "Title").click();
  await page.keyboard.press("End");
  for (let i = 0; i < 6; i++) await page.keyboard.press("Shift+ArrowLeft");
  await page.keyboard.type("Asha");
  now = await saved(page);
  expect(now[0]!.title.map((r) => r.text).join("")).toBe("Dear Asha");
  expect(now[0]!.title.every((r) => r.color === null && r.font === null && r.size_pt === null)).toBe(true);
});

test("an empty slide says what goes where, and holds nothing", async ({ page }) => {
  for (const [layout, names] of [["TitleBody", ["Title", "Text"]], ["Title", ["Title", "Subtitle"]], ["TwoColumn", ["Title", "Left column", "Right column"]], ["Section", ["Title"]], ["Picture", ["Title"]]] as const) {
    await open(page, [slide(layout, [])]);
    expect(await deck(page).locator(".slide-edit").getByRole("textbox").evaluateAll((all) => all.map((e) => e.getAttribute("aria-label")))).toEqual([...names]);
    for (const n of names) {
      await expect(box(page, n)).toHaveAttribute("data-hint", n);
      await expect(box(page, n)).toHaveText("");
      // There is something to press, and it is on the slide.
      expect((await box(page, n).boundingBox())!.height, `${layout} ${n}`).toBeGreaterThan(14);
    }
    await box(page, "Title").click();
    await page.keyboard.type("x");
    await expect(box(page, "Title")).not.toHaveAttribute("data-hint", /./);
    await page.keyboard.press("Backspace");
    expect(await saved(page)).toEqual([slide(layout, [])]);
  }
});

const long = (n: number) => Array.from({ length: n }, (_, i) => [run(`Point ${i + 1}: flour, water, salt and time, kneaded twice and left to rise overnight`)]);

test("text that doesn't fit stays in sight, with a line where the slide ends", async ({ page }) => {
  await open(page, [slide("TitleBody", [run("Long")], long(2))]);
  const says = deck(page).getByText("Some text doesn't fit on this slide.");
  const ratio = () => deck(page).locator(".slide-edit .slide").evaluate((e) => (e as HTMLElement).offsetHeight / (e as HTMLElement).offsetWidth);
  expect(await ratio()).toBeCloseTo(9 / 16, 2);
  await expect(says).toHaveCount(0);
  await box(page, "Text").click();
  await page.keyboard.press("Control+End");
  for (const [l] of long(8)) {
    await page.keyboard.press("Enter");
    await page.keyboard.type(l!.text.slice(0, 40));
  }
  await expect(says).toBeVisible();
  expect(await ratio()).toBeGreaterThan(0.6);
  // The line is on this slide alone, not on the small ones or in the show.
  const lines = () =>
    deck(page).locator(".slide-frame").evaluateAll((all) => all.filter((e) => getComputedStyle(e, "::after").content !== "none").map((e) => e.closest(".slide-edit") !== null));
  expect(await lines()).toEqual([true]);
  // What is typed is on the slide, not cut off.
  const inside = await box(page, "Text").locator("li").last().evaluate((li) => li.getBoundingClientRect().bottom <= li.closest(".slide")!.getBoundingClientRect().bottom);
  expect(inside).toBe(true);
  await expect(box(page, "Text").locator("li").last()).toBeInViewport();
  // The show is as it was: 16 to 9, the rest cut off.
  await inBar(page, "Present").click();
  await showing(page);
  expect(await lines()).toEqual([]);
  const show = deck(page).getByTestId("slideshow").locator(".slide");
  expect(await show.evaluate((e) => (e as HTMLElement).offsetHeight / (e as HTMLElement).offsetWidth)).toBeCloseTo(9 / 16, 2);
  await expect(show).toHaveCSS("overflow", "hidden");
});

test("the show has every line of a subtitle, an empty one too, as on the slide being written", async ({ page }) => {
  await open(page, [slide("Title", [run("Opening day")], [[run("Saturday")], [], [run("From "), run("9:00", { bold: true })]])]);
  await expect(box(page, "Subtitle").locator("p")).toHaveText(["Saturday", "", "From 9:00"]);
  await expect(deck(page).getByText("Only the first line")).toHaveCount(0);
  await expect(thumb(page, 1).locator(".slide-sub")).toContainText("From 9:00");
  // Where each line starts and how high the subtitle is, in hundredths of the slide's width.
  const shape = (root: Locator) =>
    root.evaluate((sub) => {
      const w = sub.closest(".slide")!.getBoundingClientRect().width;
      const part = (n: number) => (n / w) * 100;
      const top = sub.getBoundingClientRect().top;
      return [part(sub.getBoundingClientRect().height), ...[...sub.querySelectorAll("p")].map((p) => part(p.getBoundingClientRect().top - top))];
    });
  const written = await shape(deck(page).locator(".slide-edit .slide-sub"));
  await inBar(page, "Present").click();
  await showing(page);
  const sub = deck(page).getByTestId("slideshow").locator(".slide-sub");
  await expect(sub.locator("p")).toHaveText(["Saturday", "", "From 9:00"]);
  const shown = await shape(sub);
  expect(shown.length).toBe(written.length);
  shown.forEach((v, i) => expect(Math.abs(v - written[i]!), `${shown} and ${written}`).toBeLessThan(0.5));
});

test("the slide has the show's line breaks, in every layout", async ({ page }) => {
  const words = "Flour from the mill in the valley, stone ground each morning before we open";
  await open(page, [
    slide("Title", [run(words)], [[run(words)]]),
    slide("Section", [run(words)]),
    slide("TitleBody", [run(words)], [[run(words)], [run("Then "), run(words, { bold: true })]]),
    slide("TwoColumn", [run(words)], [[run(words)]], { right: [[run(words)]] }),
    slide("Picture", [run(words)]),
  ]);
  /** Where the words of each text are, in hundredths of the slide's width. */
  const drawn = (root: string) =>
    deck(page).locator(root).evaluate((s) => {
      const w = s.getBoundingClientRect();
      return [...s.querySelectorAll(".slide-title, .slide-head, .slide-sub, li")].map((e) => {
        const at = [Infinity, Infinity, -Infinity, -Infinity];
        const texts = document.createTreeWalker(e, NodeFilter.SHOW_TEXT);
        while (texts.nextNode()) {
          const r = document.createRange();
          r.selectNodeContents(texts.currentNode);
          const b = r.getBoundingClientRect();
          at[0] = Math.min(at[0]!, b.left - w.left);
          at[1] = Math.min(at[1]!, b.top - w.top);
          at[2] = Math.max(at[2]!, b.right - w.left);
          at[3] = Math.max(at[3]!, b.bottom - w.top);
        }
        return at.map((v) => Math.round((v / w.width) * 100));
      });
    });
  for (let n = 1; n <= 5; n++) {
    await thumb(page, n).click();
    const here = await drawn(".slide-edit .slide");
    await fileCommand(deck(page), "Present from here");
    await showing(page);
    const there = await drawn(".show .slide");
    await page.keyboard.press("Escape");
    await expect(box(page, "Title")).toBeVisible();
    expect(here.length, `slide ${n}`).toBe(there.length);
    here.forEach((b, i) => b.forEach((v, j) => expect(Math.abs(v - there[i]![j]!), `slide ${n}, text ${i}: ${b} and ${there[i]}`).toBeLessThanOrEqual(2)));
  }
});

test("names and order for a screen reader, and no serious problem in any look", async ({ page }) => {
  await open(page, BAKERY, "Plain", 3);
  const region = deck(page).getByRole("region", { name: "Slide 3", exact: true });
  const order = () => region.locator('[role="textbox"], textarea, [role="toolbar"]').evaluateAll((all) => all.map((e) => e.getAttribute("aria-label") ?? (e as HTMLTextAreaElement).labels[0]?.textContent?.trim()));
  expect(await order()).toEqual(["Title", "Left column", "Right column", "Notes"]);
  await expect(box(page, "Title")).toHaveAttribute("aria-multiline", "false");
  await expect(box(page, "Left column")).toHaveAttribute("aria-multiline", "true");
  await box(page, "Left column").click();
  expect(await order()).toEqual(["Text format", "Title", "Left column", "Right column", "Notes"]);
  expect(await serious(page)).toEqual([]);
  await deck(page).locator("html").evaluate((h) => {
    h.setAttribute("data-hc", "");
    h.style.setProperty("--text-scale", "1.5");
  });
  expect(await serious(page)).toEqual([]);
  // Large text: the toolbar never covers the title, and the notes can be reached.
  const bar = (await deck(page).getByRole("toolbar", { name: "Text format" }).boundingBox())!;
  const title = (await box(page, "Title").boundingBox())!;
  expect(bar.y + bar.height).toBeLessThanOrEqual(title.y);
  await notes(page).scrollIntoViewIfNeeded();
  await expect(notes(page)).toBeInViewport();
});

// Goldens are made on Linux (the pikko-ui image), see tools/remote-test.sh.
test("golden: a title being written", async ({ page }) => {
  await open(page, BAKERY, "Plain", 2);
  await box(page, "Title").click();
  await page.keyboard.press("Control+a");
  await page.keyboard.press("ArrowRight");
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("office-slide-writing.png");
});

test("golden: right to left, high contrast and large text, on a dark slide", async ({ page }) => {
  await open(page, [slide("TitleBody", [run("يوم الافتتاح")], [[run("خبز العجين المخمر")], [run("Sourdough, 24 loaves")]], { notes: "ملاحظة" })], "Dark");
  await deck(page).locator("html").evaluate((h) => {
    h.setAttribute("dir", "rtl");
    h.setAttribute("data-hc", "");
    h.style.setProperty("--text-scale", "1.5");
  });
  await box(page, "Text").click();
  await page.keyboard.press("Control+End");
  await page.keyboard.type("!");
  await tool(page, "Bold").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(tool(page, "Italic")).toBeFocused();
  await page.keyboard.press("Escape");
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("office-slide-writing-rtl.png");
});

test("golden: text that doesn't fit", async ({ page }) => {
  await open(page, [slide("TitleBody", [run("Dough")], long(9))]);
  await expect(deck(page).getByText("Some text doesn't fit on this slide.")).toBeVisible();
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("office-slide-too-long.png");
});
