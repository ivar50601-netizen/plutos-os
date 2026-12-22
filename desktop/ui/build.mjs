// Bundles each surface in src/surfaces/<name>/index.tsx into
// dist/<name>/{index.html,index.js,index.css}, and each built-in app in
// src/apps/<name>/index.tsx into dist/apps/<name>/{…} (pikko-app embeds only
// dist/apps, pikko-shell only the surfaces; src/apps/_shell is the apps'
// shared frame, imported, never an entry point). The HTML has no inline script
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
  camera: "Camera",
  clock: "Clock",
  monitor: "System monitor",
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
  testapp: "Plutos test app",
  viewer: "Viewer",
  convert: "Make Plutos your desktop",
  hwcheck: "Hardware check",
  "viewer/pdf": "PDF viewer",
  browser: "Plutos Browser",
  "browser/popover": "Browser menu",
  "testapp/pap-conformance": "PAP conformance",
};

// The Firefox add-on's PAP scripts (Task 44d): desktop/browser/extension/pap/
// {background,page}.ts, bundled with lib/pap into dist-addon/pap/, outside
// dist/ (the shell embeds dist/ and must never serve them). Not minified:
// Mozilla reviews what ships, and wants to read it. desktop/browser/
// stage-extension.sh puts them into the add-on. PIKKO_UI_ONLY=addon builds
// these alone (the Firefox test image, the signing job).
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
// An app is a folder with an index.tsx; _shell (the frame) is not one.
const apps = folders(
  "src/apps",
  (name) => !name.startsWith("_") && (withTestPage || name !== "testapp") && existsSync(`src/apps/${name}/index.tsx`),
);

// Apps whose page lives with their feature, outside src/apps (read by
// inputsHash too): "Make Pikko your desktop" (dist/apps/convert) and the hardware
// check (dist/apps/hwcheck).
const EXTERNAL_APPS = [
  { name: "convert", dir: "../apps/convert/ui" },
  { name: "hwcheck", dir: "../apps/hwcheck/ui" },
].filter((a) => existsSync(`${a.dir}/index.tsx`));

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
];

for (const { name, entry, outdir, extra } of pages) {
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
    `<title>${TITLES[name] ?? name}</title>`,
    ...(css ? ['<link rel="stylesheet" href="index.css">'] : []),
    '<script defer src="index.js"></script>',
    "</head>",
    '<body><div id="root"></div></body>',
    "</html>",
    "",
  ].join("\n");
  writeFileSync(`${outdir}/index.html`, html);
}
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
console.log(`built ${surfaces.length} surface(s): ${surfaces.join(", ")}; ${apps.length + EXTERNAL_APPS.length} app(s): ${[...apps, ...EXTERNAL_APPS.map((a) => a.name)].join(", ")}`);

// sha256 of `sha256sum` over the inputs in C-locale path order, the same as
// `find src ../apps/convert/ui ../apps/hwcheck/ui build.mjs package-lock.json tsconfig.json -type f
//  | LC_ALL=C sort | xargs sha256sum | sha256sum` (those folders only when they exist).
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
  for (const { dir } of EXTERNAL_APPS) walk(dir);
  files.push("build.mjs", "package-lock.json", "tsconfig.json");
  files.sort((a, b) => (Buffer.from(a) < Buffer.from(b) ? -1 : 1));
  const lines = files
    .map((f) => `${createHash("sha256").update(readFileSync(f)).digest("hex")}  ${f}\n`)
    .join("");
  return createHash("sha256").update(lines).digest("hex");
}
