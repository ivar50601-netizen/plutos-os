// Settings' Date & time page, with src/lib/mock-appbridge.ts in place of the
// app host (the real backend is pikko-settings' time module, tested in Rust).
// The page lists the zones the host gives; the search box only narrows them.
import { expect, test, type Page } from "@playwright/test";
import type { TimeInfoReply } from "../src/gen/apps/TimeInfoReply";
import { appCalls, mountApp } from "./harness";

const ZONES = [
  "America/New_York",
  "America/North_Dakota/New_Salem",
  "Asia/Kolkata",
  "Europe/London",
  "Pacific/Auckland",
  // Fifty more, so a search can match more places than the page lists.
  ...Array.from({ length: 50 }, (_, i) => `Etc/Place_${String(i).padStart(2, "0")}`),
];

const KOLKATA: TimeInfoReply = { ntp: true, can_ntp: true, zone: "Asia/Kolkata", zones: ZONES };

async function openTime(page: Page, over: Record<string, unknown> = {}) {
  await mountApp(page, "settings", {
    page: "time",
    replies: { time_info: KOLKATA, prefs_get: { str: "24h" }, ...over },
  });
}

const zones = (page: Page) => page.getByRole("list", { name: "Time zones" }).getByRole("button");
const search = (page: Page) => page.getByRole("searchbox", { name: "Find a place" });
const count = (page: Page) => page.getByRole("status").filter({ hasText: /place|Showing/ });

test("several words find a place: \"new york\" finds America / New York", async ({ page }) => {
  await openTime(page);
  await search(page).fill("new york");
  await expect(zones(page)).toHaveText(["America / New York"]);
  await expect(count(page)).toHaveText("1 place.");
  // Words in any order, and a slash between them, find it too.
  await search(page).fill("york america");
  await expect(zones(page)).toHaveText(["America / New York"]);
  await search(page).fill("america/new");
  await expect(zones(page)).toHaveText(["America / New York", "America / North Dakota / New Salem"]);
  await expect(count(page)).toHaveText("2 places.");
  await search(page).fill("atlantis");
  await expect(zones(page)).toHaveCount(0);
  await expect(count(page)).toHaveText("No place matches.");
});

test("a long list says how many of the matches are shown", async ({ page }) => {
  await openTime(page);
  await expect(count(page)).toHaveText(`Showing 40 of ${ZONES.length}. Keep typing to narrow the list.`);
  await expect(zones(page)).toHaveCount(40);
  await search(page).fill("place");
  await expect(count(page)).toHaveText("Showing 40 of 50. Keep typing to narrow the list.");
  // Place 04, 14, 24, 34 and 40 to 49.
  await search(page).fill("place 4");
  await expect(count(page)).toHaveText("14 places.");
  await expect(zones(page)).toHaveCount(14);
});

test("pressing a place sends time_set_zone and shows it as the zone now", async ({ page }) => {
  await openTime(page, { time_set_zone: { ...KOLKATA, zone: "America/New_York" } });
  await expect(page.getByRole("button", { name: "Asia / Kolkata" })).toHaveAttribute("aria-current", "true");
  await search(page).fill("new york");
  await zones(page).first().click();
  await expect.poll(async () => (await appCalls(page)).filter((c) => c.call === "time_set_zone")).toEqual([
    { call: "time_set_zone", args: { zone: "America/New_York" } },
  ]);
  // The host's answer is the page now: the search is cleared and New York is current.
  await expect(search(page)).toHaveValue("");
  await expect(page.getByRole("button", { name: "America / New York" })).toHaveAttribute("aria-current", "true");
  await expect(page.locator(".small-row", { hasText: "Now" }).locator(".small-value")).toHaveText("America / New York");
});
