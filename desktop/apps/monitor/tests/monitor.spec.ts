// The system monitor. The host's answers are canned (src/lib/mock-appbridge.ts
// replies); the real backend is Rust (desktop/apps/monitor/backend).
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, mountApp, setReply } from "../../../ui/tests/harness";

const GB = 1024 ** 3;
const MB = 1024 ** 2;

const VIEW = {
  apps: [
    { id: "firefox_firefox.desktop", name: "Firefox", cpu: 37.4, memory: 1.4 * GB, disk: 1.2 * MB },
    { id: "org.pikkoos.Notes.desktop", name: "Notes", cpu: 4.24, memory: 312 * MB, disk: 0 },
    { id: "org.pikkoos.Calculator.desktop", name: "Calculator", cpu: 0, memory: 640 * 1024, disk: 0 },
  ],
  background: { id: null, name: "Background", cpu: 2, memory: 900 * MB, disk: 300 * 1024 },
  now: { cpu: 44, memory: 3.2 * GB },
  memory_total: 8 * GB,
  history: [
    { cpu: 12, memory: 3 * GB },
    { cpu: 60, memory: 3.1 * GB },
    { cpu: 44, memory: 3.2 * GB },
  ],
};

async function open(page: Page, view: unknown = VIEW) {
  await mountApp(page, "monitor", { replies: { monitor_view: view, monitor_force_quit: null } });
}

const views = async (page: Page) => (await appCalls(page)).filter((c) => c.call === "monitor_view").length;

test("the apps, busiest first, then the background", async ({ page }) => {
  await open(page);
  const rows = page.getByRole("table").getByRole("row");
  await expect(rows).toHaveCount(5);
  const names = await page.locator("tbody th span[dir]").allTextContents();
  expect(names).toEqual(["Firefox", "Notes", "Calculator", "Background"]);
  await expect(page.locator('tr[data-app="firefox_firefox.desktop"] td')).toHaveText(["37%", "1.4 GB", "1.2 MB/s", "Force quit…"]);
  await expect(page.locator('tr[data-app="org.pikkoos.Notes.desktop"] td')).toHaveText(["4.2%", "312 MB", "0 KB/s", "Force quit…"]);
  await expect(page.locator('tr[data-app="org.pikkoos.Calculator.desktop"] td')).toHaveText(["0%", "640 KB", "0 KB/s", "Force quit…"]);
  await expect(page.locator('tr[data-app="background"]')).toContainText("Parts of the system that run without a window");
});

test("the computer's totals, in words a screen reader reads", async ({ page }) => {
  await open(page);
  const totals = page.getByRole("region", { name: "This computer" });
  await expect(totals).toContainText("44%");
  await expect(totals).toContainText("3.2 GB of 8 GB");
  await expect(totals).toContainText("Over the last few minutes: lowest 12%, highest 60%.");
  await expect(totals).toContainText("lowest 3 GB, highest 3.2 GB.");
});

test("it asks again every 2 seconds, and not while hidden", async ({ page }) => {
  await open(page);
  await expect.poll(() => views(page), { timeout: 6000 }).toBeGreaterThanOrEqual(2);
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  const hidden = await views(page);
  await page.waitForTimeout(2600);
  expect(await views(page)).toBe(hidden);
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect.poll(() => views(page)).toBeGreaterThan(hidden);
});

test("Force quit opens the menu bar's dialog on that app, and says so when it can't", async ({ page }) => {
  await open(page);
  // One for each app, and none for the background.
  await expect(page.getByRole("button", { name: /^Force quit / })).toHaveCount(VIEW.apps.length);
  await page.getByRole("button", { name: "Force quit Notes…" }).click();
  await expect
    .poll(async () => (await appCalls(page)).filter((c) => c.call === "monitor_force_quit"))
    .toEqual([{ call: "monitor_force_quit", args: { id: "org.pikkoos.Notes.desktop" } }]);
  await expect(page.getByRole("alert")).toHaveCount(0);

  await setReply(page, "monitor_force_quit", { err: "I couldn't open Force quit. Try Ctrl+Alt+Esc." });
  await page.getByRole("button", { name: "Force quit Firefox…" }).click();
  await expect(page.getByRole("alert")).toHaveText("I couldn't open Force quit. Try Ctrl+Alt+Esc.");
});

test("when nothing can be read it says so in words", async ({ page }) => {
  await open(page, { err: "I can't see what apps are using on this computer." });
  await expect(page.getByRole("alert")).toHaveText("I can't see what apps are using on this computer.");
  await expect(page.getByRole("table")).toHaveCount(0);
});

test("no apps open: only the background, and a note", async ({ page }) => {
  await open(page, { ...VIEW, apps: [] });
  await expect(page.getByText("No apps are open.")).toBeVisible();
  await expect(page.locator("tbody tr")).toHaveCount(1);
});

test("golden monitor", async ({ page }) => {
  await open(page);
  await page.getByRole("table").waitFor();
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("monitor.png");
});

test("no serious accessibility problems", async ({ page }) => {
  await open(page);
  await page.getByRole("table").waitFor();
  const r = await new AxeBuilder({ page }).analyze();
  const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id);
  expect(bad).toEqual([]);
});
