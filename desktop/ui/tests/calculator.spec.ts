// The Calculator app page (Task 5): Standard, Scientific and Convert tabs, a
// history list, a 15-digit entry cap and the whole keyboard. The page never
// evaluates: every answer comes from the host, here src/lib/mock-appbridge.ts
// (the real one is Rust, tested in pikko-apps-core and in the rig,
// docker/app-tests/t_calculator.sh). 380x600 is the window's size.
import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import type { CalcState } from "../src/gen/apps/CalcState";
import { appCalls, emitApp, mountApp } from "./harness";

const result = (page: Page) => page.getByRole("group", { name: "Result" });

async function serious(page: Page) {
  const r = await new AxeBuilder({ page }).analyze();
  return r.violations
    .filter((v) => v.impact === "serious" || v.impact === "critical")
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
}

async function tab(page: Page, name: "Standard" | "Scientific" | "Convert") {
  await page.getByRole("radio", { name }).click();
}

async function key(page: Page, name: string) {
  await page.getByRole("button", { name, exact: true }).click();
}

test("typing 18500/4 shows 4,625 with Indian grouping", async ({ page }) => {
  await mountApp(page, "calculator");
  await page.keyboard.type("18500/4");
  // The entry is grouped as it is typed, and what is sent is the plain text.
  await expect(result(page)).toHaveText("18,500÷4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("4,625");
  const evals = (await appCalls(page)).filter((c) => c.call === "calc_eval");
  expect(evals).toEqual([
    { call: "calc_eval", args: { expr: "18500÷4", mode: "standard", angle: "degrees" } },
  ]);
  // Lakh and crore grouping.
  await page.keyboard.press("Escape");
  await page.keyboard.type("12345678");
  await expect(result(page)).toHaveText("1,23,45,678");
});

test("western grouping when the locale says so", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("12345678");
  await expect(result(page)).toHaveText("12,345,678");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("12,345,678");
});

test('division by zero shows "Cannot divide by zero"', async ({ page }) => {
  await mountApp(page, "calculator");
  await page.keyboard.type("1/0");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("Cannot divide by zero");
  // The sum is still there to fix, and nothing went into the history.
  await page.keyboard.press("Backspace");
  await expect(result(page)).toHaveText("1÷");
  await page.keyboard.type("4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("0.25");
});

test("scientific sin 30 in degrees is 0.5", async ({ page }) => {
  await mountApp(page, "calculator");
  await tab(page, "Scientific");
  await key(page, "sin");
  await key(page, "3");
  await key(page, "0");
  await key(page, "close bracket");
  await key(page, "Equals");
  await expect(result(page)).toHaveText("0.5");
  const sent = (await appCalls(page)).filter((c) => c.call === "calc_eval");
  expect(sent).toEqual([
    { call: "calc_eval", args: { expr: "sin(30)", mode: "scientific", angle: "degrees" } },
  ]);
  // Radians: the same keys give another answer, and the angle goes with it.
  await page.getByRole("button", { name: "Angle: degrees" }).click();
  await expect(page.getByRole("button", { name: "Angle: radians" })).toBeVisible();
  await page.keyboard.press("Escape");
  await key(page, "cos");
  await key(page, "pi");
  await key(page, "close bracket");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("-1");
});

test("the keys are laid out as drawn: C ± % ÷ on top, 0 . ⌫ = along the foot", async ({ page }) => {
  await mountApp(page, "calculator");
  const labels = await page.locator(".main-keys .key").allTextContents();
  expect(labels).toEqual(["C", "±", "%", "÷", "7", "8", "9", "×", "4", "5", "6", "−", "1", "2", "3", "+", "0", ".", "⌫", "="]);
  // = is one key wide, like the others, and the one blue key.
  const [seven, eq] = await Promise.all([page.locator(".key", { hasText: /^7$/ }).boundingBox(), page.getByRole("button", { name: "Equals" }).boundingBox()]);
  expect(Math.round(eq!.width)).toBe(Math.round(seven!.width));
  await expect(page.getByRole("button", { name: "Equals" })).toHaveCSS("background-color", "rgb(31, 79, 196)");
  // Brackets moved to the scientific keys.
  await expect(page.getByRole("button", { name: "open bracket" })).toHaveCount(0);
  await tab(page, "Scientific");
  await expect(page.getByRole("button", { name: "open bracket" })).toBeVisible();
  await expect(page.getByRole("button", { name: "close bracket" })).toBeVisible();
});

test("± turns the last number round, and an answer too", async ({ page }) => {
  await mountApp(page, "calculator");
  await page.keyboard.type("12");
  await key(page, "plus minus");
  await expect(result(page)).toHaveText("−12");
  await key(page, "plus minus");
  await expect(result(page)).toHaveText("12");
  await page.keyboard.type("*3");
  await key(page, "plus minus");
  await expect(result(page)).toHaveText("12×−3");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("-36");
  await key(page, "plus minus");
  await expect(result(page)).toHaveText("36");
  // After an operator, with no number yet, ± does nothing.
  await page.keyboard.type("+");
  await key(page, "plus minus");
  await expect(result(page)).toHaveText("36+");
});

test("convert km to miles updates both fields", async ({ page }) => {
  await mountApp(page, "calculator");
  await tab(page, "Convert");
  const from = page.getByRole("textbox", { name: "From value" });
  const to = page.getByRole("textbox", { name: "To value" });
  await expect(page.getByRole("combobox", { name: "From unit" })).toHaveValue("km");
  await expect(page.getByRole("combobox", { name: "To unit" })).toHaveValue("mi");
  await from.fill("10");
  await expect(to).toHaveValue("6.21371192237");
  // Typing in the other field works back the other way.
  await to.fill("1");
  await expect(from).toHaveValue("1.609344");
  await page.getByRole("combobox", { name: "To unit" }).selectOption("ft");
  await expect(to).toHaveValue("5,280");
  // Another kind of thing: the units are the host's.
  await page.getByRole("combobox", { name: "Kind" }).selectOption("temperature");
  await expect(page.getByRole("combobox", { name: "From unit" })).toHaveValue("C");
  await from.fill("100");
  await expect(to).toHaveValue("212");
  await from.fill("abc");
  await expect(page.getByRole("alert")).toHaveText("That isn't a sum I can read");
});

test("keyboard only: digits, Enter, Esc clears", async ({ page }) => {
  await mountApp(page, "calculator");
  await page.keyboard.type("2+3");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("5");
  // Carrying on from the answer.
  await page.keyboard.type("*4");
  await expect(result(page)).toHaveText("5×4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("20");
  await page.keyboard.press("Escape");
  await expect(result(page)).toHaveText("0");
  // Percent and brackets, Backspace.
  await page.keyboard.type("(2+3)*4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("20");
  await page.keyboard.press("Escape");
  await page.keyboard.type("50%");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("0.5");
  await page.keyboard.press("Escape");
  await page.keyboard.type("127");
  await page.keyboard.press("Backspace");
  await expect(result(page)).toHaveText("12");
  await page.keyboard.press("Escape");
  await expect(result(page)).toHaveText("0");
  // Enter after a click on a tab still works out the sum.
  await tab(page, "Scientific");
  await page.keyboard.type("6*7");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("42");
});

test("history keeps newest 30", async ({ page }) => {
  await mountApp(page, "calculator");
  for (let i = 0; i < 35; i++) {
    await page.keyboard.type(`${i}+1`);
    await page.keyboard.press("Enter");
  }
  await page.getByRole("button", { name: "History", exact: true }).click();
  const rows = page.getByRole("list", { name: "History" }).getByRole("listitem");
  await expect(rows).toHaveCount(30);
  await expect(rows.first()).toContainText("34+1");
  await expect(rows.first()).toContainText("35");
  await expect(rows.last()).toContainText("5+1");
  // A row brings its answer back to carry on from.
  await rows.first().getByRole("button").click();
  await expect(result(page)).toHaveText("35");
  // Clear empties it, and Esc closes the list.
  await page.getByRole("button", { name: "History", exact: true }).click();
  await page.getByRole("button", { name: "Clear history" }).click();
  await expect(page.getByText("Nothing yet.")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("list", { name: "History" })).toHaveCount(0);
  const saves = (await appCalls(page)).filter((c) => c.call === "calc_save_state");
  const last = saves.at(-1);
  expect(last?.call === "calc_save_state" && last.args.state.history).toEqual([]);
});

test("entry stops at 15 digits", async ({ page }) => {
  await mountApp(page, "calculator", { grouping: "western" });
  await page.keyboard.type("12345678901234567890");
  await expect(result(page)).toHaveText("123,456,789,012,345");
  // A new number after an operator has its own 15.
  await page.keyboard.type("+1234567890123456");
  await expect(result(page)).toHaveText("123,456,789,012,345+123,456,789,012,345");
  // One point only.
  await page.keyboard.press("Escape");
  await page.keyboard.type("1.2.3");
  await expect(result(page)).toHaveText("1.23");
});

test("no ask box and no currency tab", async ({ page }) => {
  await mountApp(page, "calculator");
  for (const name of ["Standard", "Scientific", "Convert"] as const) {
    await tab(page, name);
    await expect(page.getByText(/currency|rupee|US\$/i)).toHaveCount(0);
    await expect(page.getByText(/ask/i)).toHaveCount(0);
    await expect(page.getByRole("button", { name: /ask/i })).toHaveCount(0);
  }
  await expect(page.getByRole("radio")).toHaveCount(3);
  await expect(page.getByRole("textbox", { name: /ask/i })).toHaveCount(0);
  // The page only ever says calc_* and app_* things (and pap_* ones: its
  // tree for the agent, whose one verb, calc.evaluate, is a calc_eval).
  const names = new Set((await appCalls(page)).map((c) => c.call));
  for (const n of names) expect(n).toMatch(/^(calc|app|pap)_/);
});

test("Ctrl+C copies the result", async ({ page }) => {
  await mountApp(page, "calculator");
  await page.evaluate(() => {
    const copied: string[] = [];
    (window as unknown as { __copied: string[] }).__copied = copied;
    document.execCommand = (cmd: string) => {
      if (cmd === "copy") copied.push(window.getSelection()?.toString() || (document.activeElement as HTMLTextAreaElement).value);
      return true;
    };
  });
  await page.keyboard.type("18500/4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("4,625");
  await page.keyboard.press("Control+c");
  expect(await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)).toEqual(["4,625"]);
});

test("Copy result copies the converted value on Convert, and the keypad's result elsewhere", async ({ page }) => {
  await mountApp(page, "calculator");
  await page.evaluate(() => {
    const copied: string[] = [];
    (window as unknown as { __copied: string[] }).__copied = copied;
    document.execCommand = (cmd: string) => {
      if (cmd === "copy") copied.push(window.getSelection()?.toString() || (document.activeElement as HTMLTextAreaElement).value);
      return true;
    };
  });
  const copied = () => page.evaluate(() => (window as unknown as { __copied: string[] }).__copied);
  await page.keyboard.type("18500/4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("4,625");
  await emitApp(page, { event: "menu", data: { item: "edit.copy_result" } });
  expect(await copied()).toEqual(["4,625"]);

  await tab(page, "Convert");
  await page.getByRole("textbox", { name: "From value" }).fill("10");
  await expect(page.getByRole("textbox", { name: "To value" })).toHaveValue("6.21371192237");
  await emitApp(page, { event: "menu", data: { item: "edit.copy_result" } });
  expect(await copied()).toEqual(["4,625", "6.21371192237"]);
});

test("what was kept comes back: tab, angle, history and the converter", async ({ page }) => {
  const saved: CalcState = {
    mode: "scientific",
    angle: "radians",
    history: [{ expr: "6×7", result: "42" }],
    convert: { category: "mass", from: "kg", to: "lb", value: "2" },
  };
  await mountApp(page, "calculator", { saved });
  await expect(page.getByRole("radio", { name: "Scientific" })).toBeChecked();
  await expect(page.getByRole("button", { name: "Angle: radians" })).toBeVisible();
  await page.getByRole("button", { name: "History", exact: true }).click();
  await expect(page.getByRole("list", { name: "History" }).getByRole("listitem")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await tab(page, "Convert");
  await expect(page.getByRole("combobox", { name: "Kind" })).toHaveValue("mass");
  await expect(page.getByRole("textbox", { name: "From value" })).toHaveValue("2");
  await expect(page.getByRole("textbox", { name: "To value" })).toHaveValue("4.4092452437");
  // A change is kept at once.
  const saves = (await appCalls(page)).filter((c) => c.call === "calc_save_state");
  const last = saves.at(-1);
  expect(last?.call === "calc_save_state" && last.args.state.mode).toBe("convert");
});

test("goldens", async ({ page }) => {
  await mountApp(page, "calculator");
  await page.keyboard.type("18500/4");
  await page.keyboard.press("Enter");
  await expect(result(page)).toHaveText("4,625");
  await expect(page).toHaveScreenshot("calc-standard.png");
  expect(await serious(page)).toEqual([]);

  await tab(page, "Scientific");
  await page.keyboard.press("Escape");
  await key(page, "sin");
  await key(page, "3");
  await key(page, "0");
  await key(page, "close bracket");
  await expect(page).toHaveScreenshot("calc-scientific.png");
  expect(await serious(page)).toEqual([]);

  await tab(page, "Convert");
  await page.getByRole("textbox", { name: "From value" }).fill("10");
  await expect(page.getByRole("textbox", { name: "To value" })).toHaveValue("6.21371192237");
  // The page is white now: the engine draws its own boxes and lists light too.
  for (const box of await page.locator(".convert select").all()) await expect(box).toHaveCSS("color-scheme", "light");
  await expect(page).toHaveScreenshot("calc-convert.png");
  expect(await serious(page)).toEqual([]);

  await tab(page, "Standard");
  await page.getByRole("button", { name: "History", exact: true }).click();
  expect(await serious(page)).toEqual([]);
});
