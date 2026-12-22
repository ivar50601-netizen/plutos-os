#!/usr/bin/env bash
# The example app of the developer guide is read
# the way the guide says: its field, its picture-only button, its rows and
# its status all have names, through the same read as `pikko pap dump`. The
# launcher file is valid, and its name is the window's app id.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-dev-guide.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { cat "$TMP/app.out" "$TMP/dump.err" >&2 2>/dev/null; nodes 2>/dev/null | jq -c "{role, name, value, key, actions}" >&2; }; rig_down; rm -rf "$TMP"' EXIT
: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
APP=org.example.ShoppingList

cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins --examples
DRIVE="$PWD/core/target/debug/examples/drive"
export PIKKO_INPUT_HELPER="$PWD/core/target/debug/pikko-input-helper"

if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "examples/shopping-list/$APP.desktop"
fi

export GTK_A11Y=atspi
rig_up --trusted
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
mkdir -p "$HOME"
echo '{}' >"$TMP/guard.json"
rig_spawn "$PWD/core/target/debug/examples/probe" toplevels >"$TMP/probe.out" 2>"$TMP/probe.err"
# The rig has no systemd: the app runs in the unit the launcher would start
# it in, by its pid, as a session gives every app one. A window in no unit
# is never read (the founder's ruling on PAP Task 41).
# shellcheck disable=SC2154
as_app() { # PROGRAM...
  rig_spawn bash -c 'printf "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-%s@%x.service\n" "$1" "$$" >"$PIKKO_TEST_CGROUP_DIR/$$"; shift; exec "$@"' as-app "$APP" "$@"
}
as_app python3 examples/shopping-list/shopping_list.py >"$TMP/app.out" 2>&1
rig_wait 'jq -e "select(.title == \"Shopping list\" and (.state % 2) == 1)" "$TMP/probe.out" >/dev/null 2>&1' 30 ||
  { cat "$TMP/probe.out" >&2; echo "the example never showed up focused" >&2; exit 1; }
sleep 1

dump() { "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump focused >"$TMP/dump.jsonl" 2>"$TMP/dump.err"; }
nodes() { jq -c '.nodes[]?' "$TMP/dump.jsonl"; }
count() { nodes | jq -c "select($1)" | wc -l | tr -d ' '; }

dump
rig_assert_eq "$(count ".key == \"window.$APP\" and .name == \"Shopping list\"")" 1 "the window is known by its app id"
rig_assert_eq "$(count '.role == "TextInput" and .name == "Item"')" 1 "the field is named by its label"
rig_assert_eq "$(count '.role == "Button" and .name == "Add" and ((.actions // []) | index(1) != null)')" 1 "the picture-only button is named, and can be pressed"
rig_assert_eq "$(count '.role == "Button" and .name == "Delete ticked items"')" 1 "the delete button says what it does"
rig_assert_eq "$(count '.name == "The list is empty"')" 1 "the status can be read"

rig_type "Milk"
rig_key Return
sleep 1
dump
rig_assert_eq "$(count '.role == "CheckBox" and .name == "Milk"')" 1 "a new row is a check box with its name"
rig_assert_eq "$(count '.name == "1 on the list, 0 ticked"')" 1 "the status says what changed"
echo "--- the window, as the assistant reads it"
nodes | jq -c '{role, name, value, key, actions} | with_entries(select(.value != null))'

# Step 3 of the guide: without its one line, the picture-only button has no name.
pkill -f "[s]hopping_list.py" || true
sleep 1
grep -v "add.update_property" examples/shopping-list/shopping_list.py >"$TMP/no_name.py"
as_app python3 "$TMP/no_name.py" >"$TMP/app.out" 2>&1
found=0
for _ in $(seq 20); do
  sleep 1
  dump
  if [ "$(count '.role == "TextInput" and .name == "Item"')" = 1 ] && [ "$(count '.name == "Milk"')" = 0 ]; then found=1; break; fi
done
rig_assert_eq "$found" 1 "the copy without the line is open"
rig_assert_eq "$(count '.role == "Button" and .name == "Add"')" 0 "without the line, no button is called Add"
echo "--- the buttons without the line"
nodes | jq -c 'select(.role == "Button") | {role, name}'
rig_assert_eq "$(count ".role == \"Button\" and ((.name // \"\") == \"\")" | awk '{print ($1 >= 1)}')" 1 "the plus button has no name"
echo "dev guide OK"
