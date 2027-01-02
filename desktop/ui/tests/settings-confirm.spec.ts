// Settings asks in the page before it removes a printer, empties the Bin, goes
// back to before an update or turns on remote login. Esc cancels each of those
// boxes as Cancel does, sends nothing to the host, and the keyboard focus goes
// back to the control that opened the box. src/lib/mock-appbridge.ts stands in
// for the app host.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { DevInfoReply } from "../src/gen/apps/DevInfoReply";
import type { PrintListReply } from "../src/gen/apps/PrintListReply";
import type { UpdatesReply } from "../src/gen/apps/UpdatesReply";
import { appCalls, mountApp } from "./harness";

const PRINTERS: PrintListReply = {
  available: true,
  printers: [{ name: "Office laser", state: "idle", is_default: true, actionable: true, ink: [] }],
};

const UPDATES: UpdatesReply = {
  available: true,
  words: "",
  mode: "manual",
  window_from_hour: 1,
  window_to_hour: 5,
  safety_kind: "",
  safety_words: "Each update can be undone.",
  pending: [],
  history: [{ id: "u1", name: "Firefox 140", when: "Yesterday", can_go_back: true }],
  safe_steps: [],
  major: null,
};

const DEV: DevInfoReply = { show_me_how: false, ssh: { enabled: false, active: false } };

interface Box {
  name: string;
  page: string;
  replies: Record<string, unknown>;
  /** The control that opens the box. */
  opener(page: Page): Locator;
  /** The box's way out without going ahead. */
  cancel: string;
  /** The calls going ahead would make; none may be sent. */
  ahead: string;
}

const BOXES: Box[] = [
  {
    name: "Printers: remove a printer",
    page: "printers",
    replies: { print_list: PRINTERS, scan_list: { scanners: [] } },
    opener: (page) => page.getByRole("list", { name: "Printers", exact: true }).getByRole("button", { name: /^Remove/ }),
    cancel: "Cancel",
    ahead: "print_remove",
  },
  {
    name: "Storage: empty the Bin",
    page: "storage",
    replies: {
      storage_info: { used: 0, total: 0, plain_words: "", low: false, low_words: "", drives: [], old_desktop: null },
      storage_bin_info: { items: 3, size: 3000, size_words: "3 things, 3 KB", auto_delete_days: 30 },
      storage_bin_empty_request: {
        count: 3,
        message: "3 things will be deleted for good.",
        confirm: "Empty Bin",
        cancel: "Keep them",
      },
    },
    opener: (page) => page.getByRole("button", { name: "Empty Bin" }),
    cancel: "Keep them",
    ahead: "storage_bin_empty_confirm",
  },
  {
    name: "Updates: go back to before an update",
    page: "updates",
    replies: {
      updates_info: UPDATES,
      updates_channel_info: { available: false, channel: "stable", version: "", words: "" },
    },
    opener: (page) => page.getByRole("button", { name: "Go back to before this update" }),
    cancel: "Keep things as they are",
    ahead: "updates_rollback",
  },
  {
    name: "For developers: turn on remote login",
    page: "developers",
    replies: { dev_info: DEV },
    opener: (page) => page.getByRole("switch", { name: "Let other computers sign in with SSH" }),
    cancel: "Cancel",
    ahead: "dev_set_ssh",
  },
];

async function open(page: Page, box: Box) {
  await mountApp(page, "settings", { page: box.page, replies: box.replies });
  await box.opener(page).waitFor();
}

const dialog = (page: Page) => page.getByRole("alertdialog");

async function sent(page: Page, name: string) {
  return (await appCalls(page)).filter((c) => c.call === name);
}

for (const box of BOXES) {
  test(`${box.name}: Esc cancels the box and focus goes back to what opened it`, async ({ page }) => {
    await open(page, box);
    await box.opener(page).click();
    await expect(dialog(page)).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: box.cancel })).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog(page)).toHaveCount(0);
    await expect(box.opener(page)).toBeFocused();
    expect(await sent(page, box.ahead)).toEqual([]);
  });

  test(`${box.name}: Esc from the box's other button cancels it too`, async ({ page }) => {
    await open(page, box);
    await box.opener(page).focus();
    await page.keyboard.press(box.page === "developers" ? "Space" : "Enter");
    await expect(dialog(page).getByRole("button", { name: box.cancel })).toBeFocused();
    // The button that goes ahead, focused: Esc still only cancels.
    await dialog(page).getByRole("button").first().focus();
    await expect(dialog(page).getByRole("button").first()).not.toHaveText(box.cancel);
    await page.keyboard.press("Escape");
    await expect(dialog(page)).toHaveCount(0);
    await expect(box.opener(page)).toBeFocused();
    expect(await sent(page, box.ahead)).toEqual([]);
  });

  test(`${box.name}: after Cancel, focus goes back to what opened the box`, async ({ page }) => {
    await open(page, box);
    await box.opener(page).focus();
    await page.keyboard.press(box.page === "developers" ? "Space" : "Enter");
    await expect(dialog(page).getByRole("button", { name: box.cancel })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(dialog(page)).toHaveCount(0);
    await expect(box.opener(page)).toBeFocused();
    expect(await sent(page, box.ahead)).toEqual([]);
  });
}

test("For developers: remote login stays off after the box is cancelled", async ({ page }) => {
  await open(page, BOXES[3]!);
  const sw = BOXES[3]!.opener(page);
  await sw.click();
  await page.keyboard.press("Escape");
  await expect(sw).not.toBeChecked();
});
