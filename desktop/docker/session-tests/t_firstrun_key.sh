#!/usr/bin/env bash
# Session test: Continue on first-run's key screen (#421), the real shell and
# the real agentd (--fake-system keeps the key in memory).
# - A typed key: Continue saves it, the way Save key does, and moves on.
# - A save already on its way (agentd is held with SIGSTOP): Continue is
#   refused with "Plutos is already saving a key." and the screen stays.
# - A key agentd can't take (agentd is gone): Continue is refused with the
#   words Save key would show, and the screen stays.
# The throwaway keys typed here are generated per run and never stored.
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
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"

rig_up
export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
mkdir -p "$XDG_CONFIG_HOME/glib-2.0/settings"
# First-run is what this test is about (the rig leaves it out by default).
unset PIKKO_NO_FIRST_RUN

start_agentd() {
  rig_spawn "$AGENTD_BIN" --fake-system >>"$RIG_OUT/agentd.log" 2>&1
  AGENTD="$RIG_LAST_PID"
}
start_agentd
shell_start

info() { shell_json "s['first_run'] and s['first_run'].get('$1')"; }
call() { shell_call_as first_run "{\"id\":1,\"body\":{\"call\":\"$1\"${2-}}}"; }
err_of() { json_get "$1" 'j.get("err")'; }
key_len() { json_get "$(shell_test NativeSlotState first_run)" 'j["entry_len"]'; }
key_placed() {
  json_get "$(shell_test NativeSlotState first_run 2>/dev/null || echo '{"slots":[]}')" \
    '[x["slot"] for x in j["slots"]] == ["key"]'
}
type_key() { # TEXT
  if ! rig_wait '[ "$(key_placed)" = True ]' 30; then
    tail -30 "$RIG_OUT/shell.log" >&2 || true
    rig_assert_eq "$(key_placed)" True "the key field is on the key screen"
  fi
  rig_type "$1"
  if ! rig_wait '[ "$(key_len)" = '"${#1}"' ]' 15; then
    rig_assert_eq "$(key_len)" "${#1}" "the typed key is in the native field"
  fi
}

if ! rig_wait '[ "$(info step)" = where ]' 30; then
  tail -30 "$RIG_OUT/shell.log" >&2 || true
  rig_assert_eq "$(info step)" where "first-run opens on its first screen"
fi
call first_run_set_places ',"args":{"places":"device_and_cloud"}' >/dev/null
call first_run_next >/dev/null
rig_wait '[ "$(info step)" = key ]' 10 || rig_assert_eq "$(info step)" key "Continue reaches the key screen"

# A typed key: Continue saves it and moves on.
type_key "fx-$RANDOM$RANDOM"
reply="$(call first_run_next)"
rig_assert_eq "$(err_of "$reply")" None "Continue with a typed key is not refused"
rig_assert_eq "$(info step)" model "Continue with a typed key moves on"
rig_assert_eq "$(info key_saved)" True "Continue saved the typed key"
rig_assert_eq "$(info key_field_empty)" True "the key field is empty afterwards"

# A save on its way: Continue waits for it instead of moving on.
call first_run_back >/dev/null
rig_wait '[ "$(info step)" = key ]' 10 || rig_assert_eq "$(info step)" key "Back returns to the key screen"
type_key "fx-$RANDOM$RANDOM"
kill -STOP "$AGENTD"
call first_run_save_key >"$RIG_OUT/save-reply.json" &
SAVE=$!
# The save has read and emptied the field: it is waiting for agentd.
if ! rig_wait '[ "$(key_len)" = 0 ]' 10; then
  kill -CONT "$AGENTD"
  rig_assert_eq "$(key_len)" 0 "Save key took the key"
fi
reply="$(call first_run_next)"
kill -CONT "$AGENTD"
rig_assert_eq "$(err_of "$reply")" "Plutos is already saving a key." "Continue during a save is refused"
rig_assert_eq "$(info step)" key "Continue during a save keeps the key screen"
wait "$SAVE"
rig_assert_eq "$(err_of "$(cat "$RIG_OUT/save-reply.json")")" None "the save itself finishes"

# A key agentd can't take: Continue says so and stays.
type_key "fx-$RANDOM$RANDOM"
kill "$AGENTD"
rig_wait '! kill -0 "$AGENTD" 2>/dev/null' 10 || rig_assert_eq "running" "gone" "agentd"
reply="$(call first_run_next)"
words="$(err_of "$reply")"
if [ "$words" = None ] || [ -z "$words" ]; then
  rig_assert_eq "$reply" "a refusal" "Continue with a key that isn't saved is refused"
fi
rig_assert_eq "$(info step)" key "Continue with a key that isn't saved keeps the key screen"
kill -0 "$SHELL_PID" || rig_assert_eq "exited" "running" "the shell"
echo "t_firstrun_key: ok"
