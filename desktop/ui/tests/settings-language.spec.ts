// Settings' Language & region page, with src/lib/mock-appbridge.ts in place
// of the app host (the real backend is pikko-settings' lang module, tested in
// Rust). Every list comes from the host, and every change is one call whose
// answer is the page as saved.
import { expect, test, type Page } from "@playwright/test";
import type { LangInfoReply } from "../src/gen/apps/LangInfoReply";
import { appCalls, mountApp } from "./harness";

const LANG: LangInfoReply = {
  languages: [
    { code: "en_IN.UTF-8", endonym: "English (India)" },
    { code: "ta_IN.UTF-8", endonym: "தமிழ்" },
  ],
  language: "en_IN.UTF-8",
  regions: [{ code: "en_IN.UTF-8", endonym: "English (India) IN" }],
  region: "en_IN.UTF-8",
  formats_preview: { number: "1,23,456.78", money: "₹1,23,456.78", date: "25/12/2026", time: "3:30 pm" },
  layouts: [
    { kind: "xkb", id: "us" },
    { kind: "xkb", id: "in+tam" },
    { kind: "xkb", id: "ara" },
  ],
  available_layouts: [
    { id: "us", label: "English (US)" },
    { id: "in+tam", label: "Tamil" },
    { id: "ara", label: "Arabic" },
    { id: "fr", label: "French" },
  ],
  ims: [],
  fcitx5_installed: false,
};

async function openLanguage(page: Page, over: Record<string, unknown> = {}) {
  await mountApp(page, "settings", { page: "language", replies: { lang_info: LANG, ...over } });
}

async function calls(page: Page, name: string) {
  return (await appCalls(page)).filter((c) => c.call === name);
}

const layoutNames = (page: Page) =>
  page.getByRole("region", { name: "Keyboard layouts" }).getByRole("listitem").locator(".lang-name");

test("moving a layout sends lang_set_layouts in the new order", async ({ page }) => {
  const after = { ...LANG, layouts: [LANG.layouts[0]!, LANG.layouts[2]!, LANG.layouts[1]!] };
  await openLanguage(page, { lang_set_layouts: after });
  await expect(layoutNames(page)).toHaveText(["English (US)", "Tamil", "Arabic"]);
  // The first can't go up and the last can't go down.
  await expect(page.getByRole("button", { name: "Move English (US) up" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Move Arabic down" })).toBeDisabled();
  await page.getByRole("button", { name: "Move Arabic up" }).click();
  await expect.poll(() => calls(page, "lang_set_layouts")).toEqual([
    {
      call: "lang_set_layouts",
      args: {
        sources: [
          { kind: "xkb", id: "us" },
          { kind: "xkb", id: "ara" },
          { kind: "xkb", id: "in+tam" },
        ],
      },
    },
  ]);
  await expect(layoutNames(page)).toHaveText(["English (US)", "Arabic", "Tamil"]);
});

test("moving a layout down sends the new order too", async ({ page }) => {
  await openLanguage(page);
  await page.getByRole("button", { name: "Move English (US) down" }).click();
  await expect.poll(() => calls(page, "lang_set_layouts")).toEqual([
    {
      call: "lang_set_layouts",
      args: {
        sources: [
          { kind: "xkb", id: "in+tam" },
          { kind: "xkb", id: "us" },
          { kind: "xkb", id: "ara" },
        ],
      },
    },
  ]);
});

test("a refusal is shown, and the page asks the host for lang_info again", async ({ page }) => {
  await openLanguage(page, { lang_set_layouts: { err: "The keyboard layouts couldn't be saved. Try again." } });
  await expect.poll(async () => (await calls(page, "lang_info")).length).toBe(1);
  await page.getByRole("button", { name: "Move Tamil up" }).click();
  await expect(page.getByRole("alert")).toHaveText("The keyboard layouts couldn't be saved. Try again.");
  await expect.poll(async () => (await calls(page, "lang_info")).length).toBe(2);
  // The page shows what the host has, not the refused order.
  await expect(layoutNames(page)).toHaveText(["English (US)", "Tamil", "Arabic"]);
});
