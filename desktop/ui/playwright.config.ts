// Playwright for the shell's surfaces, run in the UI image:
//   desktop/docker/ui-run.sh npx playwright test [name]
// WebKit, like the shell. tests/harness.ts serves the built dist/ (rebuilt
// once by the global setup) with the shell's CSP and a mock bridge.
// Two projects: "ui", the tests in tests/, and "apps", each app's own tests
// in its folder (desktop/apps/<dir>/tests/*.spec.ts). Those sit outside this
// folder, where nothing is installed: tsconfig.json's paths find
// @playwright/test and @axe-core/playwright for them in node_modules here
// (their ES module entries), and desktop/apps/package.json makes them ES
// modules, as the tests here are.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  tsconfig: "./tsconfig.json",
  globalSetup: "./tests/global-setup.ts",
  projects: [
    // Goldens sit next to the tests by name: tests/goldens/menubar.png.
    { name: "ui", testDir: "tests", snapshotPathTemplate: "{testDir}/goldens/{arg}{ext}" },
    // An app's goldens sit in its tests folder: desktop/apps/<dir>/tests/goldens/.
    {
      name: "apps",
      testDir: "../apps",
      testMatch: "*/tests/*.spec.ts",
      snapshotPathTemplate: "{testDir}/{testFileDir}/goldens/{arg}{ext}",
    },
  ],
  forbidOnly: true,
  reporter: "list",
  use: {
    browserName: "webkit",
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 1,
    colorScheme: "dark",
    reducedMotion: "no-preference",
  },
  expect: {
    // A full-size photo behind glass takes about a second a picture on a busy computer.
    timeout: 10_000,
    toHaveScreenshot: { animations: "disabled", caret: "hide", maxDiffPixelRatio: 0.002 },
  },
});
