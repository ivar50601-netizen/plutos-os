import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { Call } from "../src/gen/Call";
import type { Event } from "../src/gen/Event";
import type { ResultGroup } from "../src/gen/ResultGroup";
import { calls, clearCalls, emit, mount } from "./harness";

// Outside text, exactly as a file might be named: markup and an image that
// would reach the network if anything interpreted it.
const HOSTILE = '<b>x</b><img src="http://10.0.2.2/x">.txt';

const GROUPS: ResultGroup[] = [
  {
    kind: "apps",
    items: [
      { token: "t-app", title: "TestApp", detail: "Application", open_with: [], copyable: false, pinnable: true },
      { token: "t-edit", title: "Text Editor", detail: "Application", open_with: [], copyable: false, pinnable: false },
    ],
  },
  {
    kind: "files",
    items: [
      {
        token: "t-notes",
        title: "test notes.txt",
        detail: "~/Documents",
        open_with: [
          { desktop_id: "org.gnome.TextEditor.desktop", name: "Text Editor" },
          { desktop_id: "org.gnome.Ptyxis.desktop", name: "Terminal" },
        ],
        copyable: true,
        pinnable: false,
      },
    ],
  },
  {
    kind: "settings",
    items: [
      { token: "t-focus", title: "Focus", detail: "Control centre", open_with: [], copyable: false, pinnable: false },
    ],
  },
  {
    kind: "commands",
    items: [{ token: "t-lock", title: "Lock", detail: "Lock the screen", open_with: [], copyable: false, pinnable: false }],
  },
];

function results(groups: ResultGroup[], queryId = 3): Event {
  return { event: "results", data: { query_id: queryId, groups } };
}

/** The calls of one kind, in order. */
async function named(page: Page, name: Call["call"]) {
  return (await calls(page)).filter((c) => c.call === name);
}

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

const field = (page: Page) => page.getByRole("combobox", { name: "Search" });
/** The bar's own notice, as against the hidden "No results." region. */
const notice = (page: Page) => page.locator(".foot").getByRole("status");
const selected = (page: Page) => page.locator('[role="option"][aria-selected="true"]');

/** The bar as the host opens it: empty, then the results for what is typed. */
async function open(page: Page, typed = "te") {
  // A dock shows, so an app offers Pin to dock (#425).
  await mount(page, "cmdbar", [{ event: "dock_shown", data: { on: true } }, results([], 0)]);
  await expect(field(page)).toBeFocused();
  await field(page).fill(typed);
  await emit(page, results(GROUPS));
  await expect(page.getByRole("option")).toHaveCount(5);
}

test("typing sends search_query in All mode", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  await expect(field(page)).toBeFocused();
  await page.keyboard.type("Test");
  await expect.poll(async () => (await named(page, "search_query")).at(-1)).toEqual({
    call: "search_query",
    args: { text: "Test", mode: "all" },
  });
});

test("arrow keys move selection, Enter opens", async ({ page }) => {
  await open(page);
  await expect(selected(page)).toHaveText(/TestApp/);
  await expect(field(page)).toHaveAttribute("aria-activedescendant", (await selected(page).getAttribute("id"))!);
  await page.keyboard.press("ArrowDown");
  await expect(selected(page)).toHaveText(/Text Editor/);
  await page.keyboard.press("ArrowDown");
  await expect(selected(page)).toHaveText(/test notes\.txt/);
  // The detail pane follows the selection.
  await expect(page.getByRole("complementary", { name: "Details" })).toContainText("~/Documents");
  await page.keyboard.press("ArrowUp");
  await expect(selected(page)).toHaveText(/Text Editor/);
  // Up from the first wraps to the last; down from the last to the first.
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(selected(page)).toHaveText(/Lock/);
  await page.keyboard.press("ArrowDown");
  await expect(selected(page)).toHaveText(/TestApp/);
  await page.keyboard.press("ArrowDown");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => named(page, "search_open")).toEqual([{ call: "search_open", args: { token: "t-edit" } }]);
  // Focus stays in the field throughout.
  await expect(field(page)).toBeFocused();
});

test("a click opens a result; a refused open shows the host's words", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)], {
    replies: { search_open: { err: "That app isn't installed." } },
  });
  await field(page).fill("te");
  await emit(page, results(GROUPS));
  await page.getByRole("option", { name: /Lock/ }).click();
  await expect.poll(() => named(page, "search_open")).toEqual([{ call: "search_open", args: { token: "t-lock" } }]);
  await expect(notice(page)).toHaveText("That app isn't installed.");
});

test("Esc closes and focus returns", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Control+k");
  const menu = page.getByRole("menu", { name: "Actions" });
  await expect(menu).toBeVisible();
  await expect(menu.getByRole("menuitem").first()).toBeFocused();
  // Esc in the menu closes the menu only, and focus returns to the field.
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(field(page)).toBeFocused();
  expect(await named(page, "surface_close")).toEqual([]);
  // Esc in the field closes the bar.
  await page.keyboard.press("Escape");
  await expect.poll(() => named(page, "surface_close")).toEqual([{ call: "surface_close" }]);
});

test("Tab then Esc closes the bar", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Tab");
  await expect(field(page)).not.toBeFocused();
  await page.keyboard.press("Escape");
  await expect.poll(() => named(page, "surface_close")).toEqual([{ call: "surface_close" }]);
});

test("click the detail pane then Esc closes the bar", async ({ page }) => {
  await open(page);
  await page.getByRole("complementary", { name: "Details" }).click();
  await page.keyboard.press("Escape");
  await expect.poll(() => named(page, "surface_close")).toEqual([{ call: "surface_close" }]);
});

test("Esc with the Actions menu open closes only the menu", async ({ page }) => {
  await open(page);
  await clearCalls(page);
  await page.keyboard.press("Control+k");
  const menu = page.getByRole("menu", { name: "Actions" });
  await expect(menu).toBeVisible();
  // The host is told, so it lets this Esc reach the page.
  await expect.poll(() => named(page, "surface_menu")).toEqual([{ call: "surface_menu", args: { open: true } }]);
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect.poll(() => named(page, "surface_menu")).toEqual([
    { call: "surface_menu", args: { open: true } },
    { call: "surface_menu", args: { open: false } },
  ]);
  expect(await named(page, "surface_close")).toEqual([]);
  // A click elsewhere leaves the menu open without focus in it: Esc still
  // closes only the menu.
  await page.getByRole("button", { name: "Actions" }).click();
  await expect(menu).toBeVisible();
  await page.getByRole("complementary", { name: "Details" }).click();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  expect(await named(page, "surface_close")).toEqual([]);
});

test("the first results after opening don't clear what is typed", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  await expect(field(page)).toBeFocused();
  // Typed before the opening listing arrives (and before its search is sent).
  await page.keyboard.type("fi");
  await emit(page, results(GROUPS, 4));
  await expect(field(page)).toHaveValue("fi");
  await expect.poll(async () => (await named(page, "search_query")).at(-1)).toEqual({
    call: "search_query",
    args: { text: "fi", mode: "all" },
  });
});

test("a click outside the bar closes it", async ({ page }) => {
  await open(page);
  await page.mouse.click(20, 880);
  await expect.poll(() => named(page, "surface_close")).toEqual([{ call: "surface_close" }]);
});

test("actions menu by keyboard", async ({ page }) => {
  await open(page);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(selected(page)).toHaveText(/test notes\.txt/);
  await page.keyboard.press("Control+k");
  const menu = page.getByRole("menu", { name: "Actions" });
  await expect(menu.getByRole("menuitem")).toHaveText([
    "Open",
    "Open with Text Editor",
    "Open with Terminal",
    "Copy path",
  ]);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => named(page, "search_action")).toEqual([
    {
      call: "search_action",
      args: { token: "t-notes", action: { kind: "open_with", desktop_id: "org.gnome.Ptyxis.desktop" } },
    },
  ]);
  await expect(menu).toHaveCount(0);
  await expect(field(page)).toBeFocused();

  // The Actions button opens the same menu; Copy path by keyboard.
  await page.getByRole("button", { name: "Actions" }).click();
  await expect(menu).toBeVisible();
  await page.keyboard.press("End");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => named(page, "search_action")).toEqual([
    { call: "search_action", args: { token: "t-notes", action: { kind: "copy_path" } } },
  ]);

  // An app offers Open and Pin to dock; pinning says so.
  await field(page).focus();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await expect(selected(page)).toHaveText(/TestApp/);
  await page.keyboard.press("Control+k");
  await expect(menu.getByRole("menuitem")).toHaveText(["Open", "Pin to dock"]);
  await page.keyboard.press("ArrowDown");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => named(page, "search_action")).toEqual([
    { call: "search_action", args: { token: "t-app", action: { kind: "pin_to_dock" } } },
  ]);
  await expect(notice(page)).toHaveText("Pinned to the dock.");
});

test("opening again starts empty", async ({ page }) => {
  await open(page);
  await page.keyboard.press("ArrowDown");
  await emit(page, results([], 0));
  await expect(field(page)).toHaveValue("");
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(field(page)).toBeFocused();
});

test("outside text stays text", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  await field(page).fill("x");
  await emit(
    page,
    results([
      {
        kind: "files",
        items: [
          { token: "t-x", title: HOSTILE, detail: "~/<i>Downloads</i>", open_with: [], copyable: true, pinnable: false },
        ],
      },
    ]),
  );
  await expect(page.getByRole("option")).toHaveCount(1);
  await expect(page.getByRole("option").getByText(HOSTILE, { exact: true })).toBeVisible();
  expect(await page.locator("#root img, #root b, #root i").count()).toBe(0);
});

test("the calculator's answer is copied with Enter", async ({ page }) => {
  await mount(page, "cmdbar", [results([], 0)]);
  await field(page).fill("2+3*4");
  await emit(
    page,
    results([
      {
        kind: "calculator",
        items: [{ token: "t-14", title: "14", detail: "2+3*4", open_with: [], copyable: false, pinnable: false }],
      },
    ]),
  );
  await expect(page.getByRole("group", { name: "Calculator" })).toBeVisible();
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("menu", { name: "Actions" }).getByRole("menuitem")).toHaveText(["Copy answer"]);
  await page.keyboard.press("Escape");
  await clearCalls(page);
  await page.keyboard.press("Enter");
  await expect.poll(() => named(page, "search_open")).toEqual([{ call: "search_open", args: { token: "t-14" } }]);
});

test("golden cmdbar-all", async ({ page }) => {
  await open(page);
  await expect(page).toHaveScreenshot("cmdbar-all.png");
});

test("axe: cmdbar", async ({ page }) => {
  await open(page);
  expect(await serious(page)).toEqual([]);
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("menu", { name: "Actions" })).toBeVisible();
  expect(await serious(page)).toEqual([]);
  await page.keyboard.press("Escape");
  await emit(page, results([], 0));
  await expect(page.getByRole("option")).toHaveCount(0);
  expect(await serious(page)).toEqual([]);
});
