# Built-in apps in their own folders

A built-in app can live in one folder here, `desktop/apps/<dir>/`, with its
manifest, icon, backend, page and tests together. The build finds it from that
folder: nothing else names it by hand except two reviewed lines of rights
(below). The System monitor (`monitor/`) is the first app made this way; copy
it.

Most of the other folders here (browser, camera, office and so on) are older
apps and their data. They don't follow this layout yet.

## Starting one

`create-plutos-app` writes a new app's folder: a short list (a field, an Add
button, the list), with its manifest, icon, backend, page and tests. From the
repository's root:

```
cargo run --manifest-path desktop/Cargo.toml -p create-plutos-app -- voice-memo
```

- `--page-only` leaves out the backend; `--title "Voice memo"` and `--id`
  set the name and the id (`org.pikkoos.VoiceMemo` by default).
- It refuses a name an app here already has, an old app's command word
  (`LEGACY_COMMANDS`), and an id or namespace already given.
- It prints the app's two rights lines (below) for you to add by hand, and
  what to run next. It never edits the rights files.
- `--outside <folder> --id <your id>` writes an app that isn't built in:
  page-only, with no namespace of its own. The host can't run one yet.

## The folder

```
desktop/apps/<dir>/
  app.toml            the manifest (below)
  icon.svg            its icon; every app has its own
  backend/            optional: a Rust crate that answers the page's calls
    Cargo.toml        publish = false; a `host` feature for anything that needs GLib
    src/lib.rs        the app's Call type and its plutos_app::App
    tests/
  ui/                 optional: the page
    index.tsx         the page's entry; the build picks it up when it exists
    gen/              the backend's TypeScript types, written by its tests (ts-rs)
  tests/
    *.spec.ts         Playwright tests of the page (the "apps" project)
    t_*.sh            rig tests, run by desktop/docker/app-tests/run.sh by name
```

## The manifest

`app.toml` says who the app is and how it starts. For example, the monitor's:

```toml
id = "org.pikkoos.Monitor"
name = "System monitor"
command = "monitor"
comment = "See what each app is using, and quit one that slows the computer down"
window = { width = 720, height = 600 }
targets = false
categories = ["System", "Monitor"]
keywords = ["task manager", "activity", "processes", "memory", "cpu", "slow"]
owns = ["monitor"]
```

- `id`: reverse-DNS; also its bus name and its desktop entry's name.
- `name`: the window title and the launcher's name.
- `command`: it runs as `pikko-app <command>`; the page is built into
  `dist/apps/<command>/`. `aliases` are other words for it.
- `window`: the window's size, which the Playwright tests use too.
- `targets`: whether it opens the files and addresses on its command line
  (not supported yet: leave it out or `false`).
- `categories`, `comment`, `keywords`: for the launcher.
- `owns`: the call namespaces its backend answers. Left out, it is the
  command's name when there is a backend, and none when there isn't.
- `pap`: whether its page publishes its tree over PAP (yes when left out).

`core/plutos-app/src/manifest.rs` holds the rules for each field (lengths,
characters, the words a command can't be). Unknown keys are refused. A
command or alias can't be an old app's word either (`LEGACY_COMMANDS`, in
`desktop/app-bridge/src/call.rs`).

## Rights: two reviewed lines, by hand

An app needs two lines, in two files written by hand and reviewed by their
owner (`.github/CODEOWNERS`):

- `APP_NAMESPACES`, in `core/pikko-ipc/src/app_rights.rs`: the namespaces it
  may own. One line, `("<id>", &["<namespace>"])`, in id order; the build
  refuses an `owns` it doesn't list. A namespace belongs to one app only, and
  `app`, `pap` and anything starting `app_` or `pap_` are the host's.
- `BUILTIN_APPS`, in `core/pikko-ipc/src/pap_rights.rs`: built-in PAP rights
  and the Apps grid's Built in list. One line, `"<id>",` in id order. The
  build refuses an app without it. It gives the app built-in PAP rights, so it
  is a separate choice, reviewed on its own.

## Generating the registries

After adding or changing an app's folder, from `desktop/ui`:

```
npm run apps:gen
```

It writes the registries from every `app.toml` (the crate the app host links,
`apps.gen.json` for the UI build, `apps.gen.sh` for the rig's scripts, the
desktop entries, the package's asset lines), updates `desktop/Cargo.lock`, and
regenerates the icon list. Commit what it changes. CI runs it with `--check`
and fails when anything is out of date. Never edit the generated files.

A backend that brings in a third-party crate the repository doesn't use yet
also changes `core/packaging/THIRD-PARTY-NOTICES.txt`: run
`tools/third-party-notices.sh` and commit that too, or CI's `notices` job
fails.

## Tests

- The backend's own: `cargo test -p <its crate>`, through
  `plutos_app::testing::Harness`, with no host and no GLib.
- The page's: `desktop/apps/<dir>/tests/*.spec.ts`, which import the
  harness from `../../../ui/tests/harness`. `npx playwright test` in
  `desktop/ui` runs them as the "apps" project. (`desktop/apps/package.json`
  only makes them ES modules; nothing is installed here.)
- In the rig: `desktop/apps/<dir>/tests/t_<name>.sh`, as the tests in
  `desktop/docker/app-tests/` are written. `run.sh <name>` runs one, and
  `run.sh` with no names runs them all, these included. The test sits deeper
  than those, so its `cd` to the repository and its `# shellcheck source=`
  paths differ: copy the first lines of `monitor/tests/t_monitor.sh`.

## Not supported yet

The build refuses these in a manifest for now: `flags` (launch flags),
`framed_pages`, `top_tabs`, any `csp` other than `"default"` (named
exceptions), and `targets = true` (the host can't hand the files to the app
yet). An app that needs one of them stays where it is for now.
