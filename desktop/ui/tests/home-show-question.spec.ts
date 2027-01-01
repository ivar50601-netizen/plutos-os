// Home: the menu bar's mark opens the question waiting for an answer: it
// comes into view with the focus on its answer (#410).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { emit, mount } from "./harness";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

const question = (id: string, summary: string): Event => ({
  event: "agent_card_pushed",
  data: { kind: "needs_approval", id, summary, details: [], not_run: [], approve_label: "Allow once", place: null },
});

test("the oldest question waiting gets the focus", async ({ page }) => {
  await mount(page, "home", [
    ASSISTANT,
    question("6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c41", "Let Sample App work with Plutos?"),
    question("6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c42", "Empty the Bin?"),
  ]);
  await emit(page, { event: "home_show_question" });
  const first = page.getByLabel("Needs your OK: Let Sample App work with Plutos?").getByRole("button", { name: "Allow once" });
  await expect(first).toBeFocused();
  await expect(first).toBeInViewport();
});

test("with no question waiting nothing moves", async ({ page }) => {
  await mount(page, "home", [ASSISTANT]);
  const box = page.getByPlaceholder(/Ask Plutos/);
  await box.focus();
  await emit(page, { event: "home_show_question" });
  await page.waitForTimeout(200);
  await expect(box).toBeFocused();
});
