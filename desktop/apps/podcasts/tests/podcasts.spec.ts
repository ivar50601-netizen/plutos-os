// Podcasts' page. The host's answers are canned (src/lib/mock-appbridge.ts
// replies); the real backend is Rust (desktop/apps/podcasts/backend).
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { appCalls, mountApp, setReply } from "../../../ui/tests/harness";

const SHOW = "6f1c2f9e-2a52-4c1b-9d55-0a4b6e6f7a10";
const DAY = 1766534400; // 24 December 2025

const ep = (id: string, title: string, more: Record<string, unknown> = {}) => ({
  show: SHOW,
  show_name: "History Hour",
  episode: id,
  title,
  about: `About ${title}`,
  published: DAY,
  duration: 1800,
  position: 0,
  played: false,
  new: false,
  gone: false,
  downloaded: null,
  ...more,
});

const SALT = ep("ep-3", "Salt", { new: true });
const BREAD = ep("ep-2", "Bread in Rome", { position: 600, downloaded: 30 * 1024 * 1024 });
const OVENS = ep("ep-1", "The first ovens", { played: true });

const VIEW = {
  shows: [{ id: SHOW, name: "History Hour", author: "Ann", new: 1, note: null }],
  new: [SALT],
  downloads: [BREAD],
  space: 30 * 1024 * 1024,
  keep_days: 0,
};

const SHOW_VIEW = {
  id: SHOW,
  name: "History Hour",
  author: "Ann",
  about: "Old things, told slowly.",
  note: null,
  episodes: [SALT, BREAD, OVENS],
};

const IDLE = { playing: null, getting: [], problem: null };

async function open(page: Page, replies: Record<string, unknown> = {}) {
  await mountApp(page, "podcasts", {
    replies: {
      podcasts_view: VIEW,
      podcasts_show: SHOW_VIEW,
      podcasts_check: { checked: 0, new: 0, failed: [] },
      podcasts_now: IDLE,
      podcasts_search: [],
      podcasts_follow: { show: SHOW },
      podcasts_play: { downloading: false },
      podcasts_download: null,
      podcasts_pause: null,
      podcasts_resume: null,
      podcasts_skip: null,
      podcasts_speed: null,
      podcasts_sleep: null,
      podcasts_seek: null,
      podcasts_unfollow: null,
      podcasts_restore: null,
      podcasts_clear_new: null,
      podcasts_played: null,
      podcasts_keep: null,
      podcasts_import: null,
      podcasts_export: true,
      ...replies,
    },
  });
}

const callsOf = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name);

test("opening checks the shows that are due, once, and shows New", async ({ page }) => {
  await open(page);
  await expect.poll(async () => (await callsOf(page, "podcasts_check")).length).toBe(1);
  const pane = page.getByRole("main");
  await expect(pane.getByRole("heading", { name: "New", exact: true })).toBeVisible();
  await expect(pane.getByRole("heading", { name: /Salt/ })).toBeVisible();
  await expect(pane.locator('[data-episode="ep-3"] .facts')).toHaveText(/^History Hour · .*2025 · 30 min$/);
  await expect(page.getByRole("navigation").getByRole("button", { name: /History Hour/ })).toBeVisible();
});

test("with no shows, it says how to start", async ({ page }) => {
  await open(page, { podcasts_view: { ...VIEW, shows: [], new: [], downloads: [], space: 0 } });
  await expect(page.getByText("You don't follow any shows yet.")).toBeVisible();
});

test("a show's episodes: what is left, played, downloaded", async ({ page }) => {
  await open(page);
  await page.getByRole("navigation").getByRole("button", { name: /History Hour/ }).click();
  await expect(page.getByRole("heading", { name: "History Hour", level: 2 })).toBeVisible();
  await expect(page.getByText("Old things, told slowly.")).toBeVisible();
  await expect(page.locator('[data-episode="ep-2"] .facts')).toHaveText(/2025 · 20 min left$/);
  await expect(page.locator('[data-episode="ep-1"] .facts')).toHaveText(/2025 · Played$/);
  await expect(page.getByRole("button", { name: "Delete the download of Bread in Rome" })).toBeVisible();
  await page.getByRole("button", { name: "Download Salt" }).click();
  await expect.poll(() => callsOf(page, "podcasts_download")).toEqual([
    { call: "podcasts_download", args: { show: SHOW, episode: "ep-3" } },
  ]);
  await page.locator('[data-episode="ep-1"]').getByRole("button", { name: "Mark as not played" }).click();
  await expect.poll(() => callsOf(page, "podcasts_played")).toEqual([
    { call: "podcasts_played", args: { show: SHOW, episode: "ep-1", played: false } },
  ]);
});

test("follow a show by its address; a refusal is said in words", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Follow a show…" }).click();
  const field = page.getByRole("textbox", { name: "The show's address" });
  await field.fill("ftp://example.org/feed");
  await setReply(page, "podcasts_follow", {
    err: "This address isn't secure (it doesn't start with https), so Podcasts won't use it.",
  });
  await page.getByRole("button", { name: "Follow", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("isn't secure");
  await setReply(page, "podcasts_follow", { show: SHOW });
  await field.fill("https://example.org/feed.xml");
  await page.getByRole("button", { name: "Follow", exact: true }).click();
  await expect(page.getByRole("heading", { name: "History Hour", level: 2 })).toBeVisible();
  expect((await callsOf(page, "podcasts_follow")).at(-1)).toEqual({
    call: "podcasts_follow",
    args: { address: "https://example.org/feed.xml" },
  });
});

test("the player: pause, skip, speed and sleep", async ({ page }) => {
  await open(page, {
    podcasts_now: {
      playing: {
        show: SHOW,
        show_name: "History Hour",
        episode: "ep-2",
        title: "Bread in Rome",
        position: 600,
        duration: 1800,
        paused: false,
        speed: 100,
        sleep_left: null,
      },
      getting: [],
      problem: null,
    },
  });
  await page.getByRole("main").getByRole("button", { name: "Play Salt" }).click();
  const player = page.getByRole("region", { name: "Playing" });
  await expect(player).toContainText("Bread in Rome");
  await expect(player.getByRole("slider", { name: "Position" })).toHaveAttribute("aria-valuetext", "10:00 of 30:00");
  await player.getByRole("button", { name: "Pause" }).click();
  await player.getByRole("button", { name: "Back 15 seconds" }).click();
  await player.getByRole("button", { name: "Forward 30 seconds" }).click();
  await player.getByRole("combobox", { name: "Speed" }).selectOption("150");
  await player.getByRole("combobox", { name: "Sleep" }).selectOption("30");
  await expect
    .poll(async () => (await appCalls(page)).filter((c) => /^podcasts_(play|pause|skip|speed|sleep)$/.test(c.call)))
    .toEqual([
      { call: "podcasts_play", args: { show: SHOW, episode: "ep-3" } },
      { call: "podcasts_pause" },
      { call: "podcasts_skip", args: { seconds: -15 } },
      { call: "podcasts_skip", args: { seconds: 30 } },
      { call: "podcasts_speed", args: { percent: 150 } },
      { call: "podcasts_sleep", args: { minutes: 30 } },
    ]);
});

test("a download's progress shows in its place", async ({ page }) => {
  await open(page, {
    podcasts_now: {
      playing: null,
      getting: [{ show: SHOW, episode: "ep-3", title: "Salt", done: 512, total: 1024, waiting: false }],
      problem: null,
    },
  });
  await page.getByRole("main").getByRole("button", { name: "Download Salt" }).click();
  await expect(page.locator('[data-episode="ep-3"]').getByRole("status")).toHaveText("Downloading 50%");
});

test("downloads: the space they take, and when played ones go", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Downloads" }).click();
  await expect(page.getByText("30 MB on this computer")).toBeVisible();
  await page.getByRole("combobox", { name: "Delete played downloads after" }).selectOption("7");
  await expect.poll(() => callsOf(page, "podcasts_keep")).toEqual([{ call: "podcasts_keep", args: { days: 7 } }]);
});

test("search finds episodes and opens their show", async ({ page }) => {
  await open(page, {
    podcasts_search: [{ show: SHOW, show_name: "History Hour", episode: "ep-2", title: "Bread in Rome" }],
  });
  await page.getByRole("searchbox", { name: "Search shows and episodes" }).fill("bread");
  await expect(page.getByRole("heading", { name: "Found" })).toBeVisible();
  await page.getByRole("button", { name: /Bread in Rome/ }).click();
  await expect(page.getByRole("heading", { name: "History Hour", level: 2 })).toBeVisible();
});

test("unfollow offers Undo", async ({ page }) => {
  await open(page);
  await page.getByRole("navigation").getByRole("button", { name: /History Hour/ }).click();
  await page.getByRole("button", { name: "Unfollow" }).click();
  await expect(page.getByText("You stopped following History Hour.")).toBeVisible();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => callsOf(page, "podcasts_restore")).toEqual([
    { call: "podcasts_restore", args: { show: SHOW } },
  ]);
});

test("following, unfollowing and importing are the person's: see only for an assistant", async ({ page }) => {
  await open(page);
  for (const name of ["Follow a show…", "Import a list…"]) {
    await expect(page.getByRole("button", { name, exact: true }).locator("xpath=ancestor::*[@data-pap-see-only]")).toHaveCount(1);
  }
  await expect(page.getByRole("button", { name: "Check now" }).locator("xpath=ancestor::*[@data-pap-see-only]")).toHaveCount(0);
});

test("no serious accessibility problems", async ({ page }) => {
  await open(page);
  await page.getByRole("main").getByRole("heading", { name: /Salt/ }).waitFor();
  const r = await new AxeBuilder({ page }).analyze();
  const bad = r.violations.filter((v) => v.impact === "serious" || v.impact === "critical").map((v) => v.id);
  expect(bad).toEqual([]);
});
