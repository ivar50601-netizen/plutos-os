#!/usr/bin/env bash
# Session test: who may ask the shell to open an app (Shell1.LaunchApp, the
# App store's Open button). Any program on the session bus can call it.
# - A program that isn't pikko-app gets AccessDenied and nothing starts,
#   whatever its name is.
# - The one the shell knows as pikko-app opens the same app, so the refusals
#   are about who asks.
# The shell also wants pikko-app to run in the store's own unit. The rig
# starts its apps in no unit, so a test-hooks shell leaves that part out; it
# is covered by the tests of `app_scope` (desktop/shell-core/src/pap_rights.rs).
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
trap rig_down EXIT

SCHEMA_DIR="$(mktemp -d /tmp/pikko-schemas.XXXXXX)"
glib-compile-schemas --strict --targetdir="$SCHEMA_DIR" "$PWD/desktop/session/data/schemas"
export GSETTINGS_SCHEMA_DIR="$SCHEMA_DIR"
export GSETTINGS_BACKEND=keyfile

shell_build
rig_up
export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
BIN="$RIG_RUNTIME/bin"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME/applications" "$BIN"

# An app to open: it writes a line when it starts.
APP=org.example.Marker.desktop
OPENED="$RIG_RUNTIME/opened"
printf '#!/bin/sh\necho started >>"%s"\n' "$OPENED" >"$BIN/marker"
chmod +x "$BIN/marker"
printf '[Desktop Entry]\nType=Application\nName=Marker\nExec=marker\n' >"$XDG_DATA_HOME/applications/$APP"
export PATH="$BIN:$PATH"

# One program three times: as itself, under the store's name in a folder the
# shell doesn't know, and where the shell looks for pikko-app.
GDBUS="$(readlink -f "$(command -v gdbus)")"
FAKE="$RIG_RUNTIME/fake/pikko-app"
export PIKKO_TEST_APPS_DIR="$RIG_RUNTIME/apps"
mkdir -p "$PIKKO_TEST_APPS_DIR" "$(dirname "$FAKE")"
cp "$GDBUS" "$FAKE"
cp "$GDBUS" "$PIKKO_TEST_APPS_DIR/pikko-app"

rig_mock_systemd
ln -s "$(rig_real_display)" "$RIG_RUNTIME/wayland-1"
rig_mock_systemd_units
gdbus call --session -d org.freedesktop.systemd1 -o /org/freedesktop/systemd1 \
  -m org.freedesktop.DBus.Mock.AddProperty org.freedesktop.systemd1.Manager \
  Environment "<['HOME=$HOME', 'PATH=$PATH', 'WAYLAND_DISPLAY=wayland-1']>" >/dev/null
shell_start

launch_as() { # PROGRAM: LaunchApp called by it, its words and "exit N"
  local rc=0
  "$1" call --session -d org.pikkoos.Shell -o /org/pikkoos/Shell1 \
    -m org.pikkoos.Shell1.LaunchApp "$APP" 2>&1 || rc=$?
  echo "exit $rc"
}
started() { grep -c 'StartTransientUnit "app-pikko-org.example.Marker' "$RIG_SYSTEMD_CALLS" || true; }

for program in "$GDBUS" "$FAKE"; do
  out="$(launch_as "$program")"
  [[ "$out" == *org.freedesktop.DBus.Error.AccessDenied* && "$out" != *"exit 0" ]] ||
    rig_assert_eq "$out" "AccessDenied" "LaunchApp from $program"
done

out="$(launch_as "$PIKKO_TEST_APPS_DIR/pikko-app")"
[[ "$out" == *"exit 0" ]] || rig_assert_eq "$out" "exit 0" "LaunchApp from the store's program"
rig_wait '[ -s "$OPENED" ]' 10 || { cat "$RIG_OUT/shell.log" "$RIG_SYSTEMD_CALLS" >&2; rig_assert_eq "not started" "started" "the app opens"; }
# Once: the refused calls came first and left nothing behind.
rig_assert_eq "$(cat "$OPENED")" started "the app started once"
rig_assert_eq "$(started)" 1 "one service was asked for"

echo "t_launch_app ok"
