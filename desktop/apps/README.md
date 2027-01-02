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

The page itself is built from `@plutos/app`: `startApp`, the host client, the
components and the style sheets. Its README is at
[`desktop/ui/packages/app/README.md`](../ui/packages/app/README.md).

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
- `flags`: the launch flags it takes, each `"--word <value>"` with one value
  (Clock: `["--alarm <id>"]`). The host's command line takes each once and
  hands them to the backend's `pub fn parse_launch(flags: &[(String, String)])
  -> Result<serde_json::Value, String>`; an error is said on the command line,
  which fails. The page hears what it made as `launch` in its `app_ready`
  answer, once. A second launch with flags reaches `App::launched_again`
  while the page listens (it has made a call to its own namespaces since its
  `app_ready`); otherwise the page gets it with its next `app_ready`, or with
  that first call. `--place`, `--page` and `--detail` are the host's.
- `top_tabs`: the window draws its own top, with the app's `icon.svg`, its
  name and the tabs `App::top_tabs` names; the page hears the chosen one as
  the event `tab`, and marks one with `app_set_tab`. The page is 40 px less
  tall than `window`. apps-gen writes labwc's window rule for it.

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

## Secrets

No call carries a secret: a page never has a password field of its own.
When a backend needs one (Messages' sign-in), it asks with
`AppCtx::ask_secret`, and the app host shows its own native password prompt
above the window. What was typed comes back as a `plutos_app::Secret`, which
can't be printed, copied or sent, and is wiped when dropped. In tests,
`Harness::answer_secrets` answers as the person would.

## Generating the registries

After adding or changing an app's folder, from `desktop/ui`:

```
npm run apps:gen
```

On Linux, after a rig run, use `CARGO_TARGET_DIR=../../target/host npm run apps:gen`
instead, for the reason given below.

That needs both Rust and Node on your computer. The interface's container
(`desktop/docker/ui-run.sh`) has Node but no Rust, so `npm run apps:gen` fails
there with `cargo: not found`. Without Node, run the same three steps from the
repository root instead:

```
CARGO_TARGET_DIR=target/host cargo run --manifest-path desktop/Cargo.toml --locked -p pikko-apps-gen
CARGO_TARGET_DIR=target/host cargo metadata --manifest-path desktop/Cargo.toml --format-version 1 >/dev/null
desktop/docker/ui-run.sh node scripts/gen-appicons.mjs
```

`CARGO_TARGET_DIR=target/host` keeps your own build files in a folder of their
own: on Linux, after a rig run, the rig's container owns `desktop/target`, and
cargo on your computer can't write there.

The last step runs in the interface's container, which can't write in
`desktop/ui` until you have run the one `find ... chmod` line in
[CONTRIBUTING's set-up](../../CONTRIBUTING.md#set-up), once.

It writes the registries from every `app.toml` (the crate the app host links,
`apps.gen.json` for the UI build, `apps.gen.sh` for the rig's scripts, the
desktop entries, the package's asset lines), updates `desktop/Cargo.lock`, and
regenerates the icon list. Commit what it changes. CI runs it with `--check`
and fails when anything is out of date. Never edit the generated files.

To see whether you need to run it, without writing anything, run this from
`desktop/ui` before you push:

```
npm run apps:check
```

It runs the generator and the icon script with `--check`, changes no file,
and fails, naming everything that is out of date (both checks always run), when a generated file doesn't match
the `app.toml` files and icons. Like `apps:gen`, it needs both Rust and Node
on your computer (the Docker image for the interface has no Rust).

A backend that brings in a third-party crate the repository doesn't use yet
also changes `core/packaging/THIRD-PARTY-NOTICES.txt`: run
`tools/third-party-notices.sh` and commit that too, or CI's `notices` job
fails.

## Tests

- The backend's own: `cargo test -p <its crate>`, through
  `plutos_app::testing::Harness`, with no host and no GLib. What needs GLib
  goes behind the `host` feature; the rig's `cargo-tests.sh` tests every
  backend with it.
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

The build refuses these in a manifest for now: `framed_pages`, any `csp`
other than `"default"` (named exceptions), and `targets = true` (the host
can't hand the files to the app yet). An app that needs one of them stays
where it is for now.
