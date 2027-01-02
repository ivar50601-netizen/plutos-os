// Home: the one-click asks (Free up space in Settings and on the low-disk
// notification, the developer tools setup) reach the conversation and the
// assistant when the home is on, as they do on the dock (#407).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { calls, emit, mount } from "./harness";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

const asked = async (page: Parameters<typeof mount>[0]) =>
  (await calls(page)).filter((c) => c.call === "home_ask").map((c) => (c.call === "home_ask" ? c.args.text : ""));

test("a one-click ask shows in the conversation and is asked once", async ({ page }) => {
  await mount(page, "home", [ASSISTANT]);
  await emit(page, { event: "dock_canned_ask", data: { kind: "free-up-space" } });
  await expect(page.getByText("Free up space on this computer", { exact: true })).toBeVisible();
  await expect.poll(() => asked(page)).toEqual(["Free up space on this computer"]);
  await emit(page, { event: "dock_canned_ask", data: { kind: "set-up-dev-tools" } });
  await expect.poll(() => asked(page)).toEqual(["Free up space on this computer", "Set up developer tools"]);
});

test("a one-click ask the page doesn't know asks nothing", async ({ page }) => {
  await mount(page, "home", [ASSISTANT]);
  await emit(page, { event: "dock_canned_ask", data: { kind: "format-the-disk" } } as unknown as Event);
  await page.waitForTimeout(300);
  expect(await asked(page)).toEqual([]);
});

test("a one-click ask leaves what the person is typing in the box", async ({ page }) => {
  await mount(page, "home", [ASSISTANT]);
  const composer = page.getByPlaceholder(/Ask Plutos/);
  await composer.fill("half a question I was wri");
  await emit(page, { event: "dock_canned_ask", data: { kind: "free-up-space" } });
  await expect.poll(() => asked(page)).toEqual(["Free up space on this computer"]);
  await expect(page.getByText("Free up space on this computer", { exact: true })).toBeVisible();
  await expect(composer).toHaveValue("half a question I was wri");
});
