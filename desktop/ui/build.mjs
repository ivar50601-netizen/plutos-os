// Bundles each surface in src/surfaces/<name>/index.tsx into
// dist/<name>/{index.html,index.js,index.css}, and each built-in app in
// src/apps/<name>/index.tsx into dist/apps/<name>/{…}, and each app in its own
// folder (desktop/apps/<dir>, listed in ../apps/apps.gen.json with a `page`)
// into dist/apps/<command>/ (pikko-app embeds only
// dist/apps, pikko-shell only the surfaces; the apps' shared frame is
// packages/app (@plutos/app), imported, never an entry point). The HTML has no inline script
// or style (the CSP forbids them): it links index.css and index.js only.
// dist/inputs.sha256 records what the build was made from (see inputsHash),
// so the rig, which has no npm, can tell a stale dist/ (session-tests/shell.sh).
// The test page (src/surfaces/testpage) and the test app (src/apps/testapp)
// are built only for tests, with
// PIKKO_UI_TESTPAGE=1 (`npm run build:test`, the Playwright setup, the rig):
// a release dist/ (pikko-shell's build.rs runs plain `node build.mjs`) has
// none, so it can't be embedded even by mistake.
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import * as esbuild from "esbuild";

// Each page's title (what assistive technology calls the surface).
const TITLES = {
  banners: "Notifications",
  appsgrid: "Apps",
  ccbar: "Computer control",
  cmdbar: "Command bar",
  control: "Control centre",
  dialog: "Screens",
  dock: "Dock",
  firstrun: "Set up Plutos",
  greeter: "Sign in",
  history: "Notification history",
  home: "Plutos",
  lock: "Lock screen",
  menubar: "Menu bar",
  shotbar: "Screenshot bar",
  osd: "Volume and brightness",
  overview: "Overview",
  teach: "Teaching marks",
  ringing: "Alarms and timers",
  testpage: "Plutos test page",
  wallpaper: "Wallpaper",
  // The apps' (dist/apps/<name>).
  browser: "Plutos Browser",
  calculator: "Calculator",
  contacts: "Contacts",
  camera: "Camera",
  calendar: "Calendar",
  docs: "Docs",
  files: "Files",
  music: "Music",
  notes: "Notes",
  office: "Office",
  photos: "Photos",
  sheets: "Sheets",
  slides: "Slides",
  store: "App store",
  made: "App",
  settings: "Settings",
  video: "Video player",
  testapp: "Plutos test app",
  viewer: "Viewer",
  editor: "Text editor",
  convert: "Make Plutos your desktop",
  hwcheck: "Hardware check",
  "viewer/pdf": "PDF viewer",
  browser: "Plutos Browser",
  "browser/popover": "Browser menu",
  "testapp/pap-conformance": "PAP conformance",
};

// The Firefox add-on's PAP scripts (Task 44d): desktop/browser/extension/pap/
// {background,page}.ts, bundled with @plutos/app's pap into dist-addon/pap/, outside
// dist/ (the shell embeds dist/ and must never serve them). Not minified:
// Mozilla reviews what ships, and wants to read it. desktop/browser/
// stage-extension.sh puts them into the add-on. PIKKO_UI_ONLY=addon builds
// these alone (the Firefox test image, the signing job).
// @plutos/app (packages/app) is found by name: tsconfig.json's paths say the
// same for tsc and Playwright.
const ALIAS = { "@plutos/app": resolve("packages/app/src") };
const ADDON_SRC = "../browser/extension/pap";
const ADDON_OUT = "dist-addon/pap";
async function buildAddon() {
  rmSync("dist-addon", { recursive: true, force: true });
  mkdirSync(ADDON_OUT, { recursive: true });
  await esbuild.build({
    entryPoints: { background: `${ADDON_SRC}/background.ts`, page: `${ADDON_SRC}/page.ts` },
    outdir: ADDON_OUT,
    bundle: true,
    format: "iife",
    target: "firefox140",
    minify: false,
    alias: ALIAS,
    nodePaths: [resolve("node_modules")],
    legalComments: "inline",
    charset: "utf8",
    logLevel: "warning",
  });
}
await buildAddon();
if (process.env.PIKKO_UI_ONLY === "addon") {
  console.log(`built the add-on's scripts in ${ADDON_OUT}`);
  process.exit(0);
}

const withTestPage = process.env.PIKKO_UI_TESTPAGE === "1";
const folders = (dir, keep) =>
  existsSync(dir)
    ? readdirSync(dir, { withFileTypes: true })
        .filter((d) => d.isDirectory() && keep(d.name))
        .map((d) => d.name)
        .sort()
    : [];
const surfaces = folders("src/surfaces", (name) => withTestPage || name !== "testpage");
// An app is a folder with an index.tsx; the frame is in packages/app, not here.
const apps = folders(
  "src/apps",
  (name) => !name.startsWith("_") && (withTestPage || name !== "testapp") && existsSync(`src/apps/${name}/index.tsx`),
);

// Apps whose page lives with their feature, outside src/apps: "Make Pikko your
// desktop" (dist/apps/convert) and the hardware check (dist/apps/hwcheck).
const EXTERNAL_APPS = [
  { name: "convert", dir: "../apps/convert/ui" },
  { name: "hwcheck", dir: "../apps/hwcheck/ui" },
].filter((a) => existsSync(`${a.dir}/index.tsx`));

// The apps in their own folders (desktop/apps/<dir>/app.toml), as apps-gen
// lists them: each one with a page is served from dist/apps/<command>, the
// word pikko-app runs it by, and titled with its name.
const APPS_GEN = "../apps/apps.gen.json";
const FRAMEWORK_APPS = JSON.parse(readFileSync(APPS_GEN, "utf8"))
  .apps.filter((a) => a.page)
  .map((a) => ({ name: a.command, entry: a.page, title: a.name }));

// Every app's own UI folder (desktop/apps/*/ui: the external apps' and the
// framework apps', with their generated types), which inputsHash reads.
const APP_UI_DIRS = folders("../apps", (name) => existsSync(`../apps/${name}/ui`)).map((name) => `../apps/${name}/ui`);

rmSync("dist", { recursive: true, force: true });

// The made-app window is the page folder "made" (pikko-app's `made <id>`), and
// besides its own page it builds capability.js, the API the host adds to
// every made app's page.
const pageFolder = (name) => (name === "madeapp" ? "made" : name);
const extraEntries = (name) =>
  name === "madeapp" ? { capability: "src/apps/madeapp/capability.ts" } : {};

// A page of an app that has more than one (the Viewer's PDF page, dist/apps/viewer/pdf,
// served with its own policy: Task 23; the browser's popover, dist/apps/browser/popover, the
// small chrome view its menus open in: Task 45d).
// The test app's PAP conformance target (dist/apps/testapp/pap-conformance,
// Task 26) is one too, in test builds only.
const subpages = ["viewer/pdf", "browser/popover", ...(withTestPage ? ["testapp/pap-conformance"] : [])].filter((p) =>
  existsSync(`src/apps/${p}/index.tsx`),
);

const pages = [
  ...surfaces.map((name) => ({ name, entry: `src/surfaces/${name}/index.tsx`, outdir: `dist/${name}`, extra: {} })),
  ...apps.map((name) => ({
    name: pageFolder(name),
    entry: `src/apps/${name}/index.tsx`,
    outdir: `dist/apps/${pageFolder(name)}`,
    extra: extraEntries(name),
  })),
  ...subpages.map((name) => ({ name, entry: `src/apps/${name}/index.tsx`, outdir: `dist/apps/${name}`, extra: {} })),
  ...EXTERNAL_APPS.map(({ name, dir }) => ({ name, entry: `${dir}/index.tsx`, outdir: `dist/apps/${name}`, extra: {} })),
  ...FRAMEWORK_APPS.map(({ name, entry, title }) => ({ name, entry, outdir: `dist/apps/${name}`, extra: {}, title })),
];
const taken = new Set();
for (const { outdir } of pages) {
  if (taken.has(outdir)) throw new Error(`build.mjs: two pages are built into ${outdir}`);
  taken.add(outdir);
}

for (const { name, entry, outdir, extra, title } of pages) {
  mkdirSync(outdir, { recursive: true });
  await esbuild.build({
    entryPoints: { index: entry, ...extra },
    outdir,
    bundle: true,
    format: "iife",
    target: "es2023",
    minify: true,
    jsx: "automatic",
    jsxImportSource: "preact",
    // The convert page lives outside this folder: its bare imports (preact)
    // resolve here too.
    alias: ALIAS,
    nodePaths: [resolve("node_modules")],
    legalComments: "none",
    charset: "utf8",
    logLevel: "warning",
  });
  const css = existsSync(`${outdir}/index.css`);
  const html = [
    "<!doctype html>",
    '<html lang="en">',
    "<head>",
    '<meta charset="utf-8">',
    `<title>${title ?? TITLES[name] ?? name}</title>`,
    ...(css ? ['<link rel="stylesheet" href="index.css">'] : []),
    '<script defer src="index.js"></script>',
    "</head>",
    '<body><div id="root"></div></body>',
    "</html>",
    "",
  ].join("\n");
  writeFileSync(`${outdir}/index.html`, html);
}
// Plutos Browser's script in a web page (Task 45g): pap-web with the rules
// for a page that isn't ours, bundled alone into dist/pap-outside.js. It is
// outside dist/apps, so no Plutos page serves it (pikko-app embeds only
// dist/apps, pikko-shell only the surfaces); the browser's build.rs embeds
// this one file and the browser adds it to a page, in a script world of its
// own (desktop/apps/browser/src/inject.rs).
await esbuild.build({
  entryPoints: ["src/apps/browser/pap-outside.ts"],
  outfile: "dist/pap-outside.js",
  bundle: true,
  format: "iife",
  target: "es2023",
  minify: true,
  alias: ALIAS,
  nodePaths: [resolve("node_modules")],
  legalComments: "none",
  charset: "utf8",
  logLevel: "warning",
});
// What pdf.js loads at run time, from the package, beside the PDF page: its
// worker, the WebAssembly image decoders, the fonts it draws with (no system
// fonts are used), the character maps and the colour profile. The scripting
// engine (quickjs) and the no-wasm fallbacks are left out: scripts are off,
// and a script from the package would only be refused by the policy.
const PDFJS = "node_modules/pdfjs-dist";
const PDF_OUT = "dist/apps/viewer/pdf";
if (subpages.includes("viewer/pdf")) {
  const take = (from, to) => {
    mkdirSync(`${PDF_OUT}/${to}`, { recursive: true });
    for (const f of readdirSync(`${PDFJS}/${from}`)) {
      if (/\.(pfb|ttf|bcmap|icc|wasm)$/.test(f) && !f.startsWith("quickjs")) {
        copyFileSync(`${PDFJS}/${from}/${f}`, `${PDF_OUT}/${to}/${f}`);
      }
    }
  };
  copyFileSync(`${PDFJS}/build/pdf.worker.min.mjs`, `${PDF_OUT}/pdf.worker.min.mjs`);
  copyFileSync(`${PDFJS}/LICENSE`, `${PDF_OUT}/LICENSE.txt`);
  take("wasm", "wasm");
  take("standard_fonts", "fonts");
  take("cmaps", "cmaps");
  take("iccs", "iccs");
}
writeFileSync("dist/inputs.sha256", `${inputsHash()}\n`);
const allApps = [...apps, ...EXTERNAL_APPS.map((a) => a.name), ...FRAMEWORK_APPS.map((a) => a.name)];
console.log(`built ${surfaces.length} surface(s): ${surfaces.join(", ")}; ${allApps.length} app(s): ${allApps.join(", ")}`);

// sha256 of `sha256sum` over the inputs in C-locale path order, the same as
// `find src packages ../apps/*/ui ../apps/apps.gen.json build.mjs package-lock.json tsconfig.json -type f
//  | LC_ALL=C sort | xargs sha256sum | sha256sum` (every desktop/apps/<dir>/ui
// folder that exists; session-tests/shell.sh runs exactly that).
function inputsHash() {
  const files = [];
  const walk = (dir) => {
    for (const d of readdirSync(dir, { withFileTypes: true })) {
      const p = `${dir}/${d.name}`;
      if (d.isDirectory()) walk(p);
      else if (d.isFile()) files.push(p);
    }
  };
  walk("src");
  walk("packages");
  for (const dir of APP_UI_DIRS) walk(dir);
  files.push(APPS_GEN, "build.mjs", "package-lock.json", "tsconfig.json");
  files.sort((a, b) => (Buffer.from(a) < Buffer.from(b) ? -1 : 1));
  const lines = files
    .map((f) => `${createHash("sha256").update(readFileSync(f)).digest("hex")}  ${f}\n`)
    .join("");
  return createHash("sha256").update(lines).digest("hex");
}
