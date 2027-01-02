// The frame every built-in app starts in: when the host refuses app_ready the
// person sees why, not an empty window.
import { expect, test } from "@playwright/test";
import { mountApp } from "./harness";

test("a refused app_ready shows a plain message", async ({ page }) => {
  await mountApp(page, "testapp", { replies: { app_ready: { err: "the window is gone" } } });
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("This app couldn't start");
  await expect(alert).toContainText("the window is gone");
});

test("an app that starts normally shows no message", async ({ page }) => {
  await mountApp(page, "testapp");
  await expect(page.getByRole("alert")).toHaveCount(0);
});
