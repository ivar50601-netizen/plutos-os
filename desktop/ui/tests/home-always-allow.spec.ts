// Home: an app's first-use question offers the dock card's three choices,
// Allow once, Always allow and Don't allow, and Always allow keeps the yes
// (#411).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, emit, mount } from "./harness";

const AP = "6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c4d";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

const FIRST_USE: Event = {
  event: "agent_card_pushed",
  data: {
    kind: "needs_approval",
    id: AP,
    summary: "Let Sample App work with Plutos?",
    details: [],
    not_run: [],
    approve_label: "Allow once",
    place: null,
    always_label: "Always allow",
    decline_label: "Don't allow",
  },
};

const card = (page: Parameters<typeof mount>[0]) => page.getByLabel(/Needs your OK/);

test("a first-use question has the dock card's three choices", async ({ page }) => {
  await mount(page, "home", [ASSISTANT, FIRST_USE]);
  await expect(card(page).locator(".actions").getByRole("button")).toHaveText(["Allow once", "Always allow", "Don't allow"]);
});

test("Always allow keeps the yes, once however often it is pressed", async ({ page }) => {
  await mount(page, "home", [ASSISTANT, FIRST_USE], {
    replies: { agent_approve_always: { ok: { kind: "done", message: "Sample App can work with Plutos.", place: null, change_id: null }, delayMs: 100 } },
  });
  await card(page).getByRole("button", { name: "Always allow" }).dblclick();
  await expect(page.getByText("Allowed from now on.")).toBeVisible();
  const all = await calls(page);
  expect(all.filter((c) => c.call === "agent_approve_always")).toEqual([{ call: "agent_approve_always", args: { id: AP } }]);
  expect(all.filter((c) => c.call === "agent_approve")).toEqual([]);
});

test("Don't allow declines, and a question without the choice keeps Not now", async ({ page }) => {
  await mount(page, "home", [ASSISTANT, FIRST_USE]);
  await card(page).getByRole("button", { name: "Don't allow" }).click();
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === "agent_decline")).toEqual([{ call: "agent_decline", args: { id: AP } }]);
  await emit(page, {
    event: "agent_card_pushed",
    data: { kind: "needs_approval", id: "other", summary: "Empty the Bin?", details: [], not_run: [], approve_label: "Empty it", place: null },
  });
  await expect(page.getByLabel("Needs your OK: Empty the Bin?").locator(".actions").getByRole("button")).toHaveText(["Empty it", "Not now"]);
});
