// Settings' Language & region page: each language and region is named in its
// own language, and marked with it, so a screen reader reads தமிழ் with a Tamil
// voice. src/lib/mock-appbridge.ts stands in for the app host.
import { expect, test } from "@playwright/test";
import type { LangInfoReply } from "../src/gen/apps/LangInfoReply";
import { mountApp } from "./harness";

const LANGUAGES: LangInfoReply = {
  languages: [
    { code: "en_IN.UTF-8", endonym: "English (India)" },
    { code: "ta_IN.UTF-8", endonym: "தமிழ்" },
    { code: "C.UTF-8", endonym: "C.UTF-8" },
  ],
  language: "en_IN.UTF-8",
  regions: [
    { code: "ta_IN.UTF-8", endonym: "தமிழ் IN" },
    { code: "C.UTF-8", endonym: "C.UTF-8" },
  ],
  region: "ta_IN.UTF-8",
  formats_preview: { number: "1,23,456.78", money: "₹1,23,456.78", date: "25/12/2026", time: "15:30" },
  layouts: [{ kind: "xkb", id: "us" }],
  available_layouts: [{ id: "us", label: "English (US)" }],
  ims: [],
  fcitx5_installed: false,
};

test("each language and region is marked with its own language", async ({ page }) => {
  await mountApp(page, "settings", { page: "language", replies: { lang_info: LANGUAGES } });
  const language = page.getByLabel("Language", { exact: true });
  await expect(language.locator("option", { hasText: "தமிழ்" })).toHaveAttribute("lang", "ta-IN");
  await expect(language.locator("option", { hasText: "English (India)" })).toHaveAttribute("lang", "en-IN");
  // A code with no language in it gets none.
  await expect(language.locator("option", { hasText: "C.UTF-8" })).not.toHaveAttribute("lang");
  const region = page.getByLabel("Region", { exact: true });
  await expect(region.locator("option", { hasText: "தமிழ் IN" })).toHaveAttribute("lang", "ta-IN");
  await expect(region.locator("option", { hasText: "C.UTF-8" })).not.toHaveAttribute("lang");
});
