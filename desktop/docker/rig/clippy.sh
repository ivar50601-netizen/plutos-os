#!/usr/bin/env bash
# Clippy (-D warnings, with and without the test-hooks feature) for the crates
# that link GTK, WebKit or Wayland (pikko-session, pikko-web-host, pikko-shell,
# pikko-lock, pikko-app-host, pikko-terminal, pikko-browser, and the framework
# apps' registry and backends, with their GIO `host` feature), which only build in the rig. ci.yml's
# desktop-lint job runs it on every pull request, and cargo-tests.sh before
# its tests; locally:
#   desktop/docker/ui-run.sh npm run build:test
#   desktop/docker/rig-run.sh desktop/docker/rig/clippy.sh
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
shell_ui_ready

M=(--manifest-path desktop/Cargo.toml --locked)
# The framework apps (desktop/apps/apps.gen.sh lists their backends): the
# registry, and each backend with its `host` feature, so a new app needs no
# change here.
# shellcheck source=../../apps/apps.gen.sh
. desktop/apps/apps.gen.sh
APPS=(-p pikko-apps-registry)
HOST=""
for c in $APPS_GEN_CRATES; do
  APPS+=(-p "$c")
  HOST+="$c/host,"
done
# pikko-terminal without test-hooks has methods only the hooks use (dead code);
# it is linted with them below.
cargo clippy "${M[@]}" -p pikko-session -p pikko-web-host -p pikko-shell -p pikko-lock -p pikko-app-host -p pikko-browser -p pikko-fetch "${APPS[@]}" --features "${HOST%,}" --all-targets -- -D warnings
cargo clippy "${M[@]}" -p pikko-shell -p pikko-lock -p pikko-session -p pikko-web-host -p pikko-app-host -p pikko-terminal -p pikko-browser -p pikko-fetch "${APPS[@]}" --features \
  "${HOST}"pikko-shell/test-hooks,pikko-lock/test-hooks,pikko-session/test-hooks,pikko-web-host/test-hooks,pikko-app-host/test-hooks,pikko-terminal/test-hooks,pikko-browser/test-hooks,pikko-apps-registry/test-hooks --all-targets -- -D warnings
echo "RIG CLIPPY PASSED"
# What an app's backend reads from the internet goes through pikko-fetch, so its
# tests run wherever this does, on every pull request too. They need no desktop.
cargo test "${M[@]}" -p pikko-fetch
