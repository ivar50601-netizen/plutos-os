// Home: a second question doesn't make the first answer disappear, and the
// first answer coming while the second is still asked leaves its
// "Thinking…" up (#413).
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, emit, mount } from "./harness";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

/** The line while it is up, not while it fades out. */
const thinking = (page: Page) => page.locator(".thinking:not(.leaving)").getByRole("status");

async function askTwice(page: Page) {
  const composer = page.getByPlaceholder(/Ask Plutos/);
  await composer.fill("What is the tallest mountain");
  await page.keyboard.press("Enter");
  await composer.fill("What is the longest river");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === "home_ask")).toHaveLength(2);
}

test("the first answer is shown and Thinking stays while the second is asked", async ({ page }) => {
  await mount(page, "home", [ASSISTANT], { replies: { home_ask: { ok: true, delayMs: 3000 } } });
  await askTwice(page);
  await emit(page, { event: "agent_card", data: { kind: "working", place: "cloud" } });
  await expect(thinking(page)).toHaveText("Working in the cloud…");
  // The first ask's answer: shown, and the second is still being asked.
  await emit(page, { event: "agent_card", data: { kind: "done", message: "Mount Everest.", place: "cloud", change_id: null } });
  await expect(page.getByText("Mount Everest.")).toBeVisible();
  await expect(thinking(page)).toBeVisible();
  // Files for the first ask leave it up too.
  await emit(page, { event: "home_files", data: { message: "Found 0 files.", files: [], place: "device" } });
  await expect(page.getByText("Found 0 files.")).toBeVisible();
  await expect(thinking(page)).toBeVisible();
  // The second answer, then both asks ending: it goes.
  await emit(page, { event: "agent_card", data: { kind: "done", message: "The Nile.", place: "cloud", change_id: null } });
  await expect(page.getByText("The Nile.")).toBeVisible();
  await expect(thinking(page)).toHaveCount(0, { timeout: 6000 });
});

test("with one ask, its answer takes Thinking away at once", async ({ page }) => {
  await mount(page, "home", [ASSISTANT], { replies: { home_ask: { ok: true, delayMs: 3000 } } });
  await page.getByPlaceholder(/Ask Plutos/).fill("What is the tallest mountain");
  await page.keyboard.press("Enter");
  await emit(page, { event: "agent_card", data: { kind: "working", place: "cloud" } });
  await expect(thinking(page)).toBeVisible();
  await emit(page, { event: "agent_card", data: { kind: "done", message: "Mount Everest.", place: "cloud", change_id: null } });
  await expect(thinking(page)).toHaveCount(0, { timeout: 1500 });
});

test("an answer that went wrong while two are asked has no Try again: it can't say which one failed", async ({ page }) => {
  await mount(page, "home", [ASSISTANT], { replies: { home_ask: { ok: true, delayMs: 3000 } } });
  await askTwice(page);
  await emit(page, { event: "agent_card", data: { kind: "error", message: "Something went wrong." } });
  await expect(page.getByText("Something went wrong.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Try again" })).toHaveCount(0);
  await expect(thinking(page)).toBeVisible();
});

test("Try again asks the older question when it fails after the newer one ended", async ({ page }) => {
  await mount(page, "home", [ASSISTANT], { replies: { home_ask: { ok: true, delayMs: 5000 } } });
  const composer = page.getByPlaceholder(/Ask Plutos/);
  await composer.fill("What is the tallest mountain");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === "home_ask")).toHaveLength(1);
  // The newer question ends at once, while the first is still asked.
  await page.evaluate(() => {
    window.__mockBridge!.replies.home_ask = { ok: true };
  });
  await composer.fill("What is the longest river");
  await page.keyboard.press("Enter");
  await expect(thinking(page)).toHaveCount(0);
  await emit(page, { event: "agent_card", data: { kind: "error", message: "Something went wrong." } });
  await page.getByRole("button", { name: "Try again" }).click();
  await expect
    .poll(async () => (await calls(page)).filter((c) => c.call === "home_ask").map((c) => (c.call === "home_ask" ? c.args.text : "")))
    .toEqual(["What is the tallest mountain", "What is the longest river", "What is the tallest mountain"]);
});
