#!/usr/bin/env bash
# The Linux secret store (pikko_agent::secrets::KeyringStore, through
# core/pikko-agent/examples/secret_rig.rs) against a real Secret Service: the
# test's own gnome-keyring (unlocked, a throwaway password, a temporary HOME)
# on a private session bus. secret-tool checks what the keyring really holds.
#   stores_and_reads_back
#   delete_removes_it                  (get and secret-tool both find nothing)
#   delete_removes_every_copy          (a copy in the session collection too)
#   delete_of_a_missing_secret_is_fine
#   errors_never_quote_the_value       (no keyring: set fails, says why, never
#                                       quotes the value)
#   secret_never_in_a_log
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-secret-store.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { echo "--- keyring.log"; tail -n 40 "$TMP/keyring.log" >&2 2>/dev/null; }; rig_down; rm -rf "$TMP"' EXIT

# This run's own value, so a hit anywhere below is this run's leak. Never echoed.
VALUE="sk-test-$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')"
NAME="cc-secret-store-$$"

cargo build --quiet --manifest-path core/Cargo.toml -p pikko-agent --example secret_rig
SECRET_RIG="$PWD/core/target/debug/examples/secret_rig"

# ---- a private session bus and the test's own keyring, unlocked
export HOME="$TMP/home" XDG_DATA_HOME="$TMP/home/.local/share" XDG_RUNTIME_DIR="$TMP/run"
mkdir -p "$XDG_DATA_HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$TMP/run/bus"
rig_spawn dbus-daemon --session --nofork --nopidfile --address="$DBUS_SESSION_BUS_ADDRESS"
rig_wait '[ -S "$TMP/run/bus" ]' 10 || { echo "the session bus did not start" >&2; exit 1; }
rig_spawn sh -c 'printf %s throwaway-test-keyring | exec gnome-keyring-daemon --foreground --unlock --components=secrets' >"$TMP/keyring.log" 2>&1
rig_wait 'rig_bus_has session org.freedesktop.secrets' 20 || { echo "the test keyring did not start" >&2; exit 1; }

lookup() { # what the keyring holds for NAME, as KeyringStore files it
  secret-tool lookup application pikko name "$NAME" 2>/dev/null || true
}
rig_get() { # what KeyringStore reads back; "none" when it finds nothing
  local out rc=0
  out="$("$SECRET_RIG" get "$NAME" 2>>"$TMP/rig.err")" || rc=$?
  if [ "$rc" -eq 3 ]; then echo none; elif [ "$rc" -eq 0 ]; then printf '%s' "$out"; else echo "error $rc"; fi
}

# ---- stores_and_reads_back
printf '%s\n' "$VALUE" | "$SECRET_RIG" set "$NAME" 2>>"$TMP/rig.err"
[ "$(rig_get)" = "$VALUE" ] || { echo "KeyringStore did not read back what it stored" >&2; exit 1; }
[ "$(lookup)" = "$VALUE" ] || { echo "the keyring does not hold what KeyringStore stored" >&2; exit 1; }
echo "stores_and_reads_back OK"

# ---- delete_removes_it
"$SECRET_RIG" delete "$NAME" 2>>"$TMP/rig.err" || { echo "delete failed: $(tail -n 1 "$TMP/rig.err")" >&2; exit 1; }
rig_assert_eq "$(rig_get)" none "KeyringStore finds nothing after delete"
rig_assert_eq "$(lookup)" "" "the keyring holds nothing after delete"
echo "delete_removes_it OK"

# ---- delete_removes_every_copy
# One copy in the default collection (KeyringStore's own) and one that
# secret-tool puts in the in-memory session collection: get searches both,
# so delete must remove both.
printf '%s\n' "$VALUE" | "$SECRET_RIG" set "$NAME" 2>>"$TMP/rig.err"
printf '%s' "$VALUE" | secret-tool store --collection=session --label="Pikko: $NAME" application pikko name "$NAME"
copies="$(secret-tool search --all application pikko name "$NAME" 2>/dev/null | grep -c '^\[/' || true)"
rig_assert_eq "$copies" 2 "two copies before delete"
"$SECRET_RIG" delete "$NAME" 2>>"$TMP/rig.err" || { echo "delete failed: $(tail -n 1 "$TMP/rig.err")" >&2; exit 1; }
copies="$(secret-tool search --all application pikko name "$NAME" 2>/dev/null | grep -c '^\[/' || true)"
rig_assert_eq "$copies" 0 "no copy after delete"
rig_assert_eq "$(rig_get)" none "KeyringStore finds nothing after delete"
echo "delete_removes_every_copy OK"

# ---- delete_of_a_missing_secret_is_fine
"$SECRET_RIG" delete "$NAME" 2>>"$TMP/rig.err" || { echo "deleting a missing secret failed" >&2; exit 1; }
echo "delete_of_a_missing_secret_is_fine OK"

# ---- errors_never_quote_the_value
rc=0
printf '%s\n' "$VALUE" | DBUS_SESSION_BUS_ADDRESS="unix:path=$TMP/run/no-bus" "$SECRET_RIG" set "$NAME" 2>"$TMP/nobus.err" || rc=$?
rig_assert_eq "$rc" 1 "set with no keyring fails"
grep -q "I couldn't save that securely: the keyring" "$TMP/nobus.err" || { echo "set with no keyring said: $(cat "$TMP/nobus.err")" >&2; exit 1; }
rc=0
DBUS_SESSION_BUS_ADDRESS="unix:path=$TMP/run/no-bus" "$SECRET_RIG" delete "$NAME" 2>>"$TMP/nobus.err" || rc=$?
rig_assert_eq "$rc" 1 "delete with no keyring fails"
if grep -qF -- "$VALUE" "$TMP/nobus.err"; then echo "an error quoted the value" >&2; exit 1; fi
echo "errors_never_quote_the_value OK"

# ---- secret_never_in_a_log
# The keyring daemon's log, every error this test kept and the home folder
# (the login keyring's file is encrypted) hold no trace of this run's value.
LEAKS="$(grep -rlF -- "$VALUE" "$TMP" 2>/dev/null || true)"
rig_assert_eq "$LEAKS" "" "no log or file holds the value"
echo "secret_never_in_a_log OK"

echo "secret_store OK"
