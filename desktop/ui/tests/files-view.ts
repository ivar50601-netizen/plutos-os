// What Files shows in its drawing (board PvFiles, the "Files window"), for its
// tests: a Documents folder in a list, a file chosen, a USB drive, the Bin.
import type { Page } from "@playwright/test";
import type { JobEnd } from "../src/gen/apps/JobEnd";
import type { JobView } from "../src/gen/apps/JobView";
import { emitApp, type MockFs, type MockItem } from "./harness";

const HOME = "c0000000000000000000000000000001";
export const DOCUMENTS = "c0000000000000000000000000000002";
const DOWNLOADS = "c0000000000000000000000000000003";
const PICTURES = "c0000000000000000000000000000004";
const BAKERY = "c0000000000000000000000000000005";
const TAXES = "c0000000000000000000000000000006";
const USB = "c0000000000000000000000000000007";
export const TRIP = "c0000000000000000000000000000008";
const MADE = "c0000000000000000000000000000009";
const RECENT = "c000000000000000000000000000000a";

/** The drawing's day, Thursday 17 December 2026, 9:41 (UTC). */
export const NOW = Date.UTC(2026, 11, 17, 9, 41);
/** Unix seconds, on a day of 2026. */
const at = (month: number, day: number, hour = 12, minute = 0) => Date.UTC(2026, month - 1, day, hour, minute) / 1000;

const IN_DOCUMENTS: [name: string, size: number, modified: number][] = [
  ["Bakery plan.docx", 48_000, at(12, 17, 9, 32)],
  ["Holiday budget 2027.xlsx", 22_000, at(12, 16)],
  ["March orders.xlsx", 31_000, at(12, 16)],
  ["Rental contract 2026.docx", 64_000, at(12, 2)],
  ["Menu, winter.pdf", 1_200_000, at(11, 28)],
  ["Letter to landlord.docx", 18_000, at(11, 25)],
];
/** `n` files in the folder `parent` (its row says how many). */
const inside = (parent: string, n: number): MockItem[] =>
  Array.from({ length: n }, (_, i) => ({ token: `${parent.slice(0, 28)}f${String(i).padStart(2, "0")}${parent.slice(-1)}`, name: `Page ${i + 1}.txt`, parent, is_dir: false, modified: at(10, 1) }));

export function filesView(): MockFs {
  return {
    places: [
      { id: "home", label: "Home", token: HOME },
      { id: "documents", label: "Documents", token: DOCUMENTS },
      { id: "downloads", label: "Downloads", token: DOWNLOADS },
      { id: "pictures", label: "Pictures", token: PICTURES },
      // Last, as the host sends it; the side bar has it first.
      { id: "recent", label: "Recent", token: RECENT },
    ],
    items: [
      { token: HOME, name: "Home", parent: null, is_dir: true },
      { token: DOCUMENTS, name: "Documents", parent: HOME, is_dir: true },
      { token: DOWNLOADS, name: "Downloads", parent: HOME, is_dir: true },
      { token: PICTURES, name: "Pictures", parent: HOME, is_dir: true },
      { token: RECENT, name: "Recent", parent: null, is_dir: true },
      { token: TRIP, name: "Goa trip.zip", parent: HOME, is_dir: false },
      { token: BAKERY, name: "Bakery", parent: DOCUMENTS, is_dir: true, modified: at(12, 17, 8) },
      ...inside(BAKERY, 8),
      { token: TAXES, name: "Taxes 2026", parent: DOCUMENTS, is_dir: true, modified: at(12, 14) },
      ...inside(TAXES, 12),
      ...IN_DOCUMENTS.map(([name, size, modified], i) => ({ token: `c00000000000000000000000000001${String(i).padStart(2, "0")}`, name, parent: DOCUMENTS, is_dir: false, size, modified })),
    ],
    bin: [{ token: "c0000000000000000000000000000200", name: "Old notes.txt", parent: HOME, is_dir: false }],
    opened: [],
    drives: [{ label: "USB drive", token: USB, mounted: true, removable: true, network: false }],
    zips: {
      [TRIP]: {
        inside: {
          files: 120,
          folders: 3,
          size: 486_000_000,
          names: ["Beach at sunrise.jpg", "Boat ride.mp4", "Hotel booking.pdf", "Old Goa church.jpg", "Spice farm.jpg"],
        },
      },
    },
  };
}

/** The drawing: Documents, as a list, with Bakery plan.docx chosen. */
export async function showDocuments(page: Page) {
  await page.getByRole("navigation", { name: "Places" }).getByRole("button", { name: "Documents", exact: true }).click();
  await page.getByRole("button", { name: "List", exact: true }).click();
  await page.getByRole("option", { name: "Bakery plan.docx," }).click();
}

/** Home with Goa trip.zip chosen, one zip coming out and one that is done. */
export async function showZipLines(page: Page) {
  await page.getByRole("option", { name: "Goa trip.zip," }).click();
  const running: JobView = { job: 2, state: "running", title: "Extracting Goa trip.zip", files: 42, of: 120, percent: 35 };
  const ready: JobEnd = {
    job: 1,
    message: "Photos 2025 is ready.",
    undoable: true,
    made: { token: MADE, name: "Photos 2025", kind: "folder", size: 0, modified: 1_700_000_000, is_dir: true, hidden: false, link_outside: false, items: null },
    place: HOME,
    rename: false,
  };
  await page.evaluate(
    ([jobs, ended]) => {
      const fs = window.__mockApp!.fs!;
      fs.jobs = jobs;
      fs.ended = ended;
      for (const { made, place } of ended) {
        if (made) fs.items.push({ token: made.token, name: made.name, parent: place, is_dir: made.is_dir });
      }
    },
    [[running], [ready]] as const,
  );
  await emitApp(page, { event: "files_jobs", data: null });
}
