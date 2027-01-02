// Carrying on from an answer shown with an exponent: the next operator starts
// from the answer, not from nothing. The page never evaluates; the answers
// come from the mock host (src/lib/mock-appbridge.ts).
import { expect, test, type Page } from "@playwright/test";
import { appCalls, mountApp } from "./harness";

const result = (page: Page) => page.getByRole("group", { name: "Result" });
const evals = async (page: Page) =>
  (await appCalls(page)).flatMap((c) => (c.call === "calc_eval" ? [c.args.expr] : []));

test("after a large answer, + carries on from it", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("1000000*1000000");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("1e+12");
  await page.keyboard.type("+");
  await expect(result(page)).toHaveText("1,000,000,000,000+");
  await page.keyboard.type("1");
  await page.keyboard.press("Enter");
  expect(await evals(page)).toEqual(["1000000×1000000", "1000000000000+1"]);
  // The display holds 12 digits, so the nearest it can show is the same 1e+12.
  await expect(result(page)).toHaveText("1e+12");
});

test("after a small answer, × carries on from it", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("1/10000000");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("1e-7");
  await page.keyboard.type("*2");
  await page.keyboard.press("Enter");
  expect((await evals(page)).at(-1)).toBe("0.0000001×2");
  await expect(result(page)).toHaveText("2e-7");
});

test("a carried answer with digits after the point keeps them", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("15000000*10000000");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("1.5e+14");
  await page.keyboard.type("-1");
  await page.keyboard.press("Enter");
  expect((await evals(page)).at(-1)).toBe("150000000000000−1");
});

test("± on a large answer turns it round and carries on", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("1000000*1000000");
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "plus minus", exact: true }).click();
  await expect(result(page)).toHaveText("−1,000,000,000,000");
});

test("a very large answer is carried as a bracket and can be used", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.getByRole("radio", { name: "Scientific" }).click();
  await page.keyboard.type("10^100");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("1e+100");
  await page.keyboard.type("*2");
  await expect(result(page)).toHaveText("(1×10^100)×2");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("2e+100");
});

test("a history row with an exponent answer brings the answer back", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("1000000*1000000");
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "History", exact: true }).click();
  await page.getByRole("list", { name: "History" }).getByRole("listitem").first().getByRole("button").click();
  await expect(result(page)).toHaveText("1,000,000,000,000");
});

test("a plain answer carries on as it did", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("1234+1");
  await page.keyboard.press("Enter");
  await page.keyboard.type("*2");
  await page.keyboard.press("Enter");
  expect(await evals(page)).toEqual(["1234+1", "1235×2"]);
});
