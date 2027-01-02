// The control centre's sliders, left to right and right to left, with the
// mock bridge in place of the shell.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { mount } from "./harness";

// The control centre's sliders in a right-to-left layout: the fill grows from
// the right, Left raises the value and Right lowers it, and a click or a drag
// counts from the right edge. Up and Down still raise and lower.
const CONTROL_DATA = {
  opened: true,
  bluetooth: true,
  focus: false,
  night_light: false,
  brightness: 70,
  volume: 40,
  outputs: [{ node: 57, name: "Speakers", default: true }],
  device_only: false,
};

async function openControl(page: Page, dir: "ltr" | "rtl") {
  await page.addInitScript((d) => {
    document.addEventListener("DOMContentLoaded", () => (document.documentElement.dir = d));
  }, dir);
  await mount(page, "control", [{ event: "control", data: CONTROL_DATA }], {
    replies: {
      net_wifi_list: { ok: { enabled: true, available: true, switched_off: false, networks: [] } },
      agent_tiers: { ok: [] },
    },
  });
  const bright = page.getByRole("slider", { name: "Brightness" });
  await expect(bright).toHaveAttribute("aria-valuenow", "70");
  expect(await bright.evaluate((el) => getComputedStyle(el).direction)).toBe(dir);
  return bright;
}

/** Where the fill and the thumb's middle sit, as fractions of the track from its left edge. */
async function drawn(slider: Locator) {
  return slider.evaluate((el) => {
    const t = el.querySelector(".slider-track")!.getBoundingClientRect();
    const f = el.querySelector(".slider-fill")!.getBoundingClientRect();
    const h = el.querySelector(".slider-thumb")!.getBoundingClientRect();
    const at = (x: number) => Math.round(((x - t.left) / t.width) * 100);
    return { fillFrom: at(f.left), fillTo: at(f.right), thumb: at(h.left + h.width / 2) };
  });
}

/** Presses the track at `percent` of its width from its left edge, and drags to `to` when given. */
async function pressTrack(page: Page, slider: Locator, percent: number, to?: number) {
  const t = (await slider.locator(".slider-track").boundingBox())!;
  const y = t.y + t.height / 2;
  await page.mouse.move(t.x + (t.width * percent) / 100, y);
  await page.mouse.down();
  if (to !== undefined) await page.mouse.move(t.x + (t.width * to) / 100, y, { steps: 5 });
  await page.mouse.up();
}

test("right-to-left: a slider fills from the right and its arrows are mirrored", async ({ page }) => {
  const bright = await openControl(page, "rtl");
  expect(await drawn(bright)).toEqual({ fillFrom: 30, fillTo: 100, thumb: 30 });
  await bright.focus();
  await page.keyboard.press("ArrowLeft");
  await expect(bright).toHaveAttribute("aria-valuenow", "75");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(bright).toHaveAttribute("aria-valuenow", "65");
  await page.keyboard.press("ArrowUp");
  await expect(bright).toHaveAttribute("aria-valuenow", "70");
  await page.keyboard.press("ArrowDown");
  await expect(bright).toHaveAttribute("aria-valuenow", "65");
  expect(await drawn(bright)).toEqual({ fillFrom: 35, fillTo: 100, thumb: 35 });
});

test("right-to-left: a click and a drag on a slider count from the right", async ({ page }) => {
  const bright = await openControl(page, "rtl");
  // A quarter of the way in from the left is three quarters of the way up.
  await pressTrack(page, bright, 25);
  await expect(bright).toHaveAttribute("aria-valuenow", "75");
  // Dragging to the right lowers it.
  await pressTrack(page, bright, 50, 90);
  await expect(bright).toHaveAttribute("aria-valuenow", "10");
  expect(await drawn(bright)).toEqual({ fillFrom: 90, fillTo: 100, thumb: 90 });
});

test("left-to-right: a slider is as it was", async ({ page }) => {
  const bright = await openControl(page, "ltr");
  expect(await drawn(bright)).toEqual({ fillFrom: 0, fillTo: 70, thumb: 70 });
  await bright.focus();
  await page.keyboard.press("ArrowRight");
  await expect(bright).toHaveAttribute("aria-valuenow", "75");
  await page.keyboard.press("ArrowLeft");
  await expect(bright).toHaveAttribute("aria-valuenow", "70");
  await pressTrack(page, bright, 25);
  await expect(bright).toHaveAttribute("aria-valuenow", "25");
  await pressTrack(page, bright, 50, 90);
  await expect(bright).toHaveAttribute("aria-valuenow", "90");
  expect(await drawn(bright)).toEqual({ fillFrom: 0, fillTo: 90, thumb: 90 });
});
