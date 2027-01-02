#!/usr/bin/env bash
# The Rust tests and clippy for the crates that link GTK, WebKit or Wayland
# (pikko-session, pikko-web-host, pikko-shell, pikko-lock, pikko-browser, ...), which only
# build here. CI's
# desktop-session job runs it; locally:
#   desktop/docker/ui-run.sh npm run build:test
#   desktop/docker/rig-run.sh desktop/docker/rig/cargo-tests.sh
# The rig has no npm, so pikko-shell embeds the prebuilt desktop/ui/dist.
# pikko-web-host's and pikko-browser's WebKit tests need a display: they run
# under the rig's headless labwc. Clippy (desktop/docker/rig/clippy.sh) runs
# first, with and without the test-hooks feature (the rig builds the shell and
# the session with it; packages never do).
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
shell_ui_ready

desktop/docker/rig/clippy.sh

M=(--manifest-path desktop/Cargo.toml --locked)
CRATES=(-p pikko-session -p pikko-web-host -p pikko-shell -p pikko-lock -p pikko-app-host -p pikko-terminal -p pikko-browser -p pikko-webapps -p pikko-appmenu)
trap rig_down EXIT
rig_up
cargo test "${M[@]}" "${CRATES[@]}"
# The framework apps' backends (desktop/apps/apps.gen.sh lists them) with the
# `host` feature the app host links them with: what needs GLib is tested here.
# shellcheck source=../../apps/apps.gen.sh
. desktop/apps/apps.gen.sh
APPS=()
HOST=""
for c in $APPS_GEN_CRATES; do
  APPS+=(-p "$c")
  HOST+="$c/host,"
done
# The tests that write the pages' TypeScript types (ui/gen) write them in a
# scratch folder: the source may belong to another user here. desktop-logic
# checks the committed ones.
TS_OUT="$(mktemp -d /tmp/pikko-ts.XXXXXX)"
mkdir -p "$TS_OUT/backend/bindings"
export TS_RS_EXPORT_DIR="$TS_OUT/backend/bindings"
cargo test "${M[@]}" "${APPS[@]}" --features "${HOST%,}"
echo "RIG CARGO TESTS PASSED"
