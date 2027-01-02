#!/usr/bin/env bash
# Messages over PAP, in the rig with the test labwc (no Matrix server here;
# desktop/apps/messages/tests/homeserver.sh has one):
#   messages_tree_arrives_over_ring: Messages starts, and its own page's tree
#     comes through its ring, with the sign-in form and the plain "Not
#     supported" note readable
#   no_password_in_the_page: the page has no password field for anything to
#     read or type into; the password is asked by the app host's own prompt
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh

TMP="$(mktemp -d /tmp/cc-pap-messages.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in "$TMP"/*.err "${RIG_OUT:-/nonexistent}"/app-*.log; do [ -f "$f" ] || continue; echo "--- $f" >&2; tail -n 20 "$f" | cut -c -600 >&2; done; }; exec 5>&- 2>/dev/null; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
fail() { echo "$*" >&2; exit 1; }

pap_build "$TMP/pap"
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"
shell_build
app_build
APP_BIN="$(pap_app_bin "$APP_BIN")"
rig_up --trusted
shell_start
pap_admin_up
pap_grant org.pikkoos.Messages 7
export XDG_SESSION_TYPE=wayland HOME="$RIG_RUNTIME/home" GTK_A11Y=atspi
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$HOME"
echo '{}' >"$TMP/guard.json"
rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud >>"$RIG_OUT/agentd.log" 2>&1
rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 20 || fail "agentd did not start"

dump() { # NAME: what the helper reads now
  "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 >"$TMP/$1.jsonl" 2>"$TMP/$1.err" || fail "$1: the read failed"
}
nodes() { jq -c '.nodes[]?' "$TMP/$1.jsonl"; } # NAME
texts() { nodes "$1" | jq -r '.name // empty, (.value | strings)'; } # NAME
rings() { pap_hook "pap count" | jq '.live - .shell'; }

# ---- messages_tree_arrives_over_ring
APP_PAGE="" app_start messages
rig_wait '[ "$(rings)" = 1 ]' 30 || fail "Messages has no scene: $(pap_hook "pap count")"
read_page() {
  dump page
  texts page | grep -q "Sign in to Matrix" && texts page | grep -q "WhatsApp, Signal and iMessage"
}
rig_wait read_page 30 || fail "Messages's page was not read: $(grep 'pap read' "$TMP/page.err") $(nodes page | jq -c '[.role, .name]' | head -n 30)"
grep -Eq "pap read: 1 window\(s\)" "$TMP/page.err" || fail "Messages's own tree was not read: $(grep 'pap read' "$TMP/page.err")"
rig_assert_eq "$(nodes page | jq -r 'select(.role == "Button") | .name' | grep -c '^Sign in…$')" 1 "its Sign in button is there"
rig_assert_eq "$(nodes page | jq -r 'select(.role == "TextInput") | .name // ""' | grep -c '^Server')" 1 "and its Server field"
echo "ok: messages_tree_arrives_over_ring"

# ---- no_password_in_the_page
rig_assert_eq "$(nodes page | jq -r 'select(.role == "PasswordInput") | .name' | wc -l | tr -d ' ')" 0 "the page has no password field"
echo "ok: no_password_in_the_page"
