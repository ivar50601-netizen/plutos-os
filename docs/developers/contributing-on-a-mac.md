# Work on Plutos from a Mac

You don't need a Linux machine to work on the assistant. Its core, the `pikko` command and the desktop's logic build and test on a Mac. CI runs the same tests on macOS. The desktop itself, its screens and the full system test need Linux.

These steps were tried on macOS 26 on Apple silicon.

## Install Rust

You need Apple's command-line tools, for the linker, and Rust from [rustup](https://rustup.rs):

```sh
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Open a new terminal afterwards, so that `cargo` is found.

CI builds with Rust 1.93.1. A newer Rust works, but its `clippy` can warn about code that CI accepts. To see what CI sees:

```sh
rustup toolchain install 1.93.1 --component clippy
cargo +1.93.1 clippy --workspace --all-targets --locked -- -D warnings
```

## Test the core

```sh
git clone https://github.com/plutos-operating-system/plutos-os.git
cd plutos-os/core
cargo test --workspace
```

The first run builds everything and takes several minutes. Later runs are much faster.

## Try the assistant

`--fake-system` uses pretend system tools and a pretend home folder in `/tmp/pikko`, so nothing on your Mac changes. Start it in the background, then talk to it:

```sh
cargo run -p agentd -- --socket /tmp/pikko/agentd.sock --fake-system &
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock ask "brightness up"
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock ask "free up space"
```

"Free up space" asks first. It prints an approval id and the command that says yes:

```sh
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock approve ID
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock undo
```

To save typing, set the socket once and use the program that `cargo run` built:

```sh
export PIKKO_SOCKET=/tmp/pikko/agentd.sock
target/debug/pikko history
```

When you're done, stop it with `kill %1` (or `fg`, then Ctrl+C). Delete `/tmp/pikko` to start again with a fresh pretend home.

## Things that may surprise you

- **Always give the socket.** Without `--socket` or `PIKKO_SOCKET`, `pikko` looks where the installed assistant listens on a Mac, `~/Library/Caches/pikko/agentd.sock`. If you installed Plutos with Homebrew, your commands go to the real assistant, not the pretend one. If you didn't, you see "I couldn't reach the assistant. Is it running?"
- **One assistant per socket.** Starting a second one on the same socket stops with "the assistant is already running, so I won't take over its socket". Stop the first one, or give the second another socket.
- **`/tmp` is `/private/tmp`.** Paths that the assistant prints start with `/private/tmp/pikko`. It's the same folder.

## Test the desktop's logic

The parts of the desktop that don't draw anything also build on a Mac. From the repository root:

```sh
cargo test --manifest-path desktop/Cargo.toml --locked -p pikko-shell-core -p pikko-apps-core -p pikko-app-bridge -p pikko-office -p pikko-ringer -p pikko-signin-core -p pikko-browser-core
```

## What needs Linux

- **The desktop itself.** The shell and the apps use GTK, WebKit and Wayland. `cargo build` on the whole `desktop` folder stops at `glib-sys`, because those libraries aren't on a Mac.
- **The interface tests.** `desktop/docker/ui-run.sh` runs them in a Linux container, so they need Docker. [CONTRIBUTING.md](../../CONTRIBUTING.md#set-up) has the commands.
- **Everything CI checks.** `tools/full-test.sh` needs a Linux x86_64 machine with Docker and KVM. Open a draft pull request instead, and CI runs it for you.
