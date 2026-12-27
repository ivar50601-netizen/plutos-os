# Plutos core

`agentd` is the assistant's core: it turns a plain-words request into typed
tool calls, applies the permission tiers, makes risky changes undoable, and
talks to a local or cloud model. `pikko` is a small command-line client.

- `pikko-agent`: the library with all the logic (tiers, tools, undo, executor, router, models, guard).
- `agentd`: the daemon. Listens on `$XDG_RUNTIME_DIR/pikko/agentd.sock` (mode 0600), one JSON line per message.
- `pikko-ipc`: the messages on the socket. [Its README](pikko-ipc/README.md) is the guide for writing your own client.
- `pikko-input-helper`: the one process that sees the screen and sends mouse and keyboard input; `agentd` starts it as a child ([README](pikko-input-helper/README.md)).
- `pikko-cli`: the `pikko` command (`ask`, `approve`, `undo`, `history`, `updates` and more; `pikko --help` lists them all).

## Try it

```sh
cargo test --workspace
cargo run -p agentd -- --socket /tmp/pikko/agentd.sock --fake-system &
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock ask "brightness up"
cargo run -p pikko-cli -- --socket /tmp/pikko/agentd.sock ask "free up space"
```

`--fake-system` uses pretend system tools and a pretend home folder, so it is
safe to run anywhere.

## Linux integration test

From the repository root:

```sh
docker build -f core/docker/ubuntu-26.04.Dockerfile -t pikko-core-test .
docker run --rm pikko-core-test
```

It builds, runs every test, starts `agentd`, and checks that its idle memory
stays under 60 MB.

## Rules the code keeps

- No free-form shell: external programs run only with a fixed argv, never through `sh -c`.
- Nothing is deleted: cleanup moves files into a staging area so Undo can put them back.
- Anything proposed after reading untrusted content needs the user's OK.
- Keys come only from the system keyring, and text sent to the cloud has secrets masked first.
