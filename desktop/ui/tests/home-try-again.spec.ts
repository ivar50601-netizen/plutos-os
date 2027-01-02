// Home: Try again under a failed answer asks the question that failed,
// kept with the notice, also after a restart (#414).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, clearCalls, emit, mount } from "./harness";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

const seeded = (thread: unknown) => ({ home_thread_load: { ok: { json: JSON.stringify(thread), damaged: false } } });

test("Try again asks the question that failed, not the newest one", async ({ page }) => {
  const composer = page.getByPlaceholder(/Ask Plutos/);
  const asked = async () => (await calls(page)).filter((c) => c.call === "home_ask").map((c) => (c.call === "home_ask" ? c.args.text : ""));
  // A call that fails, then an answer that is an error card.
  await mount(page, "home", [ASSISTANT], { replies: { home_ask: { err: "Plutos couldn't reach the assistant." } } });
  await composer.fill("first question");
  await page.keyboard.press("Enter");
  await expect(page.getByText("Plutos couldn't reach the assistant.")).toBeVisible();
  await page.evaluate(() => {
    window.__mockBridge!.replies.home_ask = { ok: true };
  });
  await composer.fill("second question");
  await page.keyboard.press("Enter");
  await emit(page, { event: "agent_card", data: { kind: "error", message: "Something went wrong." } });
  await composer.fill("third question");
  await page.keyboard.press("Enter");
  await clearCalls(page);
  const tries = page.getByRole("button", { name: "Try again" });
  await expect(tries).toHaveCount(2);
  await tries.nth(0).click();
  await expect.poll(asked).toEqual(["first question"]);
  await clearCalls(page);
  await tries.nth(1).click();
  await expect.poll(asked).toEqual(["second question"]);
});

test("Try again on a notice saved before a restart asks its question; one with no question has no Try again", async ({ page }) => {
  const thread = {
    v: 1,
    items: [
      { id: "n1", at: 1, kind: "notice", text: "Something went wrong.", action: "retry", ask: "first question" },
      { id: "n2", at: 2, kind: "notice", text: "It went wrong before.", action: "retry" },
    ],
  };
  await mount(page, "home", [ASSISTANT], { replies: seeded(thread) });
  await expect(page.getByText("It went wrong before.")).toBeVisible();
  const tries = page.getByRole("button", { name: "Try again" });
  await expect(tries).toHaveCount(1);
  await tries.click();
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === "home_ask")).toEqual([{ call: "home_ask", args: { text: "first question" } }]);
});
