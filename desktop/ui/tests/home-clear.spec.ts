// Home: Clear conversation keeps the questions still waiting for an
// answer, so whatever asked can still be answered (#412).
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, emit, mount } from "./harness";

const AP = "6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c4d";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

const seeded = (thread: unknown) => ({ home_thread_load: { ok: { json: JSON.stringify(thread), damaged: false } } });

/** The thread as the page last saved it. */
async function saved(page: Page) {
  await page.waitForTimeout(700);
  const last = (await calls(page)).filter((x) => x.call === "home_thread_save").at(-1);
  return last && last.call === "home_thread_save" ? (JSON.parse(last.args.json) as { items: { id: string }[] }) : null;
}

test("Clear conversation keeps the questions still waiting for an answer", async ({ page }) => {
  const thread = {
    v: 1,
    items: [
      { id: "m1", at: 1, kind: "me", text: "tidy my downloads" },
      { id: "ap-old", at: 2, kind: "approval", approval: "old", summary: "Empty the Bin?", details: [], not_run: [], approve_label: "Empty it", place: null, open: false, answer: "declined" },
    ],
  };
  await mount(page, "home", [ASSISTANT], { replies: seeded(thread) });
  await expect(page.getByText("tidy my downloads")).toBeVisible();
  await emit(page, {
    event: "agent_card_pushed",
    data: { kind: "needs_approval", id: AP, summary: "Delete 14 old installers from Downloads?", details: [], not_run: [], approve_label: "Delete them", place: "device" },
  });
  await expect(page.getByRole("button", { name: "Delete them" })).toBeVisible();
  const clear = page.getByRole("button", { name: "Clear conversation" });
  await clear.click();
  await page.getByRole("button", { name: "Really clear it?" }).click();
  await expect(page.getByText("tidy my downloads")).toHaveCount(0);
  await expect(page.getByText("Empty the Bin?")).toHaveCount(0);
  // The waiting question is still there to answer, and nothing was declined for the person.
  await expect(page.getByRole("button", { name: "Delete them" })).toBeVisible();
  expect((await calls(page)).filter((c) => c.call === "agent_decline")).toEqual([]);
  expect((await calls(page)).filter((c) => c.call === "home_thread_clear")).toHaveLength(1);
  const t = await saved(page);
  expect(t?.items.map((i) => i.id)).toEqual(["ap-" + AP]);
});
