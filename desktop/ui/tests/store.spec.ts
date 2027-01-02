// The App store, a white window: Today, Games, Apps, Events, Charts and Library, an app's
// page, and one search. Every answer comes from the host, here
// src/lib/mock-appbridge.ts with canned replies (the real one is Rust,
// desktop/apps/store). Every app, number and picture below is made up for
// these tests and ships nowhere. 1000 x 680 is the window's size; the tall
// ones show a whole page in one golden.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { appCalls, emitApp, mountApp, setReply } from "./harness";
import { scene } from "./store-scenes";

test.use({ locale: "en-GB", timezoneId: "UTC" });

const REACH = { offline: false, snap_down: false, failed: [], offline_line: null, snap_line: null };
const OLD = "The store can't be reached right now. Showing the last list.";
const OFFLINE = "You're offline. Showing what's on this computer.";

const picture = (name: string) => ({ src: `/demo/${name}.svg`, caption: "", width: 1600, height: 960 });

const entry = (name: string, summary: string, art: string, over: Record<string, unknown> = {}) => ({
  source: "flatpak",
  source_label: "Flathub",
  id: `org.example.${name.replace(/\W/g, "")}`,
  name,
  summary,
  icon: `/demo/${art}.svg`,
  verified: false,
  size_text: "",
  ...over,
});
const HARBOUR = entry("Little Harbour", "Fish, trade, sail home", "harbour", { verified: true, size_text: "64 MB" });
const STARS = entry("Star map", "See tonight's sky", "stars");
const COOK = entry("Home cook", "Keep and scale recipes", "kitchen");
const DRIFT = entry("Sunset Drift", "Fast roads, slow evenings", "drift");
const CHESS = entry("Quiet Chess", "One good game a day", "chess");
const TOWN = entry("Block Town", "Build a town street by street", "town");
const PAINT = entry("Colour Room", "Paint with real brushes", "paint");
const PHOTO = entry("Photo editor", "Crop, colour and fix photos", "photo");
const TYPING = entry("Typing tutor", "Learn to type faster", "typing");
const SNAP = entry("Picture viewer", "Look through your pictures", "town", { source: "snap", source_label: "Snap Store", id: "picture-viewer", size_text: "41 MB" });
const HARBOUR_APT = { ...HARBOUR, source: "apt", source_label: "Ubuntu", id: "little-harbour", verified: false, size_text: "" };
const LONG = "An app with a very long name that goes on and on, far past the end of any row it could be shown in, and then some more";

const card = (e: ReturnType<typeof entry>, art: string | null) => ({ ...e, picture: art ? picture(art) : null });
const have = (e: ReturnType<typeof entry>, can_open = true) => ({ source: e.source, source_label: e.source_label, id: e.id, name: e.name, icon: e.icon, can_open });
/** A version of an app, `days` before Christmas Day 2026. */
const CHRISTMAS = Date.UTC(2026, 11, 25) / 1000;
const version = (e: ReturnType<typeof entry>, number: string, days: number, line: string, art: string | null = null, more: string[] = []) => ({
  ...card(e, art),
  version: number,
  date_unix: CHRISTMAS - days * 86_400,
  week: days <= 7,
  line,
  notes: [{ kind: "text", text: "Changes:" }, ...[line, ...more].map((text) => ({ kind: "item", text }))],
});
const INSTALLED = { apps: [have(STARS), have(COOK), have(SNAP, false)], failed: [], saved: [], web_apps: [], ready_apps: [] };
const UPDATE = { source: "flatpak", source_label: "Flathub", id: COOK.id, name: COOK.name, icon: COOK.icon, version: "3.2", notes: [{ kind: "text", text: "Scales a recipe with one press." }] };
const TODAY = {
  ...REACH,
  day: "2026-12-25",
  old_line: null,
  app_of_the_day: card(HARBOUR, "harbour"),
  picks: [card(STARS, "stars"), card(COOK, "kitchen"), card(DRIFT, "drift"), card(CHESS, "chess"), card(TOWN, null)],
  news: [version(TOWN, "4.0", 0, "Trams, and people who take them"), version(DRIFT, "2.6", 1, "Six new roads, all after dark"), version(CHESS, "v1.9.2", 3, "Puzzles of three moves")],
  featured: [SNAP],
};
const PAGE = {
  ...HARBOUR,
  publisher: "Example makers",
  version: "3.2",
  updated_unix: 1_766_016_000,
  license: "GPL-3.0-or-later",
  description: [
    { kind: "text", text: "Catch fish in the morning, trade them at noon, and be home before dark." },
    { kind: "item", text: "Twelve harbours" },
    { kind: "item", text: "Weather that matters" },
    { kind: "text", text: "Your boat is kept between visits." },
  ],
  releases: [
    { version: "3.2", date_unix: 1_766_016_000, notes: [{ kind: "text", text: "Starts faster, and keeps your place when you come back." }] },
    { version: "3.1", date_unix: 1_763_000_000, notes: [{ kind: "item", text: "A new harbour" }] },
  ],
  picture_count: 3,
  category: "game",
};
const DETAIL = {
  source: "flatpak",
  source_label: "Flathub",
  id: HARBOUR.id,
  name: HARBOUR.name,
  download_text: "64 MB",
  installed_text: "210 MB",
  permissions: [
    { words: "Can see and change the files in your Pictures folder", level: "notice" },
    { words: "Can use the internet", level: "info" },
  ],
  // As the helper answers a Flatpak (pikko_appsrc::answers_in_words).
  answers: [
    { what: "See your files", answer: "Some of your folders", level: "notice" },
    { what: "Use the internet", answer: "Yes", level: "info" },
    { what: "Use your camera", answer: "Asks each time", level: "info" },
    { what: "Use your microphone", answer: "No", level: "info" },
    { what: "See your other windows", answer: "No", level: "info" },
    { what: "Run programs outside its sandbox", answer: "No", level: "info" },
  ],
  needs_snap_service: false,
  steps: [],
};
/** The popular apps of every kind, on Apps. */
const POPULAR = {
  category: "popular",
  old_line: null,
  cards: [card(PAINT, "paint"), card(COOK, "kitchen"), card(STARS, "stars")],
  news: [version(PHOTO, "3.4", 1, "Straighten a photo with one press"), version(COOK, "3.2", 6, "Scales a recipe with one press"), version(TYPING, "5.1", 12, "Lessons for eight more keyboards")],
  apps: [PAINT, COOK, STARS, PHOTO, TYPING],
};
const charted = (e: ReturnType<typeof entry>, installs: number) => ({ ...e, installs });
const rated = (e: ReturnType<typeof entry>, average: number, count: number) => ({ ...e, rating: { average, count } });
const CHARTS = {
  old_line: null,
  installed: [charted(HARBOUR, 1430), charted(DRIFT, 980), charted(TOWN, 760), charted(CHESS, 615)],
  rated: [rated(HARBOUR, 4.8, 357), rated(CHESS, 4.68, 153), rated(TOWN, 4.5, 1190), rated(DRIFT, 3.4, 45)],
};
const EVENTS = {
  old_line: null,
  events: [
    version(TOWN, "4.0", 0, "Trams, and people who take them", "town"),
    version(DRIFT, "2.6", 1, "Six new roads, all after dark", "drift", ["The radio remembers its station", "Rain is louder under trees"]),
    version(PHOTO, "3.4", 1, "Straighten a photo with one press", "photo"),
    version(CHESS, "v1.9.2", 3, "Puzzles of three moves"),
    version(HARBOUR, "3.2", 7, "Starts faster, and keeps your place when you come back", "harbour"),
    version(STARS, "4.1", 9, "Follow comets, and see the sky from the Moon", "stars"),
    version(TYPING, "5.1", 12, "Lessons for eight more keyboards"),
  ],
  collections: [],
};
const REPLIES: Record<string, unknown> = {
  store_refresh: REACH,
  store_installed: INSTALLED,
  store_made_apps: { apps: [] },
  store_today: TODAY,
  // Two of these are on Today already.
  store_picked: { apps: [PAINT, DRIFT, PHOTO, CHESS, TYPING] },
  store_updates: { apps: [], unsure: false },
  store_category: {
    category: "game",
    old_line: null,
    cards: [card(HARBOUR, "harbour"), card(DRIFT, "drift"), card(CHESS, "chess")],
    news: [version(TOWN, "4.0", 0, "Trams, and people who take them"), version(DRIFT, "2.6", 1, "Six new roads, all after dark"), version(CHESS, "v1.9.2", 3, "Puzzles of three moves")],
    apps: [HARBOUR, DRIFT, CHESS, TOWN, STARS],
  },
  store_charts: CHARTS,
  store_events: EVENTS,
  store_rating: { rating: { average: 4.8, count: 1430 } },
  store_search: { ...REACH, rows: [{ default: HARBOUR, others: [HARBOUR_APT] }, { default: SNAP, others: [] }] },
  store_page: PAGE,
  store_pictures: { pictures: [picture("harbour"), { ...picture("stars"), caption: "The harbour at night" }, picture("town")] },
  store_detail: DETAIL,
  store_install: { state: "waiting", message: "" },
  store_update: { state: "waiting", message: "" },
  store_remove: { state: "waiting", message: "" },
  store_open: { opened: true },
};

const WHITE = "rgb(255, 255, 255)";
const INK = "rgb(18, 21, 28)";
const BRAND = "rgb(31, 79, 196)";
const CHOSEN = "rgb(231, 238, 252)";
const WORKING = "rgb(23, 138, 108)";
const NEEDS_YOU = "rgb(229, 72, 77)";

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

/** Opens the store on Christmas Day 2026, with these answers over the usual. */
async function store(page: Page, over: Record<string, unknown> = {}, size?: { width: number; height: number }) {
  await page.clock.setFixedTime(new Date("2026-12-25T10:00:00Z"));
  await page.route("**/demo/*.svg", (route) => {
    const name = /demo\/(\w+)\.svg/.exec(route.request().url())?.[1] ?? "";
    return route.fulfill({ contentType: "image/svg+xml", body: scene(name) });
  });
  await mountApp(page, "store", { replies: { ...REPLIES, ...over }, size });
  await expect(page.getByText("Getting the app list…")).toHaveCount(0);
  // No hover over what is checked or drawn.
  await page.mouse.move(0, 0);
}

const tab = (page: Page, name: string | RegExp) => page.getByRole("tab", { name });
const heading = (page: Page, name: string | RegExp) => page.getByRole("heading", { level: 1, name });
const calls = async (page: Page, name: string) => (await appCalls(page)).filter((c) => c.call === name);
/** Every picture on the page has loaded, for the goldens. */
const drawn = (page: Page) => expect.poll(() => page.evaluate(() => [...document.images].every((i) => i.complete))).toBe(true);
const settle = (page: Page, data: Record<string, unknown>) => emitApp(page, { event: "settled", data });

async function search(page: Page) {
  await page.getByRole("searchbox", { name: "Search for apps" }).fill("harbour");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("list", { name: "Results" }).locator(":scope > li")).toHaveCount(2);
}

/** Little Harbour's page, from the search (so it has two sources). */
async function harbour(page: Page, over: Record<string, unknown> = {}, size?: { width: number; height: number }) {
  await store(page, over, size);
  await search(page);
  await page.getByRole("list", { name: "Results" }).getByRole("button", { name: /^Little Harbour/ }).first().click();
  await expect(page.getByRole("list", { name: "What it can do" })).toBeVisible();
  await page.mouse.move(0, 0);
}

test("Today: the app of the day, the week's picks, picks for you and the Snap Store's", async ({ page }) => {
  await store(page, {}, { width: 1000, height: 1300 });
  await expect(heading(page, /^Friday,? 25 December$/)).toBeVisible();
  const first = page.getByRole("button", { name: /^App of the day/ });
  await expect(first).toContainText("Little Harbour");
  await expect(page.getByRole("button", { name: /^This week's pick/ })).toHaveCount(2);
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["More picks this week", "New versions", "Picked for you", "From the Snap Store"]);
  await expect(page.getByText("The list is never sent anywhere.")).toBeVisible();
  // Not the ones already shown above.
  const mine = page.getByRole("list", { name: "Picked for you" });
  await expect(mine.locator(".row-name")).toHaveText(["Colour Room", "Photo editor", "Typing tutor"]);
  await expect(mine.getByRole("button", { name: "Install Colour Room" })).toBeVisible();
  // Nothing that isn't built, or that nobody measured, is promised.
  await expect(page.getByRole("tab")).toHaveText(["Today", "Games", "Apps", "Events", "Charts", "Library"]);
  await expect(page.locator(".body")).not.toContainText(/rating|review|remind|chart|installs this week|\$|£|€/i);
  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await expect(page).toHaveScreenshot("store-today.png");
});

test("words on a card can be read on a white picture, and the shade has no edge", async ({ page }) => {
  await store(page, {
    store_today: { ...TODAY, app_of_the_day: card(HARBOUR, "white"), picks: [card(STARS, "white"), card({ ...COOK, name: LONG, summary: LONG }, "white")] },
  });
  await drawn(page);
  const cards = page.locator(".hero .card");
  await expect(cards).toHaveCount(3);
  const tops = await cards.evaluateAll((all) => all.map((el) => el.querySelector(".card-label")!.getBoundingClientRect().top - el.getBoundingClientRect().top));
  // What is really drawn, without the words: one line of pixels down the middle.
  await page.locator(".card-words > *").evaluateAll((all) => all.forEach((el) => ((el as HTMLElement).style.visibility = "hidden")));
  for (const [i, top] of tops.entries()) {
    const shot = (await cards.nth(i).screenshot()).toString("base64");
    const greys = await page.evaluate(async (b64) => {
      const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
      const c = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d")!;
      c.drawImage(bitmap, 0, 0);
      const d = c.getImageData(Math.floor(bitmap.width / 2), 0, 1, bitmap.height).data;
      return Array.from({ length: bitmap.height }, (_, y) => [d[y * 4]!, d[y * 4 + 1]!, d[y * 4 + 2]!]);
    }, shot);
    const light = (v: number) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4);
    const contrast = greys.map(([r, g, b]) => 1.05 / (0.2126 * light(r!) + 0.7152 * light(g!) + 0.0722 * light(b!) + 0.05));
    // The edge and the round corners aside.
    const words = contrast.slice(Math.floor(top), -3);
    expect(words.length).toBeGreaterThan(40);
    expect(Math.min(...words), `card ${i}`).toBeGreaterThan(4.5);
    // It starts at the picture's own white, and no line is a step from the last.
    expect(greys[3]![0]).toBeGreaterThan(240);
    const steps = greys.slice(3, -3).map((g, y, all) => (y === 0 ? 0 : Math.abs(g[0]! - all[y - 1]![0]!)));
    expect(Math.max(...steps), `card ${i}`).toBeLessThanOrEqual(4);
  }
});

test("offline with a saved copy: the last list, and a line that says so", async ({ page }) => {
  await store(page, { store_today: { ...TODAY, offline: true, offline_line: OFFLINE, old_line: OLD }, store_updates: { apps: [], unsure: true } });
  await expect(page.getByText(OFFLINE)).toBeVisible();
  await expect(page.getByText(OLD)).toBeVisible();
  await expect(page.getByRole("button", { name: /^App of the day/ })).toBeVisible();
  // It couldn't look, so it doesn't say everything is up to date.
  await tab(page, "Library").click();
  await expect(page.getByText("Some apps couldn't be checked for updates right now.")).toBeVisible();
  await expect(page.getByText(/up to date/)).toHaveCount(0);
});

test("offline with nothing saved: why, and Try again; no empty parts", async ({ page }) => {
  const no = { err: "You're offline." };
  await store(page, { store_today: no, store_picked: no, store_updates: no, store_category: no });
  await expect(page.getByRole("alert")).toHaveText("You're offline.");
  await expect(page.getByRole("heading", { level: 2 })).toHaveCount(0);
  await expect(page).toHaveScreenshot("store-offline.png");
  await setReply(page, "store_today", TODAY);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("button", { name: /^App of the day/ })).toBeVisible();
  // A list, too.
  await tab(page, "Games").click();
  await expect(page.getByRole("alert")).toHaveText("You're offline.");
  await setReply(page, "store_category", REPLIES["store_category"]);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("list", { name: "Popular games" })).toBeVisible();
});

test("Games opens with three pictures, then the rest of Flathub's list in its order", async ({ page }) => {
  await store(page);
  await tab(page, "Games").click();
  await expect(page.locator(".hero .card-name")).toHaveText(["Little Harbour", "Sunset Drift", "Quiet Chess"]);
  await expect(page.locator(".card.big")).toHaveCount(1);
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["New versions", "More popular games"]);
  await expect(page.getByRole("list", { name: "Popular games" }).locator(".row-name")).toHaveText(["Block Town", "Star map"]);
  // One that is here opens; the others install.
  await expect(page.getByRole("button", { name: "Open Star map" })).toBeVisible();
  expect(await calls(page, "store_category")).toEqual([{ call: "store_category", args: { category: "game" } }]);
  // It is kept: coming back doesn't ask again.
  await tab(page, "Today").click();
  await tab(page, "Games").click();
  expect(await calls(page, "store_category")).toHaveLength(1);
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-games.png");
});

test("a list without pictures is only the list, and one with two fills the space", async ({ page }) => {
  const games = REPLIES["store_category"] as typeof POPULAR;
  await store(page, { store_category: { ...games, cards: [] } });
  await tab(page, "Games").click();
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["New versions", "Popular on Flathub"]);
  await expect(page.getByRole("list", { name: "Popular games" }).locator(":scope > li")).toHaveCount(5);
  await expect(page.locator(".card")).toHaveCount(0);

  await store(page, { store_category: { ...games, cards: games.cards.slice(0, 2) } });
  await tab(page, "Games").click();
  await expect(page.locator(".hero .card")).toHaveCount(2);
  const heights = await page.locator(".hero .card").evaluateAll((all) => all.map((el) => Math.round(el.getBoundingClientRect().height)));
  expect(heights[0]).toBe(heights[1]);
});

test("Picked for you needs three apps that aren't on the page yet", async ({ page }) => {
  await store(page, { store_picked: { apps: [PAINT, DRIFT, PHOTO, CHESS, HARBOUR] } });
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["More picks this week", "New versions", "From the Snap Store"]);
});

test("no row of tiles has a colour twice, and none touches its own", async ({ page }) => {
  for (const width of [500, 760, 1000, 1240, 1500, 2200]) {
    await store(page, {}, { width, height: 680 });
    await tab(page, "Apps").click();
    await expect(page.locator(".tile")).toHaveCount(12);
    const tiles = await page.locator(".tile").evaluateAll((all) =>
      all.map((el) => {
        const b = el.getBoundingClientRect();
        return { name: el.textContent, colour: getComputedStyle(el).backgroundColor, x: b.x, y: b.y, w: b.width, h: b.height, icon: el.querySelector("svg") !== null };
      }),
    );
    expect(tiles.every((t) => t.icon)).toBe(true);
    const same = tiles.flatMap((a, i) =>
      tiles.slice(i + 1).filter((b) => a.colour === b.colour && (Math.abs(a.y - b.y) < 2 || (Math.abs(a.x - b.x) < 2 && Math.abs(a.y - b.y) < a.h + 20))).map((b) => `${a.name} and ${b.name}`),
    );
    expect(same, `${width} wide`).toEqual([]);
  }
});

test("Apps: kinds as tiles, each with its list, and Back returns to the tile", async ({ page }) => {
  await store(page, { store_category: POPULAR });
  await tab(page, "Apps").click();
  await expect(page.locator(".cards .card-name")).toHaveText(["Colour Room", "Home cook", "Star map"]);
  await expect(page.getByRole("list", { name: "Popular apps" }).locator(".row-name")).toHaveText(["Photo editor", "Typing tutor"]);
  // White words on every tile are readable.
  const low = await page.locator(".tile").evaluateAll((els) =>
    els
      .map((el) => {
        const n = getComputedStyle(el).backgroundColor.match(/[\d.]+/g)!.map(Number);
        const l = n.slice(0, 3).map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
        return { name: el.textContent, ratio: 1.05 / (0.2126 * l[0]! + 0.7152 * l[1]! + 0.0722 * l[2]! + 0.05) };
      })
      .filter((t) => t.ratio < 4.5),
  );
  expect(low).toEqual([]);
  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-apps.png");

  const tile = page.getByRole("button", { name: "Create" });
  await tile.focus();
  await page.keyboard.press("Enter");
  await expect(heading(page, "Create")).toBeFocused();
  await expect(page.getByRole("list", { name: "Create" })).toBeVisible();
  expect((await calls(page, "store_category")).at(-1)).toEqual({ call: "store_category", args: { category: "graphics" } });
  await page.getByRole("button", { name: "Back" }).click();
  await expect(tile).toBeFocused();
});

test("Charts: last month's installs and the highest rated, for games or for apps", async ({ page }) => {
  await store(page, {}, { width: 1000, height: 680 });
  // Nothing is asked for before the page is opened.
  expect(await calls(page, "store_charts")).toEqual([]);
  await tab(page, "Charts").click();
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["Most installed last month", "Highest rated"]);
  const most = page.getByRole("list", { name: "Most installed last month" }).getByRole("listitem");
  await expect(most.locator(".row-main")).toHaveText(["1Little Harbour1,430 installs", "2Sunset Drift980 installs", "3Block Town760 installs", "4Quiet Chess615 installs"]);
  const best = page.getByRole("list", { name: "Highest rated" }).getByRole("listitem");
  await expect(best.getByRole("button", { name: "1 Little Harbour 4.8 out of 5, 357 ratings" })).toBeVisible();
  await expect(best.locator(".row-name")).toHaveText(["Little Harbour", "Quiet Chess", "Block Town", "Sunset Drift"]);
  // The stars are filled as far as the number says.
  const filled = await best.locator(".stars").evaluateAll((all) => all.map((el) => el.querySelector(".stars-on")!.getBoundingClientRect().width / el.getBoundingClientRect().width));
  [4.8, 4.68, 4.5, 3.4].forEach((n, i) => expect(filled[i]).toBeCloseTo(n / 5, 1));
  await expect(page.getByText("Open Desktop Ratings Service")).toBeVisible();
  // Not a week, and no word or sign of how an app moved.
  await expect(page.locator(".body")).not.toContainText(/week|[▲▼↑↓]/);
  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-charts.png");

  await setReply(page, "store_charts", { old_line: OLD, installed: [charted(PAINT, 1)], rated: [] });
  const kinds = page.getByRole("group", { name: "Charts of" });
  await kinds.getByRole("button", { name: "Apps" }).focus();
  await page.keyboard.press("Enter");
  await expect(kinds.getByRole("button", { name: "Apps" })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("listitem").locator(".row-main")).toHaveText(["1Colour Room1 install"]);
  await expect(page.getByText(OLD)).toBeVisible();
  // None rated often enough: no empty part.
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["Most installed last month"]);
  await kinds.getByRole("button", { name: "Games" }).click();
  await expect(most).toHaveCount(4);
  expect(await calls(page, "store_charts")).toEqual(["games", "apps"].map((kind) => ({ call: "store_charts", args: { kind } })));
});

test("Charts: Back returns to the same row of the same chart, and one install says so once", async ({ page }) => {
  await store(page);
  await tab(page, "Charts").click();
  await page.getByRole("button", { name: "Apps", exact: true }).click();
  const row = page.getByRole("list", { name: "Highest rated" }).getByRole("button", { name: /Quiet Chess/ }).first();
  await row.focus();
  await page.keyboard.press("Enter");
  await expect(heading(page, "Little Harbour")).toBeFocused();
  await page.getByRole("button", { name: "Back" }).click();
  await expect(row).toBeFocused();
  await expect(page.getByRole("button", { name: "Apps", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Install Quiet Chess" }).first().click();
  await expect(page.getByRole("status").filter({ hasText: "Waiting for your OK in the dock" })).toHaveCount(1);
});

test("Back from an app opened in Library returns to Library, on that app's row; from a search it returns to the results", async ({ page }) => {
  await store(page);
  await tab(page, "Library").click();
  const row = page.getByRole("list", { name: "Installed apps" }).getByRole("button", { name: /^Home cook/ });
  await row.focus();
  await page.keyboard.press("Enter");
  // The canned page answers for every app, so the name on it can change; the focus is on the heading.
  await expect(page.locator("h1")).toBeFocused();
  await page.getByRole("button", { name: "Back" }).click();
  await expect(tab(page, "Library")).toHaveAttribute("aria-selected", "true");
  await expect(heading(page, "Library")).toBeVisible();
  await expect(row).toBeFocused();
  // A search result still comes back to the results.
  await search(page);
  await page.getByRole("list", { name: "Results" }).getByRole("button", { name: /^Little Harbour/ }).first().click();
  await expect(heading(page, "Little Harbour")).toBeFocused();
  await page.getByRole("button", { name: "Back" }).click();
  await expect(heading(page, "Results for “harbour”")).toBeVisible();
  await expect(page.getByRole("list", { name: "Results" })).toBeVisible();
});

test("Charts: no ratings leaves the installs, and no answer says why", async ({ page }) => {
  await store(page, { store_charts: { ...CHARTS, rated: null } });
  await tab(page, "Charts").click();
  await expect(page.getByText("Ratings can't be reached right now.")).toBeVisible();
  await expect(page.getByRole("list", { name: "Most installed last month" }).getByRole("listitem")).toHaveCount(4);
  await setReply(page, "store_charts", { err: "You're offline." });
  await page.getByRole("button", { name: "Apps", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("You're offline.");
  await setReply(page, "store_charts", CHARTS);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("list", { name: "Highest rated" })).toBeVisible();
});

for (const width of [1000, 360]) {
  test(`Charts, right to left and with long names, ${width} wide`, async ({ page }) => {
    const long = { ...DRIFT, name: LONG };
    await store(page, { store_charts: { ...CHARTS, installed: [charted(HARBOUR, 1430), charted(long, 123_456_789)], rated: [rated(HARBOUR, 3.4, 357), rated(long, 3, 123_456_789)] } }, { width, height: 680 });
    await page.evaluate(() => (document.documentElement.dir = "rtl"));
    await tab(page, "Charts").click();
    const row = page.getByRole("list", { name: "Highest rated" }).getByRole("listitem").first();
    const x = async (part: string) => (await row.locator(part).boundingBox())!;
    expect((await x(".rank")).x).toBeGreaterThan((await x(".app-icon")).x);
    // Filled from the right.
    const [all, on] = [await x(".stars"), await x(".stars-on")];
    expect(on.x + on.width).toBeCloseTo(all.x + all.width, 0);
    expect(on.width).toBeCloseTo(all.width * 0.68, 0);
    // "357 ratings", not "ratings 357": the number is drawn before its word.
    // Measured, as the picture's allowance is wider than this.
    const count = await row.locator(".star-line").getByText("357 ratings").evaluate((el) => {
      const text = el.firstChild!;
      const left = (from: number, to: number) => {
        const part = document.createRange();
        part.setStart(text, from);
        part.setEnd(text, to);
        return part.getBoundingClientRect().left;
      };
      return { number: left(0, 3), word: left(4, 11) };
    });
    expect(count.number).toBeLessThan(count.word);
    for (const part of [".body", ".top"]) {
      expect(await page.locator(part).evaluate((el) => el.scrollWidth <= el.clientWidth), part).toBe(true);
    }
    await drawn(page);
    await page.mouse.move(0, 0);
    if (width === 1000) await expect(page).toHaveScreenshot("store-charts-rtl.png");
  });
}

test("Events: new versions with their day, in their makers' words, and one opens on all its notes", async ({ page }) => {
  await store(page, {}, { width: 1000, height: 1260 });
  // Nothing is asked for before the page is opened.
  expect(await calls(page, "store_events")).toEqual([]);
  await tab(page, "Events").click();
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["Last 7 days", "8 to 30 days ago"]);
  await expect(page.locator(".card-day")).toHaveText(["25 December", "24 December", "24 December", "18 December", "16 December"]);
  await expect(page.locator(".card-sum").first()).toHaveText("Trams, and people who take them");
  // Without a picture it is a row, and "v1.9.2" reads as 1.9.2.
  const rows = page.getByRole("list", { name: "Last 7 days", exact: true });
  await expect(rows.locator(".row-main")).toHaveText(["Quiet Chess 1.9.2Puzzles of three moves22 December"]);
  // Nothing that a new version doesn't have.
  await expect(page.locator(".body")).not.toContainText(/remind|until|starts in|coming up|on now|time left|Changes:/i);
  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-events.png");

  const one = page.getByRole("button", { name: /^24 December New version Sunset Drift 2\.6/ });
  await one.focus();
  await page.keyboard.press("Enter");
  await expect(heading(page, "Sunset Drift 2.6")).toBeFocused();
  await expect(page.locator(".card-day")).toHaveText("24 December 2026");
  await expect(page.locator(".blocks li")).toHaveText(["Six new roads, all after dark", "The radio remembers its station", "Rain is louder under trees"]);
  await expect(page.getByRole("button", { name: "Install Sunset Drift" })).toHaveCount(1);
  expect(await serious(page)).toEqual([]);
  await page.setViewportSize({ width: 1000, height: 680 });
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-event.png");
  await page.getByRole("button", { name: "Back" }).press("Enter");
  await expect(one).toBeFocused();
  // Opening one asks for nothing, and coming back doesn't ask again.
  expect(await calls(page, "store_events")).toEqual([{ call: "store_events" }]);
  expect(await calls(page, "store_pictures")).toEqual([]);
  expect(await calls(page, "store_page")).toEqual([]);
});

test("New versions: a row opens the app, All events opens Events, and one question is told once", async ({ page }) => {
  await store(page);
  for (const name of ["Today", "Games"]) {
    await tab(page, name).click();
    const list = page.getByRole("list", { name: "New versions" });
    await expect(list.locator(".row-main")).toHaveText([
      "Block Town 4.0Trams, and people who take them25 December",
      "Sunset Drift 2.6Six new roads, all after dark24 December",
      "Quiet Chess 1.9.2Puzzles of three moves22 December",
    ]);
    const row = list.getByRole("button", { name: /^Sunset Drift/ });
    await row.focus();
    await page.keyboard.press("Enter");
    await expect(page.locator("h1")).toBeFocused();
    await page.getByRole("button", { name: "Back" }).press("Enter");
    await expect(row).toBeFocused();
  }
  // Block Town has a second row on this page.
  await page.getByRole("button", { name: "Install Block Town" }).first().click();
  await expect(page.getByRole("status").filter({ hasText: "Waiting for your OK in the dock" })).toHaveCount(1);
  await page.getByRole("button", { name: "All events" }).press("Enter");
  await expect(heading(page, "Events")).toBeFocused();
  await expect(tab(page, "Events")).toHaveAttribute("aria-selected", "true");
  // None: no empty part.
  await store(page, { store_today: { ...TODAY, news: [] } });
  await expect(page.getByRole("heading", { name: "New versions" })).toHaveCount(0);
});

test("Events: offline, nothing new, and a collection of ours once there is one", async ({ page }) => {
  await store(page, { store_events: { err: "You're offline." } });
  await tab(page, "Events").click();
  await expect(page.getByRole("alert")).toHaveText("You're offline.");
  await setReply(page, "store_events", { ...EVENTS, old_line: OLD, events: EVENTS.events.slice(-1) });
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText(OLD)).toBeVisible();
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["8 to 30 days ago"]);
  await store(page, { store_events: { old_line: null, events: [], collections: [] } });
  await tab(page, "Events").click();
  await expect(page.getByText("No news from the last 30 days.")).toBeVisible();
  await expect(page.getByRole("heading", { level: 2 })).toHaveCount(0);
  await store(page, { store_events: { ...EVENTS, collections: [{ title: "Quiet games", line: "Nothing in here rushes you", apps: [CHESS, HARBOUR] }] } });
  await tab(page, "Events").click();
  await expect(page.getByRole("list", { name: "Quiet games" }).locator(".row-name")).toHaveText(["Quiet Chess", "Little Harbour"]);
});

test("Events: notes are only text, however long, and the shade holds on white", async ({ page }) => {
  const nasty = `<img src=x onerror="document.title='run'"> <a href="https://example.org">here</a> ${"on and on ".repeat(95)}`;
  const word = "x".repeat(900);
  const event = version({ ...DRIFT, name: LONG }, "2026.12.24.1-preview-of-the-long-term-support-release", 1, nasty, "white", [word, ...Array.from({ length: 18 }, () => nasty)]);
  for (const width of [1000, 360]) {
    await store(page, { store_events: { ...EVENTS, events: [event, version(TOWN, "4.0", 2, nasty)] } }, { width, height: 680 });
    await tab(page, "Events").click();
    const fits = async () => {
      for (const part of [".body", ".top"]) expect(await page.locator(part).evaluate((el) => el.scrollWidth <= el.clientWidth), `${width} ${part}`).toBe(true);
    };
    await fits();
    await page.locator(".pick .card").click();
    await expect(page.locator(".blocks li")).toHaveCount(20);
    await expect(page.locator(".blocks li").first()).toContainText("<img src=x");
    await expect(page.locator(".blocks a, .blocks img")).toHaveCount(0);
    await fits();
  }
  expect(await page.title()).not.toBe("run");
});

test("Events, right to left: the day is in the other corner, and the words keep their order", async ({ page }) => {
  await store(page, {}, { width: 1000, height: 680 });
  await page.evaluate(() => (document.documentElement.dir = "rtl"));
  await tab(page, "Events").click();
  const at = async (part: string) => (await page.locator(".pick").first().locator(part).boundingBox())!;
  const [pic, day] = [await at(".card"), await at(".card-day")];
  // 12 from the edge, and the card's own line.
  expect(pic.x + pic.width - (day.x + day.width)).toBeCloseTo(13, 0);
  // "25 December", not "December 25": measured, on a card and in a row.
  for (const line of [page.locator(".card-day").first(), page.locator(".row-meta").first()]) {
    const order = await line.evaluate((el) => {
      const node = document.createTreeWalker(el, NodeFilter.SHOW_TEXT).nextNode()!;
      const left = (from: number, to: number) => {
        const r = document.createRange();
        r.setStart(node, from);
        r.setEnd(node, to);
        return r.getBoundingClientRect().left;
      };
      return { day: left(0, 2), month: left(3, 11) };
    });
    expect(order.day).toBeLessThan(order.month);
  }
  expect(await page.locator(".body").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-events-rtl.png");
});

test.describe("west of Greenwich", () => {
  test.use({ timezoneId: "America/Los_Angeles" });
  test("a version's day is the day its maker wrote", async ({ page }) => {
    await store(page);
    await tab(page, "Events").click();
    await expect(page.locator(".card-day").first()).toHaveText("25 December");
    await harbour(page);
    await expect(page.locator(".release-head").first()).toHaveText("Version 3.2, 18 December 2025");
  });
});

test("details that don't load offer Try again, and Install works once they do", async ({ page }) => {
  await store(page, { store_detail: { err: "The store can't be reached right now." } });
  await search(page);
  await page.getByRole("list", { name: "Results" }).getByRole("button", { name: /^Little Harbour/ }).first().click();
  await expect(page.getByRole("alert")).toHaveText("The store can't be reached right now.");
  await expect(page.getByRole("button", { name: "Install", exact: true })).toHaveAttribute("aria-disabled", "true");
  // The second answer works.
  await setReply(page, "store_detail", DETAIL);
  await page.getByRole("button", { name: "Try again" }).click();
  // The button is gone, and the focus is not lost with it.
  await expect(page.getByRole("heading", { level: 2, name: "What it can do" })).toBeFocused();
  await expect(page.getByRole("list", { name: "What it can do" })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Install", exact: true })).not.toHaveAttribute("aria-disabled", "true");
  expect(await calls(page, "store_detail")).toHaveLength(2);
});

test("when the page and the details both fail, one Try again asks for both", async ({ page }) => {
  await store(page, { store_page: { err: "The page can't be read." }, store_detail: { err: "The details can't be read." } });
  await search(page);
  await page.getByRole("list", { name: "Results" }).getByRole("button", { name: /^Little Harbour/ }).first().click();
  await expect(page.getByRole("alert")).toHaveText(["The page can't be read.", "The details can't be read."]);
  await setReply(page, "store_page", PAGE);
  await setReply(page, "store_detail", DETAIL);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("list", { name: "What it can do" })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(await calls(page, "store_page")).toHaveLength(2);
  expect(await calls(page, "store_detail")).toHaveLength(2);
});

test("an app's rating: asked for only for Flathub's, and nothing is shown without one", async ({ page }) => {
  await harbour(page);
  await expect(page.getByText("Open Desktop Ratings Service")).toBeVisible();
  await page.getByRole("radio", { name: /^Ubuntu/ }).click();
  await expect(page.locator(".facts")).not.toContainText("ratings");
  await expect(page.getByText("Open Desktop Ratings Service")).toHaveCount(0);
  expect(await calls(page, "store_rating")).toEqual([{ call: "store_rating", args: { source: "flatpak", id: HARBOUR.id } }]);
  for (const reply of [{ rating: null }, { err: "You're offline." }]) {
    await harbour(page, { store_rating: reply });
    await expect(page.locator(".facts")).toContainText("64 MB");
    await expect(page.locator(".facts")).not.toContainText("ratings");
    await expect(page.getByRole("alert")).toHaveCount(0);
  }
});

test("a search lists apps as rows, with where they come from", async ({ page }) => {
  await store(page);
  await search(page);
  await expect(heading(page, "Results for “harbour”")).toBeFocused();
  expect(await calls(page, "store_search")).toEqual([{ call: "store_search", args: { query: "harbour" } }]);
  const row = page.getByRole("list", { name: "Results" }).locator(":scope > li").first();
  // A verified publisher: quiet words with a --working dot, not coloured text.
  await expect(row.locator(".verified")).toHaveCSS("color", "rgb(102, 109, 124)");
  expect(await row.locator(".verified").evaluate((el) => getComputedStyle(el, "::before").backgroundColor)).toBe(WORKING);
  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await expect(page).toHaveScreenshot("store-results.png");
  // The same app elsewhere.
  await row.getByRole("group", { name: "Little Harbour is also in" }).getByRole("button", { name: "Ubuntu" }).click();
  await expect(page.getByRole("radio", { name: /^Ubuntu/ })).toHaveAttribute("aria-checked", "true");
});

test("an app's page: Install the one blue button, its facts, pictures and own words", async ({ page }) => {
  await harbour(page, {}, { width: 1000, height: 1420 });
  await expect(heading(page, "Little Harbour")).toBeVisible();
  await expect(page.getByText("Verified publisher, Example makers")).toBeVisible();
  // The only --brand fill on the page is Install.
  const blue = await page.evaluate((b) => [...document.querySelectorAll("button")].filter((el) => getComputedStyle(el).backgroundColor === b).map((el) => el.textContent), BRAND);
  expect(blue).toEqual(["Install"]);
  await expect(page.getByRole("button", { name: "Install", exact: true })).toHaveCSS("color", WHITE);
  await expect(page.locator(".facts > div")).toHaveText(["out of 5, 1,430 ratings4.8", "version3.2", "last update18 December 2025", "download64 MB", "uses the internetYes"]);
  await expect(page.locator(".shots img")).toHaveCount(3);
  await expect(page.getByRole("img", { name: "The harbour at night" })).toBeVisible();
  await expect(page.getByRole("img", { name: "Picture 1 of Little Harbour" })).toBeVisible();
  await expect(page.locator(".release")).toHaveText(["Version 3.2, 18 December 2025Starts faster, and keeps your place when you come back."]);

  // Each question with its answer, quiet, at the end.
  const can = page.getByRole("list", { name: "What it can do" }).getByRole("listitem");
  await expect(can).toHaveText([
    "See your filesSome of your folders",
    "Use the internetYes",
    "Use your cameraAsks each time",
    "Use your microphoneNo",
    "See your other windowsNo",
    "Run programs outside its sandboxNo",
  ]);
  await expect(can.nth(2).locator(".line-answer")).toHaveCSS("color", "rgb(102, 109, 124)");

  const where = page.getByRole("radiogroup", { name: "Where to get it" });
  const flathub = where.getByRole("radio", { name: /^Flathub/ });
  await expect(flathub).toHaveAttribute("aria-checked", "true");
  await expect(flathub).toHaveCSS("background-color", CHOSEN);
  // On the chosen fill the answer is ink (--quiet there is 4.46:1).
  await expect(flathub.locator(".line-answer")).toHaveCSS("color", INK);
  // Three more of its kind: not itself, nor one already here.
  await expect(page.getByRole("list", { name: "You might also like" }).locator(".row-name")).toHaveText(["Sunset Drift", "Quiet Chess", "Block Town"]);

  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await expect(page).toHaveScreenshot("store-app.png");

  await page.getByRole("button", { name: "Show more" }).click();
  await expect(page.getByText("Your boat is kept between visits.")).toBeVisible();
  await page.getByRole("button", { name: "Older versions" }).click();
  await expect(page.locator(".release")).toHaveCount(2);

  // The arrows move the choice, and the page asks for that source's details.
  await flathub.focus();
  await page.keyboard.press("ArrowDown");
  await expect(where.getByRole("radio", { name: /^Ubuntu/ })).toHaveAttribute("aria-checked", "true");
  await expect(where.getByRole("radio", { name: /^Ubuntu/ })).toBeFocused();
  await expect.poll(async () => (await calls(page, "store_detail")).map((c) => (c as { args: { source: string } }).args.source)).toEqual(["flatpak", "apt"]);
});

test("an app with no pictures, notes or words of its own shows no empty parts", async ({ page }) => {
  await harbour(page, {
    store_page: { ...PAGE, name: LONG, verified: false, publisher: null, version: "", updated_unix: null, license: null, size_text: "", description: [], releases: [], picture_count: 0, category: null },
    store_detail: { ...DETAIL, answers: [], download_text: "", installed_text: "" },
    store_rating: { rating: null },
  });
  await expect(page.getByRole("heading", { level: 2 })).toHaveText(["About", "What it can do", "Where to get it"]);
  await expect(page.getByText("Its makers haven't written about it.")).toBeVisible();
  await expect(page.locator(".facts")).toHaveCount(0);
  expect(await calls(page, "store_pictures")).toEqual([]);
  // A source that can't answer the questions says what it knows, as lines.
  await expect(page.getByRole("list", { name: "What it can do" }).getByRole("listitem")).toHaveText(["Can see and change the files in your Pictures folder", "Can use the internet"]);
  // The whole name is here to read, and nothing runs off the side.
  await expect(heading(page, LONG)).toBeVisible();
  expect(await page.locator(".body").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("pictures that can't be fetched leave no empty frames", async ({ page }) => {
  await harbour(page, { store_pictures: { pictures: [] } });
  await expect(page.getByRole("heading", { name: "About" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Pictures" })).toHaveCount(0);
});

for (const width of [1000, 640, 360]) {
  test(`very long names stay in their rows, ${width} wide`, async ({ page }) => {
    const long = { ...DRIFT, name: LONG, summary: LONG };
    await store(page, { store_picked: { apps: [{ ...PAINT, name: LONG, summary: LONG }, PHOTO, TYPING] }, store_today: { ...TODAY, picks: [card(long, "drift"), card(CHESS, null)], app_of_the_day: card(long, "white") } }, { width, height: 680 });
    const row = page.getByRole("list", { name: "Picked for you" }).locator(":scope > li").first();
    expect((await row.boundingBox())!.height).toBeLessThan(90);
    for (const part of [".body", ".top"]) {
      expect(await page.locator(part).evaluate((el) => el.scrollWidth <= el.clientWidth), part).toBe(true);
    }
  });
}

test("installing: one call, the wait a --needs-you dot beside the words, then Open", async ({ page }) => {
  await harbour(page);
  const install = page.getByRole("button", { name: "Install", exact: true });
  await install.click();
  // The second click lands on a button that is now busy (aria-disabled).
  await install.click({ force: true });
  const waiting = page.getByRole("status").filter({ hasText: "Waiting for your OK in the dock. Then it installs" });
  await expect(waiting).toBeVisible();
  await expect(waiting).toHaveCSS("color", INK);
  expect(await waiting.evaluate((el) => getComputedStyle(el, "::before").backgroundColor)).toBe(NEEDS_YOU);
  expect(await calls(page, "store_install")).toHaveLength(1);

  await settle(page, { action: "install", source: "flatpak", id: HARBOUR.id, how: "approved", message: "Installed.", installed: { ...INSTALLED, apps: [...INSTALLED.apps, have(HARBOUR)] } });
  await expect(page.locator('[data-part="notice"]')).toHaveText("Installed.");
  await expect(waiting).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Remove Little Harbour" })).toBeVisible();
  await page.getByRole("button", { name: "Open", exact: true }).click();
  expect(await calls(page, "store_open")).toEqual([{ call: "store_open", args: { source: "flatpak", id: HARBOUR.id } }]);
  await setReply(page, "store_open", { err: "That app didn't open. Try again." });
  await page.getByRole("button", { name: "Open", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("That app didn't open. Try again.");
});

test("an install that fails, or gets a no, says so, and Install is back", async ({ page }) => {
  await harbour(page);
  const install = page.getByRole("button", { name: "Install", exact: true });
  for (const [how, message, role] of [
    ["failed", "There isn't enough space to install that.", "alert"],
    ["declined", "Not installed.", "status"],
  ] as const) {
    await install.click();
    await expect(page.getByText(/^Waiting for your OK/)).toBeVisible();
    await expect(install).toHaveAttribute("aria-disabled", "true");
    await settle(page, { action: "install", source: "flatpak", id: HARBOUR.id, how, message });
    await expect(page.getByRole(role).filter({ hasText: message })).toBeVisible();
    await expect(install).not.toHaveAttribute("aria-disabled", "true");
  }
  // Refused before there was a question.
  await setReply(page, "store_install", { err: "The assistant isn't running." });
  await install.click();
  const alert = page.getByRole("alert");
  await expect(alert).toHaveText("The assistant isn't running.");
  await expect(alert).toHaveCSS("color", INK);
  expect(await alert.evaluate((el) => getComputedStyle(el, "::before").backgroundColor)).toBe(NEEDS_YOU);
});

test("Library: updates with what's new, Open only for what can open, and Saved", async ({ page }) => {
  await store(page, { store_updates: { apps: [UPDATE, { ...UPDATE, id: STARS.id, name: STARS.name, icon: STARS.icon, version: null, notes: [] }], unsure: false } }, { width: 1000, height: 900 });
  await tab(page, "Library, 2 updates").click();
  await expect(page.getByRole("list", { name: "Updates" }).locator(".row-sum")).toHaveText(["Version 3.2. Scales a recipe with one press.", "A newer version is ready."]);
  const here = page.getByRole("list", { name: "Installed apps" }).locator(":scope > li");
  await expect(here).toHaveCount(3);
  // Updating is in the list above; here the same app can be opened.
  await expect(here.nth(0).getByRole("button", { name: "Open Star map" })).toBeVisible();
  await expect(here.getByRole("button", { name: /^Update/ })).toHaveCount(0);
  // A snap without a window has nothing to open, and says it is installed.
  await expect(here.nth(2).getByRole("button", { name: /^Open/ })).toHaveCount(0);
  await expect(here.nth(2).locator(".installed-mark")).toHaveText("Installed");
  await expect(here.nth(2).getByRole("button", { name: "Remove Picture viewer" })).toBeVisible();
  await expect(page.getByText("Press Save on an app to keep it here.")).toBeVisible();
  expect(await serious(page)).toEqual([]);
  await drawn(page);
  await page.mouse.move(0, 0);
  await expect(page).toHaveScreenshot("store-library.png");
});

test("Update all asks one at a time, goes on after a failure and stops at a no", async ({ page }) => {
  const three = { apps: [UPDATE, { ...UPDATE, id: STARS.id, name: STARS.name }, { ...UPDATE, id: "org.example.Third", name: "Third" }], unsure: false };
  await store(page, { store_updates: three });
  await tab(page, /^Library/).click();
  await page.getByRole("button", { name: "Update all" }).click();
  const waiting = page.getByRole("list", { name: "Updates" }).getByText(/Then it updates/);
  await expect(waiting).toBeVisible();
  expect(await calls(page, "store_update")).toHaveLength(1);
  const done = (id: string, how: string, message: string) => settle(page, { action: "update", source: "flatpak", id, how, message, ...(how === "approved" ? { installed: INSTALLED } : {}) });
  await done(COOK.id, "failed", "The download stopped, so nothing was changed.");
  await expect.poll(async () => (await calls(page, "store_update")).length).toBe(2);
  await expect(waiting).toBeVisible();
  await done(STARS.id, "approved", "Updated.");
  await expect.poll(async () => (await calls(page, "store_update")).length).toBe(3);
  await expect(waiting).toBeVisible();
  await done("org.example.Third", "approved", "Updated.");
  await expect(page.getByRole("alert")).toHaveText("Not updated: Home cook. The download stopped, so nothing was changed.");
  await expect(tab(page, "Library, 1 update")).toBeVisible();
});

test("a no to the first of Update all asks nothing more", async ({ page }) => {
  await store(page, { store_updates: { apps: [UPDATE, { ...UPDATE, id: STARS.id, name: STARS.name }], unsure: false } });
  await tab(page, /^Library/).click();
  await page.getByRole("button", { name: "Update all" }).click();
  await expect(page.getByRole("list", { name: "Updates" }).getByText(/Then it updates/)).toBeVisible();
  await settle(page, { action: "update", source: "flatpak", id: COOK.id, how: "declined", message: "Not updated." });
  await expect(page.locator('[data-part="notice"]')).toHaveText("Not updated.");
  await expect(page.getByRole("button", { name: "Update all" })).not.toHaveAttribute("aria-disabled", "true");
  expect(await calls(page, "store_update")).toHaveLength(1);
});

test("Save keeps an app for later, and takes it out again", async ({ page }) => {
  await harbour(page, { store_save: { saved: [HARBOUR] } });
  await page.getByRole("button", { name: "Save Little Harbour for later" }).click();
  const saved = page.getByRole("button", { name: /^Saved/ });
  await expect(saved).toBeVisible();
  await tab(page, "Library").click();
  const list = page.getByRole("list", { name: "Saved for later" });
  await expect(list.getByRole("button", { name: "Install Little Harbour" })).toBeVisible();
  await list.getByRole("button", { name: /^Little Harbour/ }).click();
  await setReply(page, "store_save", { saved: [] });
  await saved.click();
  await expect(page.getByRole("button", { name: "Save Little Harbour for later" })).toBeVisible();
  expect(await calls(page, "store_save")).toEqual([true, false].map((on) => ({ call: "store_save", args: { source: "flatpak", id: HARBOUR.id, on } })));
});

test("the keyboard: arrows move the tabs, a page takes the focus, Back gives it back", async ({ page }) => {
  await store(page);
  await tab(page, "Today").focus();
  await page.keyboard.press("ArrowRight");
  await expect(tab(page, "Games")).toBeFocused();
  await expect(tab(page, "Games")).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("End");
  await expect(heading(page, "Library")).toBeVisible();
  await page.keyboard.press("Home");
  const row = page.getByRole("list", { name: "Picked for you" }).getByRole("button", { name: /^Colour Room/ });
  await row.focus();
  const body = page.locator(".body");
  const top = await body.evaluate((el) => el.scrollTop);
  expect(top).toBeGreaterThan(0);
  await page.keyboard.press("Enter");
  await expect(page.locator("h1")).toBeFocused();
  expect(await body.evaluate((el) => el.scrollTop)).toBe(0);
  await page.getByRole("button", { name: "Back" }).press("Enter");
  await expect(row).toBeFocused();
  expect(await body.evaluate((el) => el.scrollTop)).toBe(top);
});

test("right to left: the page mirrors, and the left arrow goes on", async ({ page }) => {
  await store(page);
  await page.evaluate(() => (document.documentElement.dir = "rtl"));
  const x = async (l: ReturnType<Page["locator"]>) => (await l.boundingBox())!.x;
  expect(await x(tab(page, "Today"))).toBeGreaterThan(await x(tab(page, "Games")));
  const row = page.getByRole("list", { name: "Picked for you" }).locator(":scope > li").first();
  expect(await x(row.locator(".app-icon"))).toBeGreaterThan(await x(row.locator(".row-end")));
  expect(await page.locator(".body").evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await drawn(page);
  // A name in the other direction still lines up with the page.
  const sides = await page.locator(".card.big .card-words > span").evaluateAll((all) => all.map((el) => getComputedStyle(el).textAlign));
  expect(sides).toEqual(["start", "right", "right"]);
  await expect(page).toHaveScreenshot("store-rtl.png");
  await tab(page, "Today").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(tab(page, "Games")).toBeFocused();
});

test("larger text: nothing runs off the side", async ({ page }) => {
  await harbour(page);
  await page.evaluate(() => document.documentElement.style.setProperty("--text-scale", "1.5"));
  for (const name of [null, "Today", "Apps", "Events", "Charts", "Library"]) {
    if (name) await tab(page, name).click();
    for (const part of [".body", ".top"]) {
      expect(await page.locator(part).evaluate((el) => el.scrollWidth <= el.clientWidth), `${name} ${part}`).toBe(true);
    }
  }
});

test("high contrast: the chosen source keeps an ink ring, lines turn ink, cards get an edge", async ({ page }) => {
  await harbour(page);
  await page.evaluate(() => document.documentElement.setAttribute("data-hc", ""));
  expect(await page.getByRole("radio", { name: /^Flathub/ }).evaluate((el) => getComputedStyle(el).boxShadow)).toContain(INK);
  await expect(page.locator(".detail-by")).toHaveCSS("color", "rgb(74, 80, 96)");
  await expect(page.locator(".perm + .perm").first()).toHaveCSS("border-top-color", INK);
  expect(await serious(page)).toEqual([]);
  await tab(page, "Today").click();
  await expect(page.locator(".card").first()).toHaveCSS("border-top-color", INK);
  expect(await serious(page)).toEqual([]);
  await tab(page, "Events").click();
  await expect(page.locator(".pick .card").first()).toHaveCSS("border-top-color", INK);
  expect(await serious(page)).toEqual([]);
  await tab(page, "Charts").click();
  await expect(page.locator(".stars").first()).toHaveCSS("color", INK);
  expect(await serious(page)).toEqual([]);
});

const ready = (here: boolean) => [
  { id: "org.pikkoos.WebApp.GitHub", name: "GitHub", site: "https://github.com/", shown_site: "github.com", owner: "GitHub", here },
  { id: "org.pikkoos.WebApp.Gmail", name: "Gmail", site: "https://mail.google.com/", shown_site: "mail.google.com", owner: "Google", here: true },
];

test("websites: a ready-made app is removed and added back, and says whose website it is", async ({ page }) => {
  await store(page, {
    store_installed: { ...INSTALLED, ready_apps: ready(true) },
    store_web_app_remove: { web_apps: [], ready_apps: ready(false) },
    store_web_app_add: { web_apps: [], ready_apps: ready(true) },
  });
  await tab(page, "Apps").click();
  await page.getByRole("button", { name: "Websites" }).click();
  const list = page.getByRole("list", { name: "Ready-made apps" });
  await expect(list.locator(".row-sum")).toHaveText(["github.com, run by GitHub", "mail.google.com, run by Google"]);
  await expect(list.locator(".web-icon.art > svg")).toHaveCount(2);
  await expect(page.locator(".web-note")).toContainText("Plutos didn't make them");
  await page.mouse.move(0, 0);
  await expect(page.locator(".app-frame")).toHaveScreenshot("store-websites.png");
  expect(await serious(page)).toEqual([]);

  await page.getByRole("button", { name: "Remove GitHub" }).click();
  await page.getByRole("button", { name: "Add GitHub" }).click();
  await expect(page.getByRole("button", { name: "Remove GitHub" })).toBeVisible();
  const asked = (await appCalls(page)).filter((c) => c.call.startsWith("store_web_app"));
  expect(asked).toEqual([
    { call: "store_web_app_remove", args: { id: "org.pikkoos.WebApp.GitHub" } },
    { call: "store_web_app_add", args: { name: "GitHub", site: "https://github.com/" } },
  ]);
});

test("Made for you is under Library, and removing one is a question", async ({ page }) => {
  await store(page, { store_made_apps: { apps: [{ id: "tip-jar", name: "Tip jar" }] }, store_made_remove: { state: "waiting", message: "" } });
  await tab(page, "Library").click();
  await page.getByRole("button", { name: /^Made for you/ }).click();
  await page.getByRole("button", { name: "Remove Tip jar" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Waiting for your OK in the dock" })).toBeVisible();
  await settle(page, { action: "remove_made", source: null, id: "tip-jar", how: "approved", message: "Removed.", made: { apps: [] } });
  await expect(page.getByText(/^Apps Plutos makes for you will show up here/)).toBeVisible();
});

test("an app from a store is text, whatever it says", async ({ page }) => {
  const bad = '<img src=x onerror="document.title=1"><b>Free</b>';
  await harbour(page, {
    store_page: { ...PAGE, name: bad, summary: bad, publisher: bad, version: bad, license: bad, description: [{ kind: "text", text: bad }], releases: [{ version: bad, date_unix: null, notes: [{ kind: "item", text: bad }] }] },
  });
  await expect(heading(page, bad)).toBeVisible();
  await expect(page.locator(".store b")).toHaveCount(0);
  await expect(page.locator('.store img[src="x"]')).toHaveCount(0);
});
