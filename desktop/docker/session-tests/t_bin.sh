#!/usr/bin/env bash
# Session test: the shell's part of the Bin (Task 28, design 9.2.2). The Bin
# itself (the list, "Moved by Pikko", Restore, Empty Bin) lives in Files and
# is tested in app-tests/t_files_bin.sh. Against the real agentd
# (`--fake-system`: pretend system tools, a pretend home), read through
# AT-SPI and the test hooks.
# - At start the shell purges the trash: only an item binned after Pikko
#   first started and more than 30 days ago goes, with its .trashinfo.
#   Items from before Pikko, an unreadable .trashinfo and a link's target
#   stay; nothing outside the trash's files folder is touched.
# - "free up space" approved on the dock moves agentd's fake-home
#   Downloads/setup.deb.
# - The desktop's Bin icon starts Files' Bin desktop action as an app's own
#   service on the apps' socket (a test Files entry whose Bin action writes
#   a marker); it deletes nothing.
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

# Built first: cargo keeps the real home.
shell_build
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"
SHELLCTL="$PWD/desktop/target/debug/pikko-shellctl"
rig_up
export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
mkdir -p "$XDG_CONFIG_HOME/glib-2.0/settings"
# A home of the test's own, with a trash in it.
export HOME="$RIG_RUNTIME/home"
export XDG_DATA_HOME="$HOME/.local/share"
# Files, as far as the shell can tell: its Bin action writes a marker.
MARKS="$RIG_RUNTIME/marks"
mkdir -p "$XDG_DATA_HOME/applications" "$MARKS"
cat >"$MARKS/mark.py" <<'PY'
import os
import sys

with open(sys.argv[1], "w") as f:
    f.write(" ".join(sys.argv[2:]) + "\n")
    f.write("WAYLAND_DISPLAY=" + os.environ.get("WAYLAND_DISPLAY", "") + "\n")
PY
cat >"$XDG_DATA_HOME/applications/org.pikkoos.Files.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Files
Exec=python3 $MARKS/mark.py $MARKS/files %U
MimeType=inode/directory;
Actions=Bin;

[Desktop Action Bin]
Name=Bin
Exec=python3 $MARKS/mark.py $MARKS/bin --place bin
EOF
TRASH="$XDG_DATA_HOME/Trash"
OUTSIDE="$RIG_RUNTIME/outside"
mkdir -p "$TRASH/files" "$TRASH/info" "$HOME/Documents" "$HOME/Desktop" "$OUTSIDE"
printf 'precious' >"$OUTSIDE/keep.txt"

day=86400
now="$(date +%s)"
date_of() { date -d "@$1" +%Y-%m-%dT%H:%M:%S; }
bin_item() { # NAME ORIGINAL SECONDS-AGO
  printf '%s' "$1" >"$TRASH/files/$1"
  printf '[Trash Info]\nPath=%s\nDeletionDate=%s\n' "$2" "$(date_of $((now - $3)))" >"$TRASH/info/$1.trashinfo"
}
# Pikko first started 60 days ago.
mkdir -p "$XDG_STATE_HOME/pikko"
printf '%s\n' $((now - 60 * day)) >"$XDG_STATE_HOME/pikko/first-start"
bin_item expired.txt "$HOME/Documents/expired.txt" $((45 * day))
bin_item before-pikko.txt "$HOME/Documents/before-pikko.txt" $((90 * day))
bin_item plan.txt "$HOME/Documents/plan.txt" $((1 * day))
bin_item notes.txt "$HOME/Documents/notes.txt" $((2 * day))
printf 'x' >"$TRASH/files/unreadable.txt"
printf 'not a trashinfo' >"$TRASH/info/unreadable.txt.trashinfo"
# An expired link out of the trash: the link goes, its target stays.
ln -s "$OUTSIDE/keep.txt" "$TRASH/files/old-link"
printf '[Trash Info]\nPath=%s\nDeletionDate=%s\n' "$HOME/old-link" "$(date_of $((now - 40 * day)))" \
  >"$TRASH/info/old-link.trashinfo"

rig_spawn "$AGENTD_BIN" --fake-system >>"$RIG_OUT/agentd.log" 2>&1
FAKE_HOME="$XDG_RUNTIME_DIR/pikko/fake-home"
rig_wait '[ -f "$FAKE_HOME/Downloads/setup.deb" ]' 20 ||
  rig_assert_eq "missing" "setup.deb" "agentd's fake home"

# systemd's user manager: an app's own service (StartTransientUnit, run by the
# mock as systemd would) and the apps' socket (not the shell's own).
rig_mock_systemd
ln -s "$(rig_real_display)" "$RIG_RUNTIME/wayland-1"
rig_mock_systemd_units
gdbus call --session -d org.freedesktop.systemd1 -o /org/freedesktop/systemd1 \
  -m org.freedesktop.DBus.Mock.AddProperty org.freedesktop.systemd1.Manager \
  Environment "<['HOME=$HOME', 'WAYLAND_DISPLAY=wayland-1']>" >/dev/null

# The dock's buttons are read here: keep it always shown (it hides itself by
# default, and a hidden dock is out of the accessibility tree).
gsettings set org.pikkoos.appearance dock-autohide false
PIKKO_TEST_NO_DOCK=0 PIKKO_TEST_NO_WALLPAPER=0 shell_start

shell_names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n, inside):
    inside = inside or (n["role"] == "application" and "pikko" in n["name"].lower())
    if inside and n["name"]:
        yield n["role"] + ":" + n["name"]
    for c in n.get("children", []):
        yield from walk(c, inside)

print("\n".join(walk(json.load(sys.stdin), False)))'
}
has() { shell_names | grep -q -- "$1"; }
expect() { # PATTERN TIMEOUT WHAT
  if ! rig_wait "has $(printf %q "$1")" "$2"; then
    shell_names >&2 || true
    tail -20 "$RIG_OUT/shell.log" >&2 || true
    rig_assert_eq "missing" "$1" "$3"
  fi
}
names_in() { find "$1" -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C sort | tr '\n' ' '; }

# ------------------------------------------------------------ the purge
# The purge takes one item at a time, in the folder's own order, and an item's
# .trashinfo after the item: wait for both expired items and their .trashinfo
# (-L: old-link is a link, there even if its target weren't).
gone() { [ ! -e "$1" ] && [ ! -L "$1" ]; }
for item in expired.txt old-link; do
  rig_wait 'gone "$TRASH/files/$item" && gone "$TRASH/info/$item.trashinfo"' 20 ||
    rig_assert_eq "kept" "purged" "the expired Plutos-era item $item goes at start"
done
rig_assert_eq "$(names_in "$TRASH/files")" \
  "before-pikko.txt notes.txt plan.txt unreadable.txt " "only the expired items went"
rig_assert_eq "$(names_in "$TRASH/info")" \
  "before-pikko.txt.trashinfo notes.txt.trashinfo plan.txt.trashinfo unreadable.txt.trashinfo " \
  "with their .trashinfo"
rig_assert_eq "$(cat "$OUTSIDE/keep.txt")" precious "a link's target stays"

# ------------------------------------------------------- free up space
rig_wait '[ "$(shell_json "s[\"indicator\"]")" = "AI on device" ]' 20 ||
  rig_assert_eq "$(shell_json 's["indicator"]')" "AI on device" "agentd is up"
expect '^entry:Ask the computer' 30 "the dock's ask bar"
"$SHELLCTL" focus-ask-bar
sleep 1
rig_type "free up space"
rig_key Return
expect '^push button:Free up\|^button:Free up' 20 "the approval card"
sleep 0.8
rig_key Tab
rig_key Tab
rig_key Return
expect '^button:Undo$\|^push button:Undo$' 30 "the change is done"
rig_assert_eq "$([ -e "$FAKE_HOME/Downloads/setup.deb" ] && echo there || echo moved)" moved \
  "setup.deb was moved"
rig_key Escape
sleep 0.3

# The desktop's Bin icon ("Bin (4)": four items left) starts Files' Bin
# action, as an app's own service on the apps' socket.
shell_test IconKey "Bin (4)" Return
rig_wait '[ -s "$MARKS/bin" ]' 20 || {
  tail -20 "$RIG_OUT/shell.log" >&2
  cat "$RIG_SYSTEMD_CALLS" >&2 || true
  rig_assert_eq "not started" "started" "the Bin icon starts Files' Bin action"
}
rig_assert_eq "$(sed -n 1p "$MARKS/bin")" "--place bin" "the Bin action's own command"
rig_assert_eq "$(sed -n 2p "$MARKS/bin")" "WAYLAND_DISPLAY=wayland-1" "on the apps' socket"
grep -q 'StartTransientUnit "app-pikko-org.pikkoos.Files@[0-9a-f]\{8\}.service"' "$RIG_SYSTEMD_CALLS" ||
  rig_assert_eq "$(grep StartTransientUnit "$RIG_SYSTEMD_CALLS")" "app-pikko-org.pikkoos.Files@….service" \
    "as Files' own service"
rig_assert_eq "$([ -e "$MARKS/files" ] && echo opened || echo no)" no "not Files' main entry"
rig_assert_eq "$(names_in "$TRASH/files")" \
  "before-pikko.txt notes.txt plan.txt unreadable.txt " "opening the Bin deletes nothing"
rig_assert_eq "$(cat "$OUTSIDE/keep.txt")" precious "nothing outside the trash"
