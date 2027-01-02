// Home: an approval or an Undo that didn't go through (the assistant is
// off or too old, an error, a refusal) is closed as not done, says so in
// plain words and offers no button to press again: the host takes one
// answer per question and one Undo per change, ever, so a second press
// could never work (#408).
import { expect, test, type Page } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, emit, mount } from "./harness";

const AP = "6f1c2b9e-3d4a-4f5b-8c7d-9e0f1a2b3c4d";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

const APPROVAL: Event = {
  event: "agent_card_pushed",
  data: { kind: "needs_approval", id: AP, summary: "Let Sample App work with Plutos?", details: [], not_run: [], approve_label: "Allow once", place: null },
};

const FAILED = [
  { kind: "assistant_off", safe_mode: null },
  { kind: "assistant_too_old" },
  { kind: "error", message: "Something went wrong." },
  { kind: "refused", message: "That isn't allowed." },
];

/** After its first answer the mock refuses a second one, as the host does
 * (one answer per approval, one Undo per change). */
async function hostAnswersOnce(page: Page, call: string, again: string) {
  await expect.poll(async () => (await calls(page)).filter((c) => c.call === call)).toHaveLength(1);
  await page.evaluate(([c, e]) => {
    window.__mockBridge!.replies[c] = { err: e };
  }, [call, again]);
}

/** What a closed card says: asking again won't change a refusal, so that
 * one says only that it wasn't done (the notice below says why). */
const said = (kind: string, what: "approval" | "undo") =>
  kind === "refused" ? "That wasn't done." : what === "approval" ? "That didn't go through. Ask again when the assistant can do it." : "That wasn't put back. Ask again when the assistant can do it.";

for (const failed of FAILED) {
  test(`an approval answered with ${failed.kind} is closed as not done`, async ({ page }) => {
    await mount(page, "home", [ASSISTANT, APPROVAL], { replies: { agent_approve: { ok: failed } } });
    await page.getByRole("button", { name: "Allow once" }).click();
    await hostAnswersOnce(page, "agent_approve", "You already answered this.");
    const card = page.getByLabel("Needs your OK: Let Sample App work with Plutos?");
    await expect(card.getByText(said(failed.kind, "approval"), { exact: true })).toBeVisible();
    if (failed.kind === "refused") await expect(page.getByText("That isn't allowed.")).toBeVisible();
    await expect(card.getByRole("button")).toHaveCount(0);
    await expect(page.getByText("Approved.", { exact: true })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Try again" })).toHaveCount(0);
    expect((await calls(page)).filter((c) => c.call === "agent_approve")).toHaveLength(1);
  });

  test(`an Undo answered with ${failed.kind} is closed as not put back`, async ({ page }) => {
    await mount(page, "home", [ASSISTANT], { replies: { agent_undo: { ok: failed } } });
    await emit(page, { event: "agent_card", data: { kind: "done", message: "Moved 3 files to the Bin.", place: "device", change_id: "c1" } });
    await page.getByRole("button", { name: "Undo" }).click();
    await hostAnswersOnce(page, "agent_undo", "That's already being put back.");
    await expect(page.getByText(said(failed.kind, "undo"), { exact: true })).toBeVisible();
    if (failed.kind === "refused") await expect(page.getByText("That isn't allowed.")).toBeVisible();
    await expect(page.getByRole("button", { name: "Undo" })).toHaveCount(0);
    await expect(page.getByText("Put back.", { exact: true })).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Try again" })).toHaveCount(0);
    expect((await calls(page)).filter((c) => c.call === "agent_undo")).toHaveLength(1);
  });
}

test("an approval and an Undo that work still say so", async ({ page }) => {
  await mount(page, "home", [ASSISTANT, APPROVAL], {
    replies: {
      agent_approve: { ok: { kind: "done", message: "Sample App can work with Plutos.", place: null, change_id: null } },
      agent_undo: { ok: { kind: "done", message: "The 3 files are back.", place: "device", change_id: null } },
    },
  });
  await page.getByRole("button", { name: "Allow once" }).click();
  await expect(page.getByText("Approved.", { exact: true })).toBeVisible();
  await emit(page, { event: "agent_card", data: { kind: "done", message: "Moved 3 files to the Bin.", place: "device", change_id: "c1" } });
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByText("Put back.", { exact: true })).toBeVisible();
});
