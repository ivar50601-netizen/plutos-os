# pikko-input-helper

The only Plutos process that sees the screen and sends mouse and keyboard
input. `agentd` starts it as its own child and exits it by closing its end, so
nothing else can ask it for anything.

- Talks to `agentd` over a socket pair that `agentd` passes as fd 3
  (`--fd 3`). There is no socket file.
- On Linux a second pair, the PAP fd (`--pap-fd 4`), takes the frames of the
  app trees `agentd` asks for (see [`pap-tree`](../pap-tree) and
  [`pap-schema`](../pap-schema)).
- It is not meant to be started by hand; `--help` says so.

On Linux it needs a Plutos desktop session: the trusted Wayland socket of
`pikko-labwc` (`WAYLAND_DISPLAY`), AT-SPI, and the shell. On macOS it uses the
system's accessibility, screen capture and input calls instead.

## Where things are

| Path | What it is |
|---|---|
| [`src/main.rs`](src/main.rs) | Start-up and the arguments |
| [`src/selftest.rs`](src/selftest.rs), [`src/pikko/selftest.rs`](src/pikko/selftest.rs) | `--selftest`, on macOS and on Linux |
| [`src/server.rs`](src/server.rs) | Serves `agentd` over the socket pair |
| [`src/logic.rs`](src/logic.rs) | Decisions that don't touch the screen (permissions, element names, what to list), tested on every system |
| [`src/walk.rs`](src/walk.rs) | Reads an app's accessibility tree and decides what is hidden whole: what can't be fully read is hidden, not guessed |
| [`src/pikko/`](src/pikko) | The Plutos desktop backend (Linux): screens and screen copies, elements through AT-SPI, key and mouse planning (`keymap`, `xkb`) and input, the shell connection and the pause latch |
| [`src/pap/`](src/pap) | The Plutos Agent Protocol in the helper: the AT-SPI bridge, the desktop tree it merges, the trees apps send of themselves, invokes, wait-for and the browser add-on's way in |
| [`src/mac/`](src/mac) | The macOS backend |
| [`tests/`](tests) | Integration tests, with their fixtures under `tests/fixtures` |
| [`examples/drive.rs`](examples/drive.rs) | A test driver: starts the helper the way `agentd` does, sends it requests and prints the answers |

## What it protects

It describes what it will not show or do, and the tests hold it to that:

- Apps and windows on the never-show list (`~/.config/pikko/never-show.toml`,
  on top of a built-in list) are left out of what the assistant sees. A broken
  list stops the helper, because guessing could show a hidden app.
- Password fields are listed without their contents.
- A window or tree it can't read whole is hidden whole.
- Plutos's own prompts and approval cards are never touched.

## Run it

```sh
cargo run --manifest-path core/Cargo.toml -p pikko-input-helper -- --selftest
```

`--selftest` only reads. On Linux it checks that the desktop's screen socket
can be reached, then lists every window and whether it would be read or hidden
whole. On macOS it checks permissions and screens. Run it from inside a
Plutos desktop session, or it says what it can't reach.

## Tests

From the repository root:

```sh
cargo +1.93.1 test --manifest-path core/Cargo.toml -p pikko-input-helper --locked
cargo +1.93.1 test --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --locked
```

CI runs both. The tests need no compositor, but on Linux building the crate
needs `libxkbcommon` and its development files, and the layout tests read
`xkeyboard-config`'s layouts (`us`, `fr`, ...); on Ubuntu, `libxkbcommon-dev`
and `xkb-data` (as in CI's and the rig's images).

On a Mac they build and run as on Linux, except the Linux-only parts
(Wayland, xkb, AT-SPI), which need Linux.

**`test-hooks` must never be in a shipped build.** It adds seams for tests,
such as a fake shell guard (`--fake-guard`), reading idle stamps, and extra
explanations in the logs. Only the test builds of the rig use it.
