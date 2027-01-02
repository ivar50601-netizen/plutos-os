// Pin to dock is offered only while there is a dock (#425). The host says
// so with `dock_shown` (as the page is ready, and again on a change); the
// shipped session has the conversation home in the dock's place, so it
// sends false. Until the host has said, nothing is offered.
import { expect, test, type Page } from "@playwright/test";
import type { AppGridItem } from "../src/gen/AppGridItem";
import type { Event } from "../src/gen/Event";
import type { ResultGroup } from "../src/gen/ResultGroup";
import { emit, mount } from "./harness";

const dock = (on: boolean): Event => ({ event: "dock_shown", data: { on } });

// ------------------------------------------------------------- command bar

const APPS: ResultGroup[] = [
  {
    kind: "apps",
    items: [{ token: "t-app", title: "TestApp", detail: "Application", open_with: [], copyable: false, pinnable: true }],
  },
];

const results = (groups: ResultGroup[], query_id: number): Event => ({ event: "results", data: { query_id, groups } });

/** The Actions menu's items for the selected result (the menu is closed again after). */
async function actions(page: Page): Promise<string[]> {
  const field = page.getByRole("combobox", { name: "Search" });
  await field.focus();
  await page.keyboard.press("Control+k");
  const menu = page.getByRole("menu", { name: "Actions" });
  await expect(menu).toBeVisible();
  const items = await menu.getByRole("menuitem").allTextContents();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  return items;
}

async function openBar(page: Page, first: Event[]) {
  await mount(page, "cmdbar", [...first, results([], 0)]);
  await page.getByRole("combobox", { name: "Search" }).fill("te");
  await emit(page, results(APPS, 3));
  await expect(page.getByRole("option")).toHaveCount(1);
}

test("command bar: no Pin to dock before the host says, or with no dock", async ({ page }) => {
  await openBar(page, []);
  expect(await actions(page)).toEqual(["Open"]);
  await openBar(page, [dock(false)]);
  expect(await actions(page)).toEqual(["Open"]);
});

test("command bar: Pin to dock with a dock, and gone again when the dock goes", async ({ page }) => {
  await openBar(page, [dock(true)]);
  expect(await actions(page)).toEqual(["Open", "Pin to dock"]);
  await emit(page, dock(false));
  expect(await actions(page)).toEqual(["Open"]);
  await emit(page, dock(true));
  expect(await actions(page)).toEqual(["Open", "Pin to dock"]);
});

// --------------------------------------------------------------- apps grid

const app = (stem: string, name: string, pinned = false): AppGridItem => ({
  desktop_id: `org.pikkoos.${stem}.desktop`,
  name,
  pinned,
  kind: "builtin",
});

const appsGrid = (made: AppGridItem[] = []): Event => ({
  event: "apps_grid",
  data: { builtin: [app("Files", "Files", true), app("Notes", "Notes")], made, web: [], can_make: false, store: false },
});
const grid = appsGrid();

test("apps grid: no pin switch before the host says, or with no dock", async ({ page }) => {
  for (const first of [[], [dock(false)]]) {
    await mount(page, "appsgrid", [...first, grid]);
    await expect(page.locator(".open", { hasText: "Notes" })).toBeVisible();
    await page.locator(".open", { hasText: "Notes" }).hover();
    await expect(page.getByRole("switch")).toHaveCount(0);
  }
});

test("apps grid: with no dock, a built-in app has no card at all, and a made app keeps Remove", async ({ page }) => {
  const made: AppGridItem = { desktop_id: "made-bread-timer", name: "Bread timer", pinned: false, kind: "made" };
  await mount(page, "appsgrid", [dock(false), appsGrid([made])]);
  const cell = (name: string) => page.locator(".cell", { has: page.locator(".open", { hasText: name }) });
  await page.locator(".open", { hasText: "Notes" }).hover();
  await expect(cell("Notes").locator(".cell-actions")).toHaveCount(0);
  await page.locator(".open", { hasText: "Bread timer" }).hover();
  await expect(cell("Bread timer").locator(".cell-actions")).toHaveCount(1);
  await expect(cell("Bread timer").getByRole("button", { name: "Remove Bread timer" })).toBeVisible();
  await expect(cell("Bread timer").getByRole("switch")).toHaveCount(0);
});

test("apps grid: the pin switch with a dock, and gone again when the dock goes", async ({ page }) => {
  await mount(page, "appsgrid", [dock(true), grid]);
  await expect(page.getByRole("switch", { name: "Pin Notes to the dock" })).toHaveCount(1);
  await emit(page, dock(false));
  await expect(page.getByRole("switch")).toHaveCount(0);
  await emit(page, dock(true));
  await expect(page.getByRole("switch", { name: "Pin Files to the dock" })).toHaveCount(1);
});

test("apps side panel: In the dock only with a dock", async ({ page }) => {
  await mount(page, "appsgrid", [dock(false), grid], { query: "?side=1" });
  const notes = page.locator(".side-row", { hasText: "Notes" });
  await notes.hover();
  await expect(page.locator(".side-card")).toBeVisible();
  await expect(page.locator(".side-card").getByRole("switch", { name: "In the dock" })).toHaveCount(0);
  await emit(page, dock(true));
  await expect(page.locator(".side-card").getByRole("switch", { name: "In the dock" })).toHaveCount(1);
});
