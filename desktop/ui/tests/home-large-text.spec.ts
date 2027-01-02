// Home: with large text the app names keep whole words, and the grid has
// fewer columns to make room (#424).
import { expect, test } from "@playwright/test";
import type { Event } from "../src/gen/Event";
import { emit, mount } from "./harness";

const ASSISTANT: Event = {
  event: "home_assistant",
  data: { mode: "cloud", name: "Plutos", provider: "Aster", person: "Asha", cloud_configured: true, online: true },
};

test("app names keep whole words with large text; the grid makes room", async ({ page }) => {
  /** The app names with a word that is split across lines. */
  const split = () =>
    page.evaluate(() => {
      const out: string[] = [];
      for (const el of document.querySelectorAll<HTMLElement>(".app-name")) {
        const text = el.firstChild;
        if (!text) continue;
        for (const m of (text.textContent ?? "").matchAll(/\S+/g)) {
          const r = document.createRange();
          r.setStart(text, m.index);
          r.setEnd(text, m.index + m[0].length);
          if (new Set([...r.getClientRects()].map((x) => Math.round(x.top))).size > 1) out.push(m[0]);
        }
      }
      return out;
    });
  const columns = () => page.locator(".apps").evaluate((e) => getComputedStyle(e).gridTemplateColumns.split(" ").length);
  await mount(page, "home", [ASSISTANT]);
  await expect(page.locator(".app-name").first()).toBeVisible();
  // At the usual size the grid has its three columns.
  expect(await columns()).toBe(3);
  expect(await split()).toEqual([]);
  for (const text_scale of [1.5, 2]) {
    await emit(page, { event: "a11y", data: { high_contrast: false, reduce_motion: false, text_scale } });
    await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).fontSize)).toBe(`${16 * text_scale}px`);
    await expect.poll(split, `at ${text_scale * 100} %`).toEqual([]);
    expect(await columns()).toBeLessThan(3);
  }
});
