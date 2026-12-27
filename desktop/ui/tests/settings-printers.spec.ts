// Settings' Printers & scanners page, with src/lib/mock-appbridge.ts in place
// of the app host (the real backend is pikko-settings' print and scan
// modules, tested in Rust). With two printers, each button says which one it
// acts on, so a screen reader user can tell them apart.
import { expect, test, type Page } from "@playwright/test";
import type { PrintListReply } from "../src/gen/apps/PrintListReply";
import { appCalls, mountApp } from "./harness";

const TWO: PrintListReply = {
  available: true,
  printers: [
    { name: "Office laser", state: "idle", is_default: false, actionable: true, ink: [] },
    { name: "Kitchen inkjet", state: "idle", is_default: false, actionable: true, ink: [] },
  ],
};

async function openPrinters(page: Page) {
  await mountApp(page, "settings", {
    page: "printers",
    replies: {
      print_list: TWO,
      print_set_default: TWO,
      print_set_a4: TWO,
      print_discover: { found: [{ token: "f1", name: "Hall copier" }] },
      scan_list: {
        scanners: [
          { token: "s1", name: "Desk scanner" },
          { token: "s2", name: "Office laser scanner" },
        ],
      },
    },
  });
}

async function calls(page: Page, name: string) {
  return (await appCalls(page)).filter((c) => c.call === name);
}

test("each printer's buttons name the printer, and keep their words", async ({ page }) => {
  await openPrinters(page);
  const printers = page.getByRole("list", { name: "Printers", exact: true });
  for (const name of ["Office laser", "Kitchen inkjet"]) {
    await expect(printers.getByRole("button", { name: `Remove ${name}`, exact: true })).toHaveText("Remove");
    await expect(printers.getByRole("button", { name: `Use A4 paper for ${name}`, exact: true })).toHaveText(
      "Use A4 paper",
    );
    await expect(printers.getByRole("button", { name: `Make default: ${name}`, exact: true })).toHaveText(
      "Make default",
    );
  }
  // Each button acts on its own printer.
  await printers.getByRole("button", { name: "Use A4 paper for Kitchen inkjet", exact: true }).click();
  await expect.poll(() => calls(page, "print_set_a4")).toEqual([
    { call: "print_set_a4", args: { name: "Kitchen inkjet" } },
  ]);
  await printers.getByRole("button", { name: "Remove Office laser", exact: true }).click();
  await expect(page.getByRole("alertdialog")).toContainText("Office laser will be taken off this computer.");
});

test("a found printer's Add and each scanner's button name what they act on", async ({ page }) => {
  await openPrinters(page);
  await page.getByRole("button", { name: "Add a printer" }).click();
  const found = page.getByRole("list", { name: "Printers I found" });
  await expect(found.getByRole("button", { name: "Add Hall copier", exact: true })).toHaveText("Add");
  const scanners = page.getByRole("list", { name: "Scanners" });
  await expect(scanners.getByRole("button", { name: "Scan a page with Desk scanner", exact: true })).toHaveText(
    "Scan a page",
  );
  await expect(
    scanners.getByRole("button", { name: "Scan a page with Office laser scanner", exact: true }),
  ).toHaveText("Scan a page");
});
