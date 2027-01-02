// The notification history, with the mock bridge in place of the shell:
// dismissing a card takes away the button that had the focus, so the focus
// moves to the next card's Dismiss (across apps), to the one before when the
// last card goes, and to the heading when none is left.
import { expect, test, type Page } from "@playwright/test";
import type { AppGroup } from "../src/gen/AppGroup";
import type { NotificationView } from "../src/gen/NotificationView";
import { mount } from "./harness";

const note = (id: number, app: string, summary: string): NotificationView => ({
  id,
  app,
  summary,
  body: "",
  actions: [],
  clickable: false,
});

const THREE: AppGroup[] = [
  { app: "Mail", notifications: [note(4, "Mail", "New mail from Asha"), note(2, "Mail", "Weekly report")] },
  { app: "Files", notifications: [note(5, "Files", "Copied 3 files")] },
];

async function open(page: Page, groups: AppGroup[]) {
  await mount(page, "history", [{ event: "history", data: groups }]);
  await expect(page.getByRole("article")).toHaveCount(groups.flatMap((g) => g.notifications).length);
}

const dismiss = (page: Page, summary: string) => page.getByRole("button", { name: `Dismiss ${summary}`, exact: true });

test("dismissing a card moves the focus to the next card's Dismiss, across apps", async ({ page }) => {
  await open(page, THREE);
  await dismiss(page, "New mail from Asha").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("article")).toHaveCount(2);
  await expect(dismiss(page, "Weekly report")).toBeFocused();
  // The last of Mail's goes: Files' card is next.
  await page.keyboard.press("Enter");
  await expect(page.getByRole("article")).toHaveCount(1);
  await expect(dismiss(page, "Copied 3 files")).toBeFocused();
});

test("dismissing the last card moves the focus to the one before it", async ({ page }) => {
  await open(page, THREE);
  await dismiss(page, "Copied 3 files").click();
  await expect(page.getByRole("article")).toHaveCount(2);
  await expect(dismiss(page, "Weekly report")).toBeFocused();
});

test("dismissing the only card left moves the focus to the heading", async ({ page }) => {
  await open(page, [{ app: "Files", notifications: [note(5, "Files", "Copied 3 files")] }]);
  await dismiss(page, "Copied 3 files").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText("No notifications")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Notifications", level: 1 })).toBeFocused();
});
