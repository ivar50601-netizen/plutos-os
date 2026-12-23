// Podcasts. The host's answers are canned; the real host is Rust (app-host/src/apps/podcasts/).
import { expect, test, type Page } from "@playwright/test";
import type { AppCall } from "../src/gen/apps/AppCall";
import type { PodcastsDownload } from "../src/gen/apps/PodcastsDownload";
import type { PodcastsEpisode } from "../src/gen/apps/PodcastsEpisode";
import type { PodcastsListReply } from "../src/gen/apps/PodcastsListReply";
import type { PodcastsPlayer } from "../src/gen/apps/PodcastsPlayer";
import type { PodcastsView } from "../src/gen/apps/PodcastsView";
import { clock, day, imported, minutes, spoken } from "../src/apps/podcasts/words";
import { appCalls, emitApp, mountApp, setReply } from "./harness";

const BREAD = "5b0c6f1e-0000-4000-8000-000000000001";
const ROME = "5b0c6f1e-0000-4000-8000-000000000002";

const NONE: PodcastsView = { revision: 1, shows: [], new: 0, player: null, downloads: [], space: 0, keep_days: 7 };
const VIEW: PodcastsView = {
  ...NONE,
  shows: [
    { id: BREAD, name: "Bread at home", art: null, new: 2 },
    { id: ROME, name: "Rome, slowly", art: null, new: 0 },
  ],
  new: 2,
};
const PLAYER: PodcastsPlayer = {
  show: BREAD,
  episode: "rye",
  title: "All about rye",
  show_name: "Bread at home",
  play: "playing",
  position_s: 600,
  length_s: 3600,
  speed: 100,
  sleep_s: null,
  problem: null,
};

const episode = (id: string, title: string, more: Partial<PodcastsEpisode> = {}): PodcastsEpisode => ({
  show: BREAD,
  id,
  title,
  published: null,
  length_s: 3600,
  position_s: 0,
  played: false,
  new: false,
  bytes: null,
  can_play: true,
  ...more,
});
const list = (episodes: PodcastsEpisode[], more: Partial<PodcastsListReply> = {}): PodcastsListReply => ({
  about: null,
  shows: [],
  episodes,
  total: episodes.length,
  ...more,
});
const RYE = episode("rye", "All about rye", { new: true });
const OVEN = episode("oven", "A cold oven", { position_s: 1800 });

async function open(page: Page, view: unknown = VIEW, episodes: unknown = list([RYE, OVEN]), more: Record<string, unknown> = {}) {
  await mountApp(page, "podcasts", { replies: { podcasts_state: view, podcasts_list: episodes, ...more } });
  await page.setViewportSize({ width: 960, height: 640 });
}

const button = (page: Page, name: string | RegExp) => page.getByRole("button", { name, exact: true });
const title = (page: Page) => page.getByRole("heading", { level: 2 });
const rows = (page: Page) => page.getByRole("list", { name: "Episodes" }).getByRole("listitem");
const player = (page: Page) => page.getByRole("region", { name: "Player" });
const tell = (page: Page, view: PodcastsView) => emitApp(page, { event: "podcasts", data: view });
const plays = (page: Page, more: Partial<PodcastsPlayer> = {}) => tell(page, { ...VIEW, player: { ...PLAYER, ...more } });

/** What was asked of the host with `call`, in order. */
async function asked(page: Page, call: AppCall["call"]) {
  return (await appCalls(page)).filter((c) => c.call === call).map((c) => ("args" in c ? c.args : null));
}

// Words

test("times, days and what came of a list, in words", () => {
  expect([0, 7.9, 723, 3723].map(clock)).toEqual(["0:00", "0:07", "12:03", "1:02:03"]);
  expect([0, 61, 3600, 7322].map(spoken)).toEqual(["0 seconds", "1 minute 1 second", "1 hour", "2 hours 2 minutes 2 seconds"]);
  expect([5, 2700, 3600, 3900].map(minutes)).toEqual(["1 min", "45 min", "1 h", "1 h 5 min"]);
  const now = new Date(2026, 11, 23, 0, 30);
  const at = (...d: [number, number, number, number]) => day(new Date(...d).getTime() / 1000, now);
  expect([at(2026, 11, 23, 0), at(2026, 11, 22, 23)]).toEqual(["Today", "Yesterday"]);
  expect(at(2026, 11, 21, 23)).not.toContain("2026");
  expect(at(2025, 11, 22, 23)).toContain("2025");
  expect(imported({ added: 0, already: 1, skipped: 0 })).toBe("No show was added. You already follow 1 of them.");
  expect(imported({ added: 3, already: 0, skipped: 2 })).toBe("3 shows added. 2 lines aren't shows.");
});

// Following

test("with no show yet it asks for one, and shows it once it is followed", async ({ page }) => {
  await open(page, NONE);
  await expect(title(page)).toHaveText("Add a show");
  await expect(page.getByRole("searchbox")).toHaveCount(0);
  await expect(button(page, "Save my list…")).toHaveCount(0);
  await expect(page.getByText("straight from each show's own server")).toBeVisible();

  await setReply(page, "podcasts_follow", { show: BREAD, already: false });
  const address = page.getByRole("textbox", { name: "Address of the show's feed" });
  await address.fill("bread.example/feed");
  await tell(page, VIEW);
  await address.press("Enter");
  await expect(title(page)).toHaveText("Bread at home");
  await expect(title(page)).toBeFocused();
  expect(await asked(page, "podcasts_follow")).toEqual([{ address: "bread.example/feed" }]);
  await expect.poll(async () => (await asked(page, "podcasts_list")).at(-1)).toEqual({ which: { show: BREAD }, many: 100 });
});

test("an address that is no show is said at the field, and stays there to be put right", async ({ page }) => {
  const why = "There's no show at that address.";
  await open(page, VIEW, list([]), { podcasts_follow: { err: why } });
  await page.keyboard.press("Control+n");
  const address = page.getByRole("textbox", { name: "Address of the show's feed" });
  await expect(address).toBeFocused();
  await page.keyboard.type("bread.example");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toHaveText(why);
  await expect(address).toHaveAccessibleDescription(new RegExp(why));
  await expect(address).toHaveAttribute("aria-invalid", "true");
  await expect(address).toHaveValue("bread.example");

  await setReply(page, "podcasts_follow", { show: ROME, already: true });
  await page.keyboard.press("Enter");
  await expect(title(page)).toHaveText("Rome, slowly");
  await expect(page.getByText("You already follow this show.")).toBeVisible();

  await page.keyboard.press("Control+n");
  await expect(address).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(title(page)).toHaveText("New episodes");
});

/** Holds the answer to "Follow" back until what this gives is called. */
async function late(page: Page): Promise<() => Promise<void>> {
  await page.evaluate(() => {
    const host = window as unknown as {
      webkit: { messageHandlers: { pikko: { postMessage(m: string): Promise<unknown> } } };
      answerNow: () => void;
    };
    const { pikko } = host.webkit.messageHandlers;
    const real = pikko.postMessage;
    const now = new Promise<void>((resolve) => (host.answerNow = resolve));
    pikko.postMessage = async (m) => {
      const answer = await real(m);
      if (m.includes('"podcasts_follow"')) await now;
      return answer;
    };
  });
  return () => page.evaluate(() => (window as unknown as { answerNow: () => void }).answerNow());
}

test("an answer that comes late leaves the person where they are", async ({ page }) => {
  await open(page, VIEW, list([RYE, OVEN]), { podcasts_follow: { show: ROME, already: false } });
  let answer = await late(page);
  await button(page, "Add a show").click();
  const address = page.getByRole("textbox", { name: "Address of the show's feed" });
  await address.fill("rome.example/feed");
  await address.press("Enter");
  await expect(button(page, "Looking…")).toBeVisible();
  await page.getByRole("navigation").getByRole("button", { name: "Bread at home" }).click();
  const oven = button(page, "A cold oven");
  await oven.focus();
  await answer();
  await expect(page.getByText("You now follow Rome, slowly.")).toBeVisible();
  await expect(title(page)).toHaveText("Bread at home");
  await expect(oven).toBeFocused();

  await setReply(page, "podcasts_follow", { err: "There's no show at that address." });
  answer = await late(page);
  await page.keyboard.press("Control+n");
  await expect(address).toBeFocused();
  await page.keyboard.type("oven.example");
  await page.keyboard.press("Enter");
  await expect(button(page, "Looking…")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(title(page)).toHaveText("New episodes");
  await answer();
  await expect(page.getByRole("alert")).toHaveText("oven.example wasn't added. There's no show at that address.");
  await expect(title(page)).toHaveText("New episodes");
});

test("a list of shows is opened and saved, and it says what came of it", async ({ page }) => {
  await open(page, NONE, list([]), { podcasts_import: null });
  const said = page.getByRole("region", { name: "Add a show" }).getByRole("status");
  await button(page, "Open a list…").click();
  await expect.poll(() => asked(page, "podcasts_import")).toHaveLength(1);
  await expect(said).toBeEmpty();

  // The shows are there before the answer is.
  await tell(page, VIEW);
  await setReply(page, "podcasts_import", { added: 2, already: 1, skipped: 0 });
  await button(page, "Open a list…").click();
  await expect(said).toHaveText("2 shows added. You already follow 1 of them.");

  await setReply(page, "podcasts_export", true);
  await button(page, "Save my list…").click();
  await expect(said).toHaveText("Your list is saved.");
  await setReply(page, "podcasts_export", { err: "The list couldn't be saved." });
  await button(page, "Save my list…").click();
  await expect(said).toHaveText("The list couldn't be saved.");
});

test("a show that is unfollowed can be put back, for ten seconds", async ({ page }) => {
  await page.clock.install();
  await open(page);
  const unfollow = async () => {
    await page.getByRole("navigation").getByRole("button", { name: "Bread at home" }).click();
    await button(page, "Unfollow").click();
    await expect(page.getByText("You no longer follow Bread at home.")).toBeVisible();
    await expect(title(page)).toHaveText("New episodes");
  };
  await unfollow();
  await expect.poll(() => asked(page, "podcasts_unfollow")).toEqual([{ show: BREAD }]);
  await button(page, "Undo").click();
  await expect(title(page)).toHaveText("Bread at home");
  await expect(button(page, "Undo")).toHaveCount(0);

  await unfollow();
  await page.keyboard.press("Control+z");
  await expect.poll(() => asked(page, "podcasts_restore")).toEqual([{ show: BREAD }, { show: BREAD }]);

  await unfollow();
  await page.clock.runFor(9_000);
  await expect(button(page, "Undo")).toBeVisible();
  await page.clock.runFor(1_500);
  await expect(button(page, "Undo")).toHaveCount(0);
});

// The lists

test("the shows, the new episodes, and one show with what it says about itself", async ({ page }) => {
  await open(page);
  const nav = page.getByRole("navigation", { name: "Your shows" });
  await expect(nav.getByRole("listitem")).toHaveText(["New episodes2", "Downloads", "BBread at home2 new", "RRome, slowly"]);
  await expect(nav.getByRole("button", { name: /^New episodes/ })).toHaveAttribute("aria-current", "true");
  expect(await asked(page, "podcasts_list")).toEqual([{ which: "new", many: 100 }]);
  await expect(rows(page).first()).toContainText("Bread at home · 1 h");

  await setReply(
    page,
    "podcasts_list",
    list([RYE, OVEN, episode("salt", "", { played: true }), episode("soup", "Soup", { length_s: null, position_s: 65 })], {
      about: { author: "Ana Baker", text: "Loaves, <b>slowly</b>.", problem: "Its server hasn't answered since Monday." },
    }),
  );
  await nav.getByRole("button", { name: "Bread at home" }).click();
  await expect(title(page)).toHaveText("Bread at home");
  await expect(page.getByText("Ana Baker")).toBeVisible();
  await expect(page.getByText("Its server hasn't answered since Monday.")).toBeVisible();
  await button(page, "About this show").click();
  await expect(button(page, "About this show")).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByText("Loaves, <b>slowly</b>.")).toBeVisible();
  await expect(rows(page).locator(".facts")).toHaveText(["New1 h", "30 min left", "Played", "Stopped at 1:05"]);
  await expect(button(page, "Untitled episode")).toBeVisible();
});

test("a list is asked for again when shows change, not when only the player does", async ({ page }) => {
  await open(page);
  await expect(rows(page)).toHaveCount(2);
  await plays(page);
  await expect(player(page)).toBeVisible();
  expect(await asked(page, "podcasts_list")).toHaveLength(1);
  await setReply(page, "podcasts_list", list([RYE]));
  await tell(page, { ...VIEW, revision: 2 });
  await expect(rows(page)).toHaveCount(1);
});

test("what a feed says is drawn as text", async ({ page }) => {
  const markup = '<img src="x" onerror="document.title = \'ran\'">';
  await open(page, { ...VIEW, shows: [{ id: BREAD, name: markup, art: null, new: 0 }] }, list([episode("rye", markup)]), { podcasts_about: markup });
  await rows(page).getByRole("button", { name: markup, exact: true }).click();
  await expect(rows(page).locator(".about p")).toHaveText(markup);
  await expect(page.locator("img")).toHaveCount(0);
  expect(await page.title()).toBe("Podcasts");
});

test("an episode opens to what it is about, and is marked as played", async ({ page }) => {
  await open(page, VIEW, list([OVEN]), { podcasts_about: "Why it works.\nAnd when." });
  const name = button(page, "A cold oven");
  await expect(name).toHaveAttribute("aria-expanded", "false");
  await name.focus();
  await page.keyboard.press("Enter");
  await expect(name).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByText("Why it works.")).toBeVisible();
  expect(await asked(page, "podcasts_about")).toEqual([{ show: BREAD, episode: "oven" }]);

  await page.keyboard.press("Tab");
  await expect(button(page, "Mark as played")).toBeFocused();
  await setReply(page, "podcasts_list", list([]));
  await page.keyboard.press("Enter");
  await expect.poll(() => asked(page, "podcasts_set_played")).toEqual([{ show: BREAD, episode: "oven", played: true }]);
  // Its row goes, and the keyboard stays in the list's page.
  await tell(page, { ...VIEW, revision: 2 });
  await expect(page.getByText("Nothing new.")).toBeVisible();
  await expect(title(page)).toBeFocused();
});

test("the new list is cleared", async ({ page }) => {
  await open(page);
  await button(page, "Clear this list").click();
  await expect.poll(() => asked(page, "podcasts_clear_new")).toHaveLength(1);
  await setReply(page, "podcasts_list", list([]));
  await tell(page, { ...VIEW, revision: 2, new: 0 });
  await expect(page.getByText("Nothing new. Choose a show to see all its episodes.")).toBeVisible();
  await expect(button(page, "Clear this list")).toHaveCount(0);
});

test("search finds shows and episodes, and an empty field goes back", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Control+f");
  const search = page.getByRole("searchbox", { name: "Search your shows and their episodes" });
  await expect(search).toBeFocused();
  await setReply(page, "podcasts_list", list([OVEN], { shows: [ROME] }));
  await page.keyboard.type("ro");
  await expect(title(page)).toHaveText("Found");
  await expect(page.getByRole("list", { name: "Shows" }).getByRole("listitem")).toHaveText(["RRome, slowly"]);
  await expect(rows(page)).toHaveCount(1);
  await expect.poll(async () => (await asked(page, "podcasts_list")).at(-1)).toEqual({ which: { search: "ro" }, many: 100 });

  await setReply(page, "podcasts_list", list([]));
  await search.fill("zebra");
  await expect(page.getByText("Nothing found. Try fewer or other words.")).toBeVisible();
  await search.fill("");
  await expect(title(page)).toHaveText("New episodes");
});

test("a long list is shown in parts, and the keyboard goes on where it grew", async ({ page }) => {
  const all = Array.from({ length: 130 }, (_, i) => episode(`e${i}`, `Part ${i + 1}`));
  await open(page, VIEW, list(all.slice(0, 100), { total: 130 }));
  await expect(rows(page)).toHaveCount(100);
  await setReply(page, "podcasts_list", list(all));
  await button(page, "Show more").focus();
  await page.keyboard.press("Enter");
  await expect(rows(page)).toHaveCount(130);
  await expect(button(page, "Part 101")).toBeFocused();
  await expect(button(page, "Show more")).toHaveCount(0);
  await expect.poll(async () => (await asked(page, "podcasts_list")).at(-1)).toEqual({ which: "new", many: 200 });
});

// Downloads

const getting = (more: Partial<PodcastsDownload> = {}): PodcastsDownload => ({
  show: BREAD,
  episode: "oven",
  on: true,
  done: 12_000_000,
  size: 48_000_000,
  problem: null,
  held: false,
  ...more,
});
const downloads = (page: Page) => page.getByRole("navigation").getByRole("button", { name: /^Downloads/ });

test("an episode is downloaded in sight, and cancelled from the same button", async ({ page }) => {
  await open(page);
  await button(page, "Download A cold oven").focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => asked(page, "podcasts_download")).toEqual([{ show: BREAD, episode: "oven" }]);
  const row = rows(page).nth(1);
  await tell(page, { ...VIEW, downloads: [getting({ on: false, done: 0, size: null })] });
  await expect(row).toContainText("Waiting for its turn");
  await tell(page, { ...VIEW, downloads: [getting({ size: null })] });
  await expect(row).toContainText("12 MB so far");
  await emitApp(page, { event: "podcasts_download", data: getting({ done: 24_000_000 }) });
  await expect(row).toContainText("24 MB of 48 MB");
  await expect(row.getByRole("progressbar", { name: "Download of A cold oven" })).toHaveJSProperty("position", 0.5);
  expect(await asked(page, "podcasts_list")).toHaveLength(1);

  await expect(button(page, "Cancel the download of A cold oven")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect.poll(() => asked(page, "podcasts_remove_download")).toEqual([{ show: BREAD, episode: "oven" }]);
  await tell(page, VIEW);
  await expect(button(page, "Download A cold oven")).toBeFocused();
});

test("a download that stopped says why, and is tried again", async ({ page }) => {
  const problem = "This episode isn't on the show's server any more.";
  await open(page, { ...VIEW, downloads: [getting()] });
  const row = rows(page).nth(1);
  await expect(row.getByRole("status")).toBeEmpty();
  await tell(page, { ...VIEW, downloads: [getting({ on: false, problem })] });
  await expect(row.getByRole("status")).toHaveText(problem);
  await expect(row.getByRole("progressbar")).toHaveCount(0);
  await button(page, "Try again to download A cold oven").click();
  await expect.poll(() => asked(page, "podcasts_download")).toEqual([{ show: BREAD, episode: "oven" }]);
});

test("a download that may cost money waits until the person asks", async ({ page }) => {
  const problem = "It waits, as you may pay for what this connection uses.";
  const held = getting({ on: false, done: 0, size: null, problem, held: true });
  await open(page, { ...VIEW, downloads: [held] });
  const row = rows(page).nth(1);
  await expect(row.getByRole("status")).toHaveText(problem);
  await expect(row.locator(".error")).toHaveCount(0);
  await expect(row.getByRole("button", { name: /^Try again/ })).toHaveCount(0);
  await button(page, "Download A cold oven now").click();
  await expect.poll(() => asked(page, "podcasts_download")).toEqual([{ show: BREAD, episode: "oven" }]);
});

test("an episode this computer can't play says so before it is downloaded", async ({ page }) => {
  await open(page, VIEW, list([episode("salt", "Salt", { can_play: false })]));
  await expect(rows(page)).toContainText("Can't be played on this computer");
  const get = button(page, "Download Salt");
  await get.click();
  const asks = page.getByRole("alertdialog", { name: "Download Salt?" });
  await expect(asks).toContainText("This computer can't play this kind of episode.");
  await expect(asks.getByRole("button", { name: "Don't download" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(asks).toHaveCount(0);
  await expect(get).toBeFocused();
  expect(await asked(page, "podcasts_download")).toEqual([]);
  await get.click();
  await asks.getByRole("button", { name: "Download anyway" }).click();
  await expect.poll(() => asked(page, "podcasts_download")).toEqual([{ show: BREAD, episode: "salt" }]);
});

test("the downloads are listed with their space, and deleting one asks first", async ({ page }) => {
  await open(page, { ...VIEW, space: 48_000_000 }, list([episode("salt", "Salt", { bytes: 48_000_000 })]));
  await expect(downloads(page)).toContainText("48 MB");
  await downloads(page).click();
  await expect(title(page)).toHaveText("Downloads");
  await expect.poll(async () => (await asked(page, "podcasts_list")).at(-1)).toEqual({ which: "downloads", many: 100 });
  await expect(page.getByText("48 MB on this computer")).toBeVisible();
  await expect(rows(page)).toContainText("Bread at home · 1 h · Downloaded, 48 MB");

  const bin = button(page, "Delete the download of Salt");
  await bin.click();
  const asks = page.getByRole("alertdialog", { name: "Delete the download of Salt?" });
  await expect(asks.getByRole("button", { name: "Keep it" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(asks).toHaveCount(0);
  await expect(bin).toBeFocused();
  expect(await asked(page, "podcasts_remove_download")).toEqual([]);
  await page.keyboard.press("Enter");
  await asks.getByRole("button", { name: "Delete it" }).click();
  await expect.poll(() => asked(page, "podcasts_remove_download")).toEqual([{ show: BREAD, episode: "salt" }]);
  await setReply(page, "podcasts_list", list([]));
  await tell(page, { ...VIEW, revision: 2 });
  await expect(page.getByText("Nothing is downloaded.")).toBeVisible();
  await expect(title(page)).toBeFocused();
});

test("how long played downloads are kept is chosen", async ({ page }) => {
  await open(page, { ...VIEW, keep_days: 14 });
  await downloads(page).click();
  const keep = page.getByRole("combobox", { name: "Delete played ones" });
  await expect(keep.locator("option:checked")).toHaveText("14 days after download");
  await keep.selectOption("1 week after download");
  await tell(page, VIEW);
  await expect(keep.locator("option")).toHaveCount(4);
  await keep.selectOption("Never");
  await expect.poll(() => asked(page, "podcasts_keep_days")).toEqual([{ days: 7 }, { days: null }]);
  await setReply(page, "podcasts_keep_days", { err: "Couldn't save: the disk is full." });
  await keep.selectOption("1 month after download");
  await expect(page.getByRole("alert")).toHaveText("Couldn't save: the disk is full.");
  await expect(keep.locator("option:checked")).toHaveText("1 week after download");
});

// The player

test("an episode is played, held, moved and sped up", async ({ page }) => {
  await open(page);
  await button(page, "Play A cold oven").click();
  await expect.poll(() => asked(page, "podcasts_play")).toEqual([{ show: BREAD, episode: "oven" }]);
  await plays(page, { play: "waiting", episode: "oven", title: "A cold oven" });
  await expect(player(page).getByRole("status")).toHaveText(/Loading/);
  await plays(page, { episode: "oven", title: "A cold oven" });
  await expect(player(page).getByRole("status")).toBeEmpty();
  await button(page, "Pause A cold oven").click();
  await player(page).getByRole("button", { name: "Pause", exact: true }).click();
  await expect.poll(() => asked(page, "podcasts_pause")).toHaveLength(2);
  await plays(page, { play: "paused" });
  await player(page).getByRole("button", { name: "Play", exact: true }).click();
  await expect.poll(() => asked(page, "podcasts_resume")).toHaveLength(1);

  await button(page, "Back 15 seconds").click();
  await button(page, "Forward 30 seconds").click();
  await expect.poll(() => asked(page, "podcasts_skip")).toEqual([{ seconds: -15 }, { seconds: 30 }]);
  const place = page.getByRole("slider", { name: "Place in the episode" });
  await expect(place).toHaveAttribute("aria-valuetext", "10 minutes of 1 hour");
  await place.press("ArrowRight");
  await expect.poll(() => asked(page, "podcasts_seek")).toEqual([{ seconds: 601 }]);
  await page.getByRole("combobox", { name: "Speed" }).selectOption("1.5×");
  await expect.poll(() => asked(page, "podcasts_speed")).toEqual([{ percent: 150 }]);
  await page.getByRole("combobox", { name: "Stop after" }).selectOption("15 minutes");
  await expect.poll(() => asked(page, "podcasts_sleep")).toEqual([{ minutes: 15 }]);
});

test("Space plays and holds, but not twice when a button has the keyboard", async ({ page }) => {
  await open(page, { ...VIEW, player: { ...PLAYER, play: "paused" } });
  await expect(player(page)).toBeVisible();
  await page.keyboard.press("Space");
  await expect.poll(() => asked(page, "podcasts_resume")).toHaveLength(1);
  await plays(page);
  await page.keyboard.press("Space");
  await expect.poll(() => asked(page, "podcasts_pause")).toHaveLength(1);
  await button(page, "Forward 30 seconds").focus();
  await page.keyboard.press("Space");
  await expect.poll(() => asked(page, "podcasts_skip")).toHaveLength(1);
  expect(await asked(page, "podcasts_pause")).toHaveLength(1);
});

test("the place goes on by itself at the speed that is set, without asking, and not while hidden", async ({ page }) => {
  await page.clock.install();
  await open(page, { ...VIEW, player: { ...PLAYER, speed: 150, sleep_s: 600 } });
  await expect(player(page)).toContainText("10:00");
  await page.clock.pauseAt(Date.now() + 60_000);
  await plays(page, { speed: 150, sleep_s: 600 });
  await page.clock.runFor(20_000);
  await expect(player(page)).toContainText("10:30");
  await page.clock.runFor(100_000);
  await expect(page.getByRole("combobox", { name: "Stop after" })).toHaveValue("-1");
  await expect(page.getByRole("combobox", { name: "Stop after" }).locator("option:checked")).toHaveText("8 min");
  expect(await asked(page, "podcasts_state")).toHaveLength(1);

  const hide = (hidden: boolean) =>
    page.evaluate((h) => {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => h });
      document.dispatchEvent(new Event("visibilitychange"));
    }, hidden);
  await hide(true);
  await page.clock.runFor(20_000);
  await expect(player(page)).toContainText("13:00");
  await setReply(page, "podcasts_state", { ...VIEW, player: { ...PLAYER, position_s: 900 } });
  await hide(false);
  await expect(player(page)).toContainText("15:00");
});

test("a problem is said in words, with what to do", async ({ page }) => {
  await open(page, { ...VIEW, player: { ...PLAYER, play: "paused", problem: "The show's server didn't answer. Try again in a while." } });
  await expect(player(page).getByRole("alert")).toHaveText("The show's server didn't answer. Try again in a while.");
  await setReply(page, "podcasts_play", { err: "That episode isn't there any more." });
  await button(page, "Play A cold oven").click();
  await expect(page.getByText("That episode isn't there any more.")).toHaveRole("alert");
});

test("when its folder can't be read it says so, and tries again", async ({ page }) => {
  await open(page, { err: "Podcasts can't open its folder." });
  await expect(page.getByRole("alert")).toHaveText("Podcasts can't open its folder.");
  await setReply(page, "podcasts_state", VIEW);
  await button(page, "Try again").click();
  await expect(title(page)).toHaveText("New episodes");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

// The window

test("it opens where it was left, unless that show is gone", async ({ page }) => {
  await open(page);
  await page.getByRole("navigation").getByRole("button", { name: "Rome, slowly" }).click();
  await expect.poll(() => asked(page, "app_save_state")).toEqual([{ state: JSON.stringify({ show: ROME }) }]);
  await open(page, VIEW, list([]), { app_ready: { state: JSON.stringify({ show: ROME }), launch: null } });
  await expect(title(page)).toHaveText("Rome, slowly");
  await expect(page.getByText("This show has no episodes yet.")).toBeVisible();
  await tell(page, { ...VIEW, shows: VIEW.shows.slice(0, 1) });
  await expect(title(page)).toHaveText("New episodes");
});

test("in a small window everything is there, with the player in sight", async ({ page }) => {
  await open(page, { ...VIEW, player: PLAYER });
  await page.setViewportSize({ width: 480, height: 320 });
  for (const name of ["Back 15 seconds", "Pause", "Forward 30 seconds"]) {
    await expect(player(page).getByRole("button", { name, exact: true })).toBeInViewport({ ratio: 1 });
  }
  await button(page, "Play A cold oven").scrollIntoViewIfNeeded();
  await button(page, "Play A cold oven").click();
  await expect.poll(() => asked(page, "podcasts_play")).toHaveLength(1);
  expect(await page.evaluate(() => document.querySelector(".podcasts")!.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
});
