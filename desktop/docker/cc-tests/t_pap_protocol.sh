#!/usr/bin/env bash
# plutos_agent_v1 (Tasks 20 and 21): an app (the probe's pap-provider, on an
# apps' socket) hands pikko-labwc a sealed memfd ring for its window; a
# consumer (the probe's pap-consumer, on the trusted socket) gets it while
# the app's identity has the see right, which only the admin (the shell) sets.
#
# The probe is copied under the names the compositor's bind rules look at:
# pap-conformance (the consumer, test-hook builds only), pikko-shell (the
# admin) and pikko-input-helper, started by a copy of bash called agentd (the
# consumer, every build). An app's identity is the scope of its cgroup; the
# rig has no systemd, so the test-hook build reads a provider's cgroup text
# from $PIKKO_LABWC_TEST_CGROUP_DIR/<pid> (as_app writes it).
#
# Session 1, the test-hook build:
#   consumer_global_absent_on_apps_socket
#   provider_global_present_on_apps_socket
#   only_pikko_shell_binds_admin
#   only_agentds_helper_binds_consumer
#   pap_conformance_binds_consumer_only_with_test_hooks (the C bind rule run
#     with the hooks flag on and off; session 2 shows the release build)
#   scope_vectors_agree_in_rust_and_c (core/pikko-input-helper's vector
#     file, through the compositor's own cgroup reader)
#   app_without_see_never_reaches_consumer (and the app's own xdg app_id
#     decides nothing)
#   ring_reaches_consumer_with_window_id (app_id is the identity)
#   observed_toggles_without_identity (with the union of two consumers'
#     features, sent again when it changes)
#   commit_is_latched_on_surface_commit
#   scene_removed_on_unmap, and a remap starts afresh
#   invoke_without_act_is_refused (and goes through with act)
#   invoke_payload_is_capped_at_4000_bytes
#   invokes_are_rate_limited_per_scene
#   the_lock_stops_invoke_and_commits (and they resume on unlock)
#   never_readable_app_cannot_be_granted
#   flatpak_and_snap_scopes_give_their_ids
#   dock_launched_app_gets_its_id
#   set_ring_needs_a_toplevel
#   rings_per_client_are_capped
#   unsealed_ring_is_a_protocol_error (and every other broken ring)
#   long_xdg_app_id_is_not_sent
#   lock_surface_has_no_scene (session lock, and the prompt namespace)
#   never_readable_scene_cannot_be_asked_for_twice
#   shell_surfaces_reach_the_consumer_by_name
#   only_pikko_shell_publishes_shell_surfaces
#   shell_geometry_comes_before_its_commit (and a place alone is followed by
#     the seq on screen)
#   shell_rights_are_fixed
#   shell_scene_goes_when_it_is_not_shown
#   the_lock_holds_a_shell_scenes_place
#   the_shells_mistakes_are_inert_scenes
#   shell_scenes_leak_nothing
#   Plutos Browser's sites (version 2, Task 45h):
#   admin_is_version_3 (the provider stays at 2)
#   sites_event_reaches_only_that_apps_scenes (and an app with no list set
#     gets nothing)
#   version_1_scene_gets_no_sites
#   late_scene_gets_the_current_sites
#   an_empty_list_replaces_the_list
#   a_long_list_comes_in_chunks_that_fit
#   bad_chunks_are_ignored (a chunk with no list being built, one over
#     3072 bytes, which drops the list being built; the last whole list stays)
#   The looking dot (version 3): the admin hears which apps are read:
#   reading_is_told_at_bind (nobody at first; a late admin hears the list
#     now, one bound at version 2 hears nothing)
#   reading_lists_every_subscribed_app
#   a_fresh_snapshot_changes_nothing (unsubscribe and subscribe together)
#   an_app_is_listed_once (a second window of the same app)
#   a_minimised_window_is_listed
#   unsubscribe_empties_the_list
#   a_consumer_that_goes_ends_its_reads
# Session 2, the shipped build (the .deb's labwc):
#   pap_conformance_binds_consumer_only_with_test_hooks (release half)
#   release_build_passes_no_ring_without_identity
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-pap-protocol.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in "$TMP"/*.out "$TMP"/*.err "${RIG_OUT:-/nonexistent}/labwc.log"; do [ -f "$f" ] || continue; echo "--- $f" >&2; tail -n 40 "$f" >&2; done; }; exec 4>&- 5>&- 6>&- 7>&- 8>&- 9>&-; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
APP=org.pikkoos.PapProbe # the xdg app_id the provider sets: its own word
SCOPE=app-flatpak-org.pikkoos.PapReal-4242.scope
ID=org.pikkoos.PapReal # what SCOPE names: the provider's identity
RING_BYTES=262144      # pap_schema::DEFAULT_RING_BYTES, what the probe makes
VECTORS=core/pikko-input-helper/tests/fixtures/scope-ids.json
SNAP_UUID=0f6c1c1e-5d2b-4c53-9a53-2b4f3c8d7e11

cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
PROBE="$PWD/core/target/debug/examples/probe"

fail() { echo "$*" >&2; exit 1; }

# The probe under the names the bind rules check (/proc/<pid>/exe's file
# name, so copies, not links), and bash under agentd's name (a process's
# comm is the file name it was started from).
BIN="$TMP/bin"
mkdir -p "$BIN"
for name in pap-conformance pikko-shell pikko-input-helper; do cp "$PROBE" "$BIN/$name"; done
cp "$(command -v bash)" "$BIN/agentd"
# "${HELPER[@]}" ARGS…: the probe as pikko-input-helper, started by "agentd"
# (a list `cmd; exit`, so bash forks it rather than exec it).
HELPER=("$BIN/agentd" -c '"$0" "$@"; exit $?' "$BIN/pikko-input-helper")

CGROUPS="$TMP/cgroups"
mkdir -p "$CGROUPS"
export PIKKO_LABWC_TEST_CGROUP_DIR="$CGROUPS"
export PIKKO_LABWC_TEST_SOCK="$TMP/hook.sock"

# as_app SCOPE CMD…: runs CMD as an app in that systemd scope, as far as the
# test-hook labwc can tell (call it in a subshell: it execs).
as_app() {
  local scope="$1"
  shift
  printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/%s\n' "$scope" >"$CGROUPS/$BASHPID"
  exec "$@"
}

# hook LINE: one command on the test-hook socket; prints its answer.
hook() {
  python3 - "$PIKKO_LABWC_TEST_SOCK" "$1" <<'PY'
import socket
import sys

s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.settimeout(5)
s.sendall((sys.argv[2] + "\n").encode())
buf = b""
while not buf.endswith(b"\n"):
    chunk = s.recv(65536)
    if not chunk:
        break
    buf += chunk
sys.stdout.write(buf.decode())
PY
}

# A session: the trusted socket in WAYLAND_DISPLAY and an apps' socket (a
# security-context socket, what every app gets) at $APPS.
start_session() { # TAG [RIG_UP ARG…]
  rig_up --trusted "${@:2}"
  APPS="$RIG_RUNTIME/wayland-apps"
  local ready="$TMP/$1-apps.out"
  rig_spawn "$PROBE" sandbox-socket "$APPS" >"$ready" 2>>"$TMP/$1-probe.err"
  rig_wait "grep -q '^ready' '$ready'" 15 || fail "no apps socket"
  rig_spawn "$PROBE" toplevels >"$TMP/$1-toplevels.out" 2>>"$TMP/$1-probe.err"
}

# A consumer on the trusted socket, its commands on fd 7 (CMD… starts it:
# the pap-conformance copy, or "${HELPER[@]}").
start_consumer() { # TAG CMD…
  local tag="$1"
  shift
  CONS="$TMP/$tag-consumer.out"
  mkfifo "$TMP/$tag-consumer.in"
  # Read-write, so neither this open nor the probe's blocks on the other.
  exec 7<>"$TMP/$tag-consumer.in"
  # Not rig_spawn: a background job's stdin is /dev/null unless the job
  # itself redirects it.
  "$@" pap-consumer <"$TMP/$tag-consumer.in" >"$CONS" 2>"$TMP/$tag-consumer.err" &
  RIG_PIDS+=("$!")
  rig_wait 'grep -q "\"bound\":true" "$CONS"' 15 || fail "the consumer did not bind"
}

# A second consumer, B, its commands on fd 9.
start_consumer_b() { # TAG
  CONS2="$TMP/$1-consumer-b.out"
  mkfifo "$TMP/$1-consumer-b.in"
  exec 9<>"$TMP/$1-consumer-b.in"
  "$BIN/pap-conformance" pap-consumer <"$TMP/$1-consumer-b.in" >"$CONS2" 2>"$TMP/$1-consumer-b.err" &
  RIG_PIDS+=("$!")
  rig_wait 'grep -q "\"bound\":true" "$CONS2"' 15 || fail "consumer B did not bind"
}

# The admin (the shell's side) on the trusted socket, its commands on fd 5.
start_admin() { # TAG
  ADM="$TMP/$1-admin.out"
  mkfifo "$TMP/$1-admin.in"
  exec 5<>"$TMP/$1-admin.in"
  "$BIN/pikko-shell" pap-admin <"$TMP/$1-admin.in" >"$ADM" 2>"$TMP/$1-admin.err" &
  RIG_PIDS+=("$!")
  rig_wait 'grep -q "\"bound\":true" "$ADM"' 15 || fail "pikko-shell did not bind the admin"
}

# The provider on the apps' socket, in SCOPE, its commands on fd 8.
start_provider() { # TAG
  PROV="$TMP/$1-provider.out"
  mkfifo "$TMP/$1-provider.in"
  exec 8<>"$TMP/$1-provider.in"
  (as_app "$SCOPE" env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider "$APP" good) \
    <"$TMP/$1-provider.in" >"$PROV" 2>"$TMP/$1-provider.err" &
  RIG_PIDS+=("$!")
  rig_wait 'grep -q "\"mapped\":true" "$PROV"' 15 || fail "the provider's window did not map"
}

count() { # FILE JQ
  jq -c "$2" "$1" 2>/dev/null | grep -c . || true
}

# Sends a command and waits for the probe's answer: one more JSON line
# matching JQ than before.
cmd() { # FD FILE COMMAND JQ
  local before
  before="$(count "$2" "$4")"
  echo "$3" >&"$1"
  rig_wait "[ \"\$(count '$2' '$4')\" -gt $before ]" 15 || fail "no answer to '$3'"
}

# grant APP_ID RIGHTS [FLAGS]: the admin sets one entry of the rights table.
grant() { cmd 5 "$ADM" "set $1 $2 ${3:-0}" 'select(.done == "set")'; }

# Waits until FILE has at least N lines matching JQ.
wait_n() { # FILE JQ N WHAT
  rig_wait "[ \"\$(count '$1' '$2')\" -ge $3 ]" 15 || fail "$4"
}

# The window id pikko_toplevel_info_v1 gives the app's window.
window_id() { # TAG
  jq -r --arg a "$APP" 'select(.app_id == $a) | .id' "$TMP/$1-toplevels.out" 2>/dev/null | tail -n 1
}

# The Nth observed event the provider got, as one JSON line.
observed() { # N
  jq -c 'select(.observed) | .observed' "$PROV" | sed -n "$1p"
}

# refused CMD…: CMD (a probe that binds a global and says so) must exit 1
# because the global is not offered to it; GLOBAL names it.
refused() { # GLOBAL CMD…
  local global="$1" rc=0
  shift
  timeout 10 "$@" </dev/null >"$TMP/refused.out" 2>"$TMP/refused.err" || rc=$?
  rig_assert_eq "$rc" 1 "$* cannot bind $global"
  grep -q "does not offer $global" "$TMP/refused.err" || fail "$* failed for another reason: $(cat "$TMP/refused.err")"
}

# binds CMD…: CMD (pap-consumer or pap-admin) binds within 5 s.
binds() {
  timeout 5 "$@" </dev/null >"$TMP/binds.out" 2>"$TMP/binds.err" || true
  grep -q '"bound":true' "$TMP/binds.out" || fail "$* did not bind: $(cat "$TMP/binds.err")"
}

# ---- session 1: the test-hook build, with a key that minimises the window in
# front (a_minimised_window_is_listed)
mkdir -p "$TMP/cfg"
cat >"$TMP/cfg/rc.xml" <<'XML'
<?xml version="1.0"?>
<labwc_config>
  <keyboard>
    <keybind key="W-i"><action name="Iconify"/></keybind>
  </keyboard>
</labwc_config>
XML
start_session hooks --labwc-config "$TMP/cfg"
rig_wait '[ -S "$PIKKO_LABWC_TEST_SOCK" ]' 10 || fail "no test-hook socket: build labwc with --test-hooks"

WAYLAND_DISPLAY="$APPS" "$PROBE" globals >"$TMP/apps.globals"
"$PROBE" globals >"$TMP/probe.globals"
"$BIN/pap-conformance" globals >"$TMP/conformance.globals"
"$BIN/pikko-shell" globals >"$TMP/shell.globals"
"${HELPER[@]}" globals >"$TMP/helper.globals"
grep -qx wl_compositor "$TMP/apps.globals" || fail "the apps socket lists no wl_compositor, so it is not working"

# consumer_global_absent_on_apps_socket
grep -qx plutos_agent_consumer_v1 "$TMP/conformance.globals" || fail "the trusted socket has no plutos_agent_consumer_v1 for pap-conformance"
if grep -qx plutos_agent_consumer_v1 "$TMP/apps.globals"; then fail "the apps socket lists plutos_agent_consumer_v1"; fi
if grep -qx plutos_agent_admin_v1 "$TMP/apps.globals"; then fail "the apps socket lists plutos_agent_admin_v1"; fi
(WAYLAND_DISPLAY="$APPS" refused plutos_agent_consumer_v1 "$BIN/pap-conformance" pap-consumer)
echo "ok: consumer_global_absent_on_apps_socket"

# provider_global_present_on_apps_socket
grep -qx plutos_agent_provider_v1 "$TMP/apps.globals" || fail "the apps socket has no plutos_agent_provider_v1"
grep -qx plutos_agent_provider_v1 "$TMP/probe.globals" || fail "the trusted socket has no plutos_agent_provider_v1"
echo "ok: provider_global_present_on_apps_socket"

# only_pikko_shell_binds_admin
grep -qx plutos_agent_admin_v1 "$TMP/shell.globals" || fail "pikko-shell is not offered plutos_agent_admin_v1"
for f in probe conformance helper; do
  if grep -qx plutos_agent_admin_v1 "$TMP/$f.globals"; then fail "$f is offered plutos_agent_admin_v1"; fi
done
refused plutos_agent_admin_v1 "$PROBE" pap-admin
refused plutos_agent_admin_v1 "$BIN/pap-conformance" pap-admin
refused plutos_agent_admin_v1 "${HELPER[@]}" pap-admin
(WAYLAND_DISPLAY="$APPS" refused plutos_agent_admin_v1 "$BIN/pikko-shell" pap-admin)
start_admin hooks
echo "ok: only_pikko_shell_binds_admin"

# only_agentds_helper_binds_consumer
grep -qx plutos_agent_consumer_v1 "$TMP/helper.globals" || fail "agentd's pikko-input-helper is not offered plutos_agent_consumer_v1"
for f in probe shell; do
  if grep -qx plutos_agent_consumer_v1 "$TMP/$f.globals"; then fail "$f is offered plutos_agent_consumer_v1"; fi
done
binds "${HELPER[@]}" pap-consumer
refused plutos_agent_consumer_v1 "$PROBE" pap-consumer
refused plutos_agent_consumer_v1 "$BIN/pikko-input-helper" pap-consumer
refused plutos_agent_consumer_v1 bash -c '"$0" pap-consumer; exit $?' "$BIN/pikko-input-helper"
refused plutos_agent_consumer_v1 "$BIN/agentd" -c '"$0" pap-consumer; exit $?' "$PROBE"
refused plutos_agent_consumer_v1 "$BIN/pikko-shell" pap-consumer
echo "ok: only_agentds_helper_binds_consumer"

# pap_conformance_binds_consumer_only_with_test_hooks: the C rule with the
# hooks flag on (this build) and off (the shipped build's call).
bind_rule() { hook "pap bind $1 $2 $3" | jq -c .; }
rig_assert_eq "$(bind_rule consumer pap-conformance bash)" '{"hooks_on":true,"hooks_off":false}' "pap-conformance: only with test hooks"
rig_assert_eq "$(bind_rule consumer pikko-input-helper agentd)" '{"hooks_on":true,"hooks_off":true}' "agentd's helper: always"
rig_assert_eq "$(bind_rule consumer pikko-input-helper bash)" '{"hooks_on":false,"hooks_off":false}' "a helper not started by agentd: never"
rig_assert_eq "$(bind_rule consumer pikko-input-helper2 agentd)" '{"hooks_on":false,"hooks_off":false}' "the name must match exactly"
rig_assert_eq "$(bind_rule consumer pikko-shell agentd)" '{"hooks_on":false,"hooks_off":false}' "the shell is not a consumer"
rig_assert_eq "$(bind_rule admin pikko-shell bash)" '{"hooks_on":true,"hooks_off":true}' "the shell: always the admin"
rig_assert_eq "$(bind_rule admin pap-conformance bash)" '{"hooks_on":false,"hooks_off":false}' "pap-conformance is never the admin"
rig_assert_eq "$(bind_rule admin pikko-input-helper agentd)" '{"hooks_on":false,"hooks_off":false}' "the helper is never the admin"
binds "$BIN/pap-conformance" pap-consumer
echo "ok: pap_conformance_binds_consumer_only_with_test_hooks (test-hook half)"

# scope_vectors_agree_in_rust_and_c: each vector's cgroup text through the
# compositor's own reader (the one it uses on /proc/<pid>/cgroup).
n="$(jq '.vectors | length' "$VECTORS")"
[ "$n" -ge 40 ] || fail "only $n vectors in $VECTORS"
for ((i = 0; i < n; i++)); do
  jq -j ".vectors[$i].cgroup" "$VECTORS" >"$TMP/vector"
  want="$(jq -c ".vectors[$i].id" "$VECTORS")"
  got="$(hook "pap scope $TMP/vector" | jq -c .id)"
  [ "$got" = "$want" ] || fail "vector $i ($(jq -r ".vectors[$i].why" "$VECTORS")): C gives $got, the file says $want"
done
echo "ok: scope_vectors_agree_in_rust_and_c ($n vectors)"

# app_without_see_never_reaches_consumer
start_consumer hooks "$BIN/pap-conformance"
start_provider hooks
ADDED='select(.scene_added.app_id == "'"$ID"'") | .scene_added'
sleep 1
rig_assert_eq "$(count "$CONS" 'select(.scene_added)')" 0 "an app with no entry in the rights table reaches no consumer"
grant "$APP" 31
sleep 1
rig_assert_eq "$(count "$CONS" 'select(.scene_added)')" 0 "rights for the xdg app_id the app set itself give it nothing"
grant "$ID" 2
sleep 1
rig_assert_eq "$(count "$CONS" 'select(.scene_added)')" 0 "see_text without see reaches no consumer"
grant "$ID" 1
echo "ok: app_without_see_never_reaches_consumer"

# ring_reaches_consumer_with_window_id
rig_wait '[ "$(count "$CONS" "$ADDED")" -ge 1 ]' 15 || fail "the consumer got no scene_added for $ID once it had see"
rig_wait '[ -n "$(window_id hooks)" ]' 15 || fail "pikko_toplevel_info_v1 never listed $APP"
added() { jq -r "$ADDED | .$1" "$CONS" | tail -n 1; }
rig_assert_eq "$(count "$CONS" 'select(.scene_added)')" 1 "one scene_added for the window"
rig_assert_eq "$(added app_id)" "$ID" "scene_added carries the app's identity, not its xdg app_id"
rig_assert_eq "$(added window_id)" "$(window_id hooks)" "scene_added carries the window's id"
rig_assert_eq "$(added rights)" 1 "the rights the admin set"
rig_assert_eq "$(added size)" "$RING_BYTES" "scene_added carries the ring's size"
rig_assert_eq "$(added ring)" ok "the consumer opens the ring with pap-schema's own checks"
rig_assert_eq "$(added frame)" "hello from $APP" "the ring holds the provider's frame"
HANDLE="$(added handle)"
echo "ok: ring_reaches_consumer_with_window_id"

# observed_toggles_without_identity: on with A's features
sleep 0.5
rig_assert_eq "$(count "$PROV" 'select(.observed)')" 0 "no observed before a subscription"
cmd 7 "$CONS" "features text_delta,wait_for" 'select(.done == "features")'
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
wait_n "$PROV" 'select(.observed)' 1 "the provider was never told it is observed"
rig_assert_eq "$(observed 1)" '{"on":1,"features":"text_delta,wait_for"}' "observed on: the consumer's features and nothing else"
rig_assert_eq "$(jq -c 'select(.observed) | .observed | keys' "$PROV" | head -n 1)" '["features","on"]' "observed has no other argument"

# A second consumer joins: the union of features, sent again; and leaves.
start_consumer_b hooks
wait_n "$CONS2" "$ADDED" 1 "consumer B got no scene_added on bind"
HANDLE_B="$(jq -r "$ADDED | .handle" "$CONS2" | tail -n 1)"
cmd 9 "$CONS2" "features canvas,text_delta" 'select(.done == "features")'
cmd 9 "$CONS2" subscribe 'select(.done == "subscribe")'
wait_n "$PROV" 'select(.observed)' 2 "no observed when the features grew"
rig_assert_eq "$(observed 2)" '{"on":1,"features":"text_delta,wait_for,canvas"}' "observed carries the union of the features"
cmd 9 "$CONS2" unsubscribe 'select(.done == "unsubscribe")'
wait_n "$PROV" 'select(.observed)' 3 "no observed when the features shrank"
rig_assert_eq "$(observed 3)" '{"on":1,"features":"text_delta,wait_for"}' "the union shrinks when B leaves"
echo "ok: observed turns on and follows the union of features"

# commit_is_latched_on_surface_commit (A subscribed, B not)
COMMITTED='select(.scene_committed) | .scene_committed'
cmd 8 "$PROV" "seq 5" 'select(.seq_sent == 5)'
sleep 1
rig_assert_eq "$(count "$CONS" "$COMMITTED")" 0 "commit 5 without a surface commit sends nothing"
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
wait_n "$CONS" "$COMMITTED" 1 "no scene_committed after the surface commit"
rig_assert_eq "$(jq -c "$COMMITTED" "$CONS" | sed -n 1p)" "{\"handle\":$HANDLE,\"seq\":5}" "the surface commit latches seq 5"
# commit(6), surface commit, commit(7) in one flush: 6 goes with that frame,
# 7 waits for the next surface commit.
cmd 8 "$PROV" "seq-commit-seq 6 7" 'select(.seq_commit_seq)'
wait_n "$CONS" "$COMMITTED" 2 "no scene_committed for 6"
sleep 1
rig_assert_eq "$(jq -c "$COMMITTED | .seq" "$CONS" | tr '\n' ' ')" "5 6 " "6 is latched with its frame and 7 is not"
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
wait_n "$CONS" "$COMMITTED" 3 "no scene_committed for 7"
rig_assert_eq "$(jq -c "$COMMITTED | .seq" "$CONS" | sed -n 3p)" 7 "7 goes with the next surface commit"
# Both halves of the seq: 2^32 + 7.
cmd 8 "$PROV" "seq 4294967303" 'select(.seq_sent == 4294967303)'
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
wait_n "$CONS" "$COMMITTED" 4 "no scene_committed for 2^32 + 7"
rig_assert_eq "$(jq -c "$COMMITTED | .seq" "$CONS" | sed -n 4p)" 4294967303 "seq_hi and seq_lo join"
# A surface commit with no new seq latches nothing.
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
sleep 1
rig_assert_eq "$(count "$CONS" "$COMMITTED")" 4 "a surface commit without a commit request sends nothing"
rig_assert_eq "$(count "$CONS2" "$COMMITTED")" 0 "an unsubscribed consumer gets no scene_committed"
echo "ok: commit_is_latched_on_surface_commit"

# observed off, and nothing more for an unsubscribed consumer
cmd 7 "$CONS" unsubscribe 'select(.done == "unsubscribe")'
wait_n "$PROV" 'select(.observed)' 4 "the provider was never told it is no longer observed"
rig_assert_eq "$(observed 4)" '{"on":0,"features":""}' "observed off carries nothing"
cmd 8 "$PROV" "seq 9" 'select(.seq_sent == 9)'
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
sleep 1
rig_assert_eq "$(count "$CONS" "$COMMITTED")" 4 "nobody subscribed: no scene_committed"
echo "ok: observed_toggles_without_identity"

# A late subscriber gets the last latched seq at once.
cmd 9 "$CONS2" subscribe 'select(.done == "subscribe")'
wait_n "$CONS2" "$COMMITTED" 1 "a late subscriber got no replay"
rig_assert_eq "$(jq -c "$COMMITTED" "$CONS2" | sed -n 1p)" "{\"handle\":$HANDLE_B,\"seq\":9}" "subscribe replays the last latched seq"
wait_n "$PROV" 'select(.observed)' 5 "no observed for B alone"
rig_assert_eq "$(observed 5)" '{"on":1,"features":"canvas,text_delta"}' "B alone: its features"

# scene_removed_on_unmap: both consumers, and the provider is no longer observed
cmd 8 "$PROV" unmap 'select(.unmapped)'
wait_n "$CONS" 'select(.scene_removed)' 1 "no scene_removed after the unmap"
wait_n "$CONS2" 'select(.scene_removed)' 1 "B got no scene_removed after the unmap"
rig_assert_eq "$(jq -c 'select(.scene_removed) | .scene_removed.handle' "$CONS" | head -n 1)" "$HANDLE" "scene_removed names the scene"
wait_n "$PROV" 'select(.observed)' 6 "no observed off on unmap"
rig_assert_eq "$(observed 6)" '{"on":0,"features":""}' "an unmapped window is not observed"
echo "ok: scene_removed_on_unmap"

# A remap is a new scene for the consumers, with no old seq.
cmd 8 "$PROV" remap 'select(.mapped)'
wait_n "$CONS" "$ADDED" 2 "no scene_added after the remap"
wait_n "$CONS2" "$ADDED" 2 "B got no scene_added after the remap"
cmd 9 "$CONS2" subscribe 'select(.done == "subscribe")'
sleep 1
rig_assert_eq "$(count "$CONS2" "$COMMITTED")" 1 "after a remap, subscribe replays nothing"
echo "ok: a remap starts afresh"

# invoke_without_act_is_refused: see only, then see + act.
INVOKED='select(.invoke) | .invoke'
REFUSED='select(.invoke_refused) | .invoke_refused'
cmd 7 "$CONS" "invoke 0a0b0c" 'select(.done == "invoke")'
wait_n "$CONS" "$REFUSED" 1 "an invoke without act was not refused"
rig_assert_eq "$(jq -c "$REFUSED | .reason" "$CONS" | tail -n 1)" 0 "the refusal says no_act"
sleep 0.5
rig_assert_eq "$(count "$PROV" "$INVOKED")" 0 "an invoke without act never reaches the app"
grant "$ID" 5
wait_n "$CONS" 'select(.scene_rights)' 1 "A was not told the rights changed"
wait_n "$CONS2" 'select(.scene_rights)' 1 "B was not told the rights changed"
rig_assert_eq "$(jq -c 'select(.scene_rights) | .scene_rights.rights' "$CONS" | tail -n 1)" 5 "scene_rights carries see and act"
cmd 7 "$CONS" "invoke 0a0b0c" 'select(.done == "invoke")'
wait_n "$PROV" "$INVOKED" 1 "an invoke with act did not reach the app"
rig_assert_eq "$(jq -c "$INVOKED" "$PROV" | tail -n 1)" '{"bytes":3,"hex":"0a0b0c"}' "the app gets the consumer's bytes as they were"
sleep 0.5
rig_assert_eq "$(count "$CONS" "$REFUSED")" 1 "an invoke that went through is not refused"
echo "ok: invoke_without_act_is_refused"

# invoke_payload_is_capped_at_4000_bytes: 4000 bytes go through; 4001 is the
# consumer's payload_too_large error (a one-off consumer: it is cut off).
cmd 7 "$CONS" "invoke-bytes 4000" 'select(.done == "invoke-bytes")'
wait_n "$PROV" "$INVOKED" 2 "a 4000-byte invoke did not reach the app"
rig_assert_eq "$(jq -c "$INVOKED | .bytes" "$PROV" | tail -n 1)" 4000 "4000 bytes reach the app whole"
echo "invoke-bytes 4001" | timeout 10 "$BIN/pap-conformance" pap-consumer >"$TMP/big.out" 2>"$TMP/big.err" || true
rig_assert_eq "$(grep protocol_error "$TMP/big.out" || true)" "protocol_error code=0 interface=plutos_agent_consumer_v1" "a 4001-byte invoke is payload_too_large"
sleep 0.5
rig_assert_eq "$(count "$PROV" "$INVOKED")" 2 "the 4001-byte invoke never reaches the app"
echo "ok: invoke_payload_is_capped_at_4000_bytes"

# invokes_are_rate_limited_per_scene: 70 at once in a new second, 64 go
# through and 6 are refused (rate_limited); a second later one goes again.
sleep 1.2
cmd 7 "$CONS" "invoke-n 70 01" 'select(.done == "invoke-n")'
wait_n "$PROV" "$INVOKED" 66 "64 of 70 invokes did not reach the app"
wait_n "$CONS" "$REFUSED" 7 "the invokes over 64 were not refused"
sleep 0.5
rig_assert_eq "$(count "$PROV" "$INVOKED")" 66 "no more than 64 invokes a second reach the app"
rig_assert_eq "$(jq -c "$REFUSED | .reason" "$CONS" | tail -n 6 | sort -u)" 2 "the refusals over 64 say rate_limited"
rig_assert_eq "$(count "$CONS" "$REFUSED")" 7 "exactly 6 were refused"
sleep 1.2
cmd 7 "$CONS" "invoke 02" 'select(.done == "invoke")'
wait_n "$PROV" "$INVOKED" 67 "an invoke a second later did not reach the app"
echo "ok: invokes_are_rate_limited_per_scene"

# the_lock_stops_invoke_and_commits: B is subscribed and A is not. While a
# session lock is on, an invoke is refused (locked), commits are latched
# but sent to nobody, and a new subscription replays nothing; the rings
# stay. On unlock the subscribers get the latest seq at once, and commits
# and invokes flow again.
mkfifo "$TMP/gate-lock.in"
exec 4<>"$TMP/gate-lock.in"
(as_app app-org.pikkoos.PapGate-3.scope "$PROBE" pap-lock) <"$TMP/gate-lock.in" >"$TMP/gate-lock.out" 2>"$TMP/gate-lock.err" &
RIG_PIDS+=("$!")
wait_n "$TMP/gate-lock.out" 'select(.locked)' 1 "the session did not lock: $(cat "$TMP/gate-lock.out" "$TMP/gate-lock.err")"
B_COMMITS="$(count "$CONS2" "$COMMITTED")"
A_COMMITS="$(count "$CONS" "$COMMITTED")"
cmd 7 "$CONS" "invoke 03" 'select(.done == "invoke")'
wait_n "$CONS" "$REFUSED" 8 "an invoke while locked was not refused"
rig_assert_eq "$(jq -c "$REFUSED | .reason" "$CONS" | tail -n 1)" 3 "the refusal says locked"
cmd 8 "$PROV" "seq 20" 'select(.seq_sent == 20)'
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
cmd 8 "$PROV" "seq 21" 'select(.seq_sent == 21)'
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
sleep 1
rig_assert_eq "$(count "$CONS2" "$COMMITTED")" "$B_COMMITS" "no scene_committed while locked"
rig_assert_eq "$(count "$CONS" "$COMMITTED")" "$A_COMMITS" "a subscription while locked replays nothing"
rig_assert_eq "$(count "$PROV" "$INVOKED")" 67 "no invoke reaches an app while locked"
rig_assert_eq "$(count "$CONS" 'select(.scene_removed)')" 1 "the scene stays with its consumers while locked"
cmd 4 "$TMP/gate-lock.out" unlock 'select(.unlocked)'
exec 4>&-
wait_n "$CONS2" "$COMMITTED" "$((B_COMMITS + 1))" "B got no scene_committed on unlock"
wait_n "$CONS" "$COMMITTED" "$((A_COMMITS + 1))" "A got no scene_committed on unlock"
rig_assert_eq "$(jq -c "$COMMITTED | .seq" "$CONS2" | tail -n 1)" 21 "unlock sends the latest seq latched while locked"
rig_assert_eq "$(jq -c "$COMMITTED | .seq" "$CONS" | tail -n 1)" 21 "to the subscription made while locked too"
cmd 8 "$PROV" "seq 22" 'select(.seq_sent == 22)'
cmd 8 "$PROV" surface-commit 'select(.surface_committed)'
wait_n "$CONS2" "$COMMITTED" "$((B_COMMITS + 2))" "commits did not resume after the unlock"
rig_assert_eq "$(jq -c "$COMMITTED | .seq" "$CONS2" | tail -n 1)" 22 "the next commit goes out as usual"
cmd 7 "$CONS" "invoke 04" 'select(.done == "invoke")'
wait_n "$PROV" "$INVOKED" 68 "an invoke after the unlock did not reach the app"
cmd 7 "$CONS" unsubscribe 'select(.done == "unsubscribe")'
echo "ok: the_lock_stops_invoke_and_commits"

# never_readable_app_cannot_be_granted: every right with the flag is none.
grant "$ID" 31 1
wait_n "$CONS" 'select(.scene_removed)' 2 "a never-readable app's scene was not removed from A"
wait_n "$CONS2" 'select(.scene_removed)' 2 "a never-readable app's scene was not removed from B"
timeout 3 "$BIN/pap-conformance" pap-consumer </dev/null >"$TMP/late.out" 2>/dev/null || true
grep -q '"bound":true' "$TMP/late.out" || fail "a late consumer did not bind"
rig_assert_eq "$(count "$TMP/late.out" 'select(.scene_added)')" 0 "a consumer that binds now gets no never-readable scene"
sleep 0.5
rig_assert_eq "$(count "$CONS" "$ADDED")" 2 "see with never_readable stays off"
grant "$ID" 1
wait_n "$CONS" "$ADDED" 3 "the scene did not come back once the flag went"
rig_assert_eq "$(jq -r "$ADDED | .rights" "$CONS" | tail -n 1)" 1 "back with see only"
echo "ok: never_readable_app_cannot_be_granted"

# flatpak_and_snap_scopes_give_their_ids
grant org.pikkoos.PapFlat 1
grant papsnap 1
(as_app app-flatpak-org.pikkoos.PapFlat-77.scope env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider org.example.NotMyName good) \
  </dev/null >"$TMP/flat-provider.out" 2>"$TMP/flat-provider.err" &
RIG_PIDS+=("$!")
(as_app "snap.papsnap.papsnap-$SNAP_UUID.scope" env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider io.snapcraft.NotMyName good) \
  </dev/null >"$TMP/snap-provider.out" 2>"$TMP/snap-provider.err" &
RIG_PIDS+=("$!")
wait_n "$CONS" 'select(.scene_added.app_id == "org.pikkoos.PapFlat")' 1 "the Flatpak app's scene did not carry its Flatpak id"
wait_n "$CONS" 'select(.scene_added.app_id == "papsnap")' 1 "the Snap's scene did not carry its snap name"
rig_assert_eq "$(count "$CONS" 'select((.scene_added.app_id // "") | test("NotMyName"))')" 0 "no app's own xdg app_id reached the consumer"
echo "ok: flatpak_and_snap_scopes_give_their_ids"

# dock_launched_app_gets_its_id: the dock starts an app in
# app-pikko-<desktop id>@<8 hex>.service (pikko-shell-core's app_unit_name).
grant org.pikkoos.PapDockApp 1
(as_app app-pikko-org.pikkoos.PapDockApp@1a2b3c4d.service env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider org.example.NotMyName good) \
  </dev/null >"$TMP/dockapp-provider.out" 2>"$TMP/dockapp-provider.err" &
RIG_PIDS+=("$!")
wait_n "$CONS" 'select(.scene_added.app_id == "org.pikkoos.PapDockApp")' 1 "the dock-launched app's scene did not carry its desktop id"
rig_assert_eq "$(count "$CONS" 'select((.scene_added.app_id // "") | test("NotMyName"))')" 0 "no app's own xdg app_id reached the consumer"
echo "ok: dock_launched_app_gets_its_id"

# set_ring_needs_a_toplevel
out="$TMP/no-role.out"
WAYLAND_DISPLAY="$APPS" timeout 20 "$PROBE" pap-provider org.pikkoos.PapNoRole no-role \
  </dev/null >"$out" 2>"$TMP/no-role.err" || fail "the no-role provider failed: $(cat "$TMP/no-role.err")"
rig_assert_eq "$(cat "$out")" "protocol_error code=2 interface=plutos_agent_scene_v1" "set_ring on a surface that is no window is not_a_toplevel"
echo "ok: set_ring_needs_a_toplevel"

# rings_per_client_are_capped: one client holds 32 (2 fds each in the
# compositor); a 33rd is the too_many_scenes error; the fds come back.
fds() { find "/proc/$RIG_LABWC_PID/fd" -mindepth 1 -maxdepth 1 | wc -l; }
BASE="$(fds)"
WAYLAND_DISPLAY="$APPS" "$PROBE" pap-flood 32 hold >"$TMP/flood32.out" 2>"$TMP/flood32.err" &
FLOOD=$!
RIG_PIDS+=("$FLOOD")
wait_n "$TMP/flood32.out" 'select(.rings == 32)' 1 "a client could not hold 32 rings"
HELD="$(fds)"
[ "$((HELD - BASE))" -ge 64 ] && [ "$((HELD - BASE))" -le 72 ] \
  || fail "32 rings should cost the compositor 64 fds (and one socket), not $((HELD - BASE))"
out="$TMP/flood33.out"
WAYLAND_DISPLAY="$APPS" timeout 60 "$PROBE" pap-flood 33 </dev/null >"$out" 2>"$TMP/flood33.err" \
  || fail "the flood failed: $(cat "$TMP/flood33.err")"
rig_assert_eq "$(sed -n 1p "$out")" "protocol_error code=3 interface=plutos_agent_scene_v1" "the 33rd ring is too_many_scenes"
rig_assert_eq "$(sed -n 2p "$out")" '{"accepted":32}' "32 rings were accepted first"
kill "$FLOOD"
rig_wait '[ "$(fds)" -le "$((BASE + 2))" ]' 15 || fail "the compositor kept fds after the floods: $BASE before, $(fds) after"
kill -0 "$RIG_LABWC_PID" 2>/dev/null || fail "labwc died"
echo "ok: rings_per_client_are_capped ($BASE fds, $HELD while 32 rings were held, $(fds) after)"

# unsealed_ring_is_a_protocol_error, and every other ring that breaks the
# rules of core/pap-schema/src/ring.rs (hugetlb is left out: the rig has no
# huge pages).
for kind in unsealed growable shrinkable write-sealed size-lie odd-size pipe-wake semaphore-wake; do
  out="$TMP/bad-$kind.out"
  WAYLAND_DISPLAY="$APPS" timeout 20 "$PROBE" pap-provider "org.pikkoos.PapBad.$kind" "$kind" \
    </dev/null >"$out" 2>"$TMP/bad-$kind.err" || fail "the $kind provider failed: $(cat "$TMP/bad-$kind.err")"
  rig_assert_eq "$(cat "$out")" "protocol_error code=0 interface=plutos_agent_scene_v1" "a $kind ring is the bad_ring error"
done
kill -0 "$RIG_LABWC_PID" 2>/dev/null || fail "labwc died"
echo "ok: unsealed_ring_is_a_protocol_error"

# long_xdg_app_id_is_not_sent: an app_id of 4069 bytes (as long as
# set_app_id carries) is the app's own word and never reaches consumers;
# scene_added carries the identity, and both consumers stay connected.
LONG="org.pikkoos.$(printf 'L%.0s' $(seq 242))"$'\xc3\xa9'"$(printf 'M%.0s' $(seq 3813))"
grant org.pikkoos.PapLong 1
mkfifo "$TMP/long-provider.in"
exec 6<>"$TMP/long-provider.in"
(as_app app-org.pikkoos.PapLong-8.scope env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider "$LONG" good) \
  <"$TMP/long-provider.in" >"$TMP/long-provider.out" 2>"$TMP/long-provider.err" &
RIG_PIDS+=("$!")
wait_n "$CONS" 'select(.scene_added.app_id == "org.pikkoos.PapLong")' 1 "the consumer got no scene_added for the long app_id's window"
wait_n "$CONS2" 'select(.scene_added.app_id == "org.pikkoos.PapLong")' 1 "consumer B got no scene_added for the long app_id's window"
rig_assert_eq "$(count "$CONS" 'select((.scene_added.app_id // "") | startswith("org.pikkoos.LLL"))')" 0 "the xdg app_id is not sent"
cmd 7 "$CONS" "features text_delta" 'select(.done == "features")'
cmd 9 "$CONS2" "features canvas" 'select(.done == "features")'
exec 6>&-
echo "ok: long_xdg_app_id_is_not_sent"

# lock_surface_has_no_scene: these surfaces' apps have every right, so only
# the surface keeps them out. A prompt-namespace layer surface and a session
# lock surface each make a scene and set a good ring: no error, and no
# consumer hears of them. A layer surface of another namespace is still the
# not_a_toplevel error.
grant org.pikkoos.PapPrompt 31
grant org.pikkoos.PapDock 31
grant org.pikkoos.PapLock 31
(as_app app-org.pikkoos.PapPrompt-5.scope "$PROBE" pap-layer pikko-prompt) \
  </dev/null >"$TMP/prompt.out" 2>"$TMP/prompt.err" &
RIG_PIDS+=("$!")
wait_n "$TMP/prompt.out" 'select(.mapped)' 1 "the pikko-prompt layer surface did not map"
out="$TMP/dock.out"
(as_app app-org.pikkoos.PapDock-6.scope timeout 20 "$PROBE" pap-layer pikko-dock) </dev/null >"$out" 2>"$TMP/dock.err" \
  || fail "the dock layer probe failed: $(cat "$TMP/dock.err")"
rig_assert_eq "$(head -n 1 "$out")" "protocol_error code=2 interface=plutos_agent_scene_v1" "a ring on a layer surface that is not the shell's is not_a_toplevel"
mkfifo "$TMP/lock.in"
exec 4<>"$TMP/lock.in"
(as_app app-org.pikkoos.PapLock-7.scope "$PROBE" pap-lock) <"$TMP/lock.in" >"$TMP/lock.out" 2>"$TMP/lock.err" &
RIG_PIDS+=("$!")
wait_n "$TMP/lock.out" 'select(.locked)' 1 "the session did not lock: $(cat "$TMP/lock.out" "$TMP/lock.err")"
sleep 1
grep -q protocol_error "$TMP/prompt.out" "$TMP/lock.out" && fail "a never-readable surface's scene was an error"
for id in org.pikkoos.PapPrompt org.pikkoos.PapLock; do
  rig_assert_eq "$(count "$CONS" "select(.scene_added.app_id == \"$id\")")" 0 "no consumer hears of $id's surface"
done
cmd 4 "$TMP/lock.out" unlock 'select(.unlocked)'
exec 4>&-
echo "ok: lock_surface_has_no_scene"

# never_readable_scene_cannot_be_asked_for_twice: the inert scene still
# marks its surface, whether it was inert from get_scene (made after the
# role) or went inert at set_ring (made before it).
for mode in again early-again; do
  out="$TMP/prompt-$mode.out"
  (as_app app-org.pikkoos.PapPrompt-9.scope timeout 20 "$PROBE" pap-layer pikko-prompt "$mode") \
    </dev/null >"$out" 2>"$TMP/prompt-$mode.err" || true
  rig_assert_eq "$(head -n 1 "$out")" '{"mapped":true}' "the $mode prompt layer surface mapped"
  rig_assert_eq "$(sed -n 2p "$out")" "protocol_error code=0 interface=plutos_agent_provider_v1" "a second get_scene on a never-readable surface ($mode) is scene_exists"
done
kill -0 "$RIG_LABWC_PID" 2>/dev/null || fail "labwc died"
echo "ok: never_readable_scene_cannot_be_asked_for_twice"

# ---- Plutos Browser's sites (version 2, Task 45h): the admin's set_sites
# reaches that app's version-2 scenes as it was sent, and the compositor
# reads none of it. Identities need no rights for it.
SITES_A=org.pikkoos.PapSitesA
SITES_B=org.pikkoos.PapSitesB
# sites_provider NAME SCOPE [VAR=VALUE…]: a provider in SCOPE, its output in
# $TMP/NAME.out.
sites_provider() {
  local name="$1" scope="$2"
  shift 2
  (as_app "$scope" env WAYLAND_DISPLAY="$APPS" "$@" "$PROBE" pap-provider org.example.NotMyName good) \
    </dev/null >"$TMP/$name.out" 2>"$TMP/$name.err" &
  RIG_PIDS+=("$!")
  wait_n "$TMP/$name.out" 'select(.mapped)' 1 "the $name provider's window did not map"
}
chunks_of() { count "$TMP/$1.out" 'select(.sites)'; }
# Each whole list NAME got (first chunk to last), one JSON array a line.
whole_lists() {
  jq -s -c '[.[] | select(.sites) | .sites]
    | reduce .[] as $c ({cur: null, out: []};
        (if ($c.flags % 2) == 1 then .cur = $c.sites else .cur = ((.cur // []) + $c.sites) end)
        | if (($c.flags / 2) | floor) % 2 == 1 then .out += [.cur] | .cur = null else . end)
    | .out[]' "$TMP/$1.out"
}
last_list() { whole_lists "$1" | tail -n 1; }
lists_of() { whole_lists "$1" | grep -c . || true; }
set_sites() { cmd 5 "$ADM" "sites $1 $2" 'select(.done == "sites")'; }
raw_chunk() { cmd 5 "$ADM" "sites-chunk $1 $2 $3" 'select(.done == "sites-chunk")'; }

# admin_is_version_3 (sites since 2, reading since 3)
rig_assert_eq "$(jq -r 'select(.bound) | .version' "$ADM" | head -n 1)" 3 "the admin is bound at version 3"
echo "ok: admin_is_version_3"

# sites_event_reaches_only_that_apps_scenes
sites_provider sites-a1 "app-flatpak-$SITES_A-31.scope"
sites_provider sites-b1 "app-flatpak-$SITES_B-32.scope"
sites_provider sites-v1 "app-flatpak-$SITES_A-33.scope" PROBE_PAP_VERSION=1
sleep 1
rig_assert_eq "$(chunks_of sites-a1)" 0 "an app with no list set gets nothing"
set_sites "$SITES_A" https://mail.example,https://news.example
rig_wait '[ "$(lists_of sites-a1)" -ge 1 ]' 15 || fail "the app's scene never got its sites"
rig_assert_eq "$(last_list sites-a1)" '["https://mail.example","https://news.example"]' "the list as the admin set it"
sleep 1
rig_assert_eq "$(chunks_of sites-b1)" 0 "another app's scene gets nothing"
echo "ok: sites_event_reaches_only_that_apps_scenes"

# version_1_scene_gets_no_sites
rig_assert_eq "$(chunks_of sites-v1)" 0 "a provider bound at version 1 never gets sites"
echo "ok: version_1_scene_gets_no_sites"

# late_scene_gets_the_current_sites
sites_provider sites-a2 "app-flatpak-$SITES_A-34.scope"
rig_wait '[ "$(lists_of sites-a2)" -ge 1 ]' 15 || fail "a scene made later never got the app's sites"
rig_assert_eq "$(last_list sites-a2)" '["https://mail.example","https://news.example"]' "a scene made later gets the list now"
echo "ok: late_scene_gets_the_current_sites"

# an_empty_list_replaces_the_list
set_sites "$SITES_A" -
for p in sites-a1 sites-a2; do
  rig_wait '[ "$(lists_of '"$p"')" -ge 2 ]' 15 || fail "$p never got the empty list"
  rig_assert_eq "$(last_list "$p")" '[]' "$p: the list is empty now"
done
echo "ok: an_empty_list_replaces_the_list"

# a_long_list_comes_in_chunks_that_fit
LONG="$(seq -f 'https://site-%03g.example' 1 300 | paste -sd, -)"
set_sites "$SITES_A" "$LONG"
rig_wait '[ "$(lists_of sites-a1)" -ge 3 ]' 15 || fail "the long list never came whole"
rig_assert_eq "$(last_list sites-a1 | jq -r 'join(",")')" "$LONG" "the chunks make the same list"
n="$(jq -s -c '[.[] | select(.sites) | .sites] | .[-3:] | map(.flags)' "$TMP/sites-a1.out")"
rig_assert_eq "$n" "[1,0,2]" "three chunks: first, one between, last"
rig_assert_eq "$(jq -s '[.[] | select(.sites) | .sites.bytes] | max <= 3072' "$TMP/sites-a1.out")" true "no chunk over 3072 bytes"
echo "ok: a_long_list_comes_in_chunks_that_fit"

# bad_chunks_are_ignored
before="$(chunks_of sites-a1)"
raw_chunk "$SITES_A" 2 https://lonely.example
raw_chunk "$SITES_A" 1 https://started.example
raw_chunk "$SITES_A" 0 big
raw_chunk "$SITES_A" 2 https://after.example
sleep 1
rig_assert_eq "$(chunks_of sites-a1)" "$before" "no bad chunk reached the app"
kill -0 "$RIG_LABWC_PID" 2>/dev/null || fail "labwc died"
sites_provider sites-a3 "app-flatpak-$SITES_A-35.scope"
rig_wait '[ "$(lists_of sites-a3)" -ge 1 ]' 15 || fail "a scene made after the bad chunks got no list"
rig_assert_eq "$(last_list sites-a3 | jq -r 'join(",")')" "$LONG" "the last whole list stays"
echo "ok: bad_chunks_are_ignored"

# ---- the looking dot (version 3): the compositor tells the admin which apps
# a consumer reads (has a scene subscribed), wherever their windows are.
# Nothing is subscribed here: consumer A unsubscribed after the lock, and B's
# subscriptions went with the scenes the never_readable flag took.
READING='select(.reading) | .reading'
last_reading() { jq -c "$READING | .apps | sort" "${1:-$ADM}" | tail -n 1; }
readings() { count "$ADM" "$READING"; }
reads_app() { last_reading | jq -e --arg a "$1" 'index($a) != null' >/dev/null; }

# reading_is_told_at_bind
rig_assert_eq "$(jq -c "$READING" "$ADM" | head -n 1)" '{"apps":[],"more":false}' "the admin heard the list, nobody, as it bound"
rig_wait '[ "$(last_reading)" = "[]" ]' 15 || fail "an app is read before anyone subscribes: $(last_reading)"

# reading_lists_every_subscribed_app: every app whose scene A holds (those
# with see), each by its identity, never an xdg app_id.
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
WANT="$(jq -nc --arg id "$ID" '[$id, "org.pikkoos.PapFlat", "papsnap", "org.pikkoos.PapDockApp", "org.pikkoos.PapLong"] | sort')"
rig_wait '[ "$(last_reading)" = "$WANT" ]' 15 || fail "the admin wasn't told the apps read: $(last_reading), want $WANT"
rig_assert_eq "$(jq -c "$READING | .more" "$ADM" | tail -n 1)" false "the whole list fits"
echo "ok: reading_lists_every_subscribed_app"

# reading_is_told_at_bind: a late admin hears the list as it is now; one
# bound at version 2 hears nothing.
timeout 4 "$BIN/pikko-shell" pap-admin </dev/null >"$TMP/admin-late.out" 2>"$TMP/admin-late.err" || true
rig_assert_eq "$(jq -c "$READING | .apps | sort" "$TMP/admin-late.out" | head -n 1)" "$WANT" "a late admin hears the list at once"
rig_assert_eq "$(count "$TMP/admin-late.out" "$READING")" 1 "and once"
PROBE_PAP_ADMIN_VERSION=2 timeout 4 "$BIN/pikko-shell" pap-admin </dev/null >"$TMP/admin-v2.out" 2>"$TMP/admin-v2.err" || true
rig_assert_eq "$(jq -r 'select(.bound) | .version' "$TMP/admin-v2.out")" 2 "bound at version 2"
rig_assert_eq "$(count "$TMP/admin-v2.out" "$READING")" 0 "an admin at version 2 is told nothing"
echo "ok: reading_is_told_at_bind"

# a_fresh_snapshot_changes_nothing: the helper's way to ask for a snapshot
# (unsubscribe and subscribe in one flush) leaves the list as it was.
n="$(readings)"
o="$(count "$PROV" 'select(.observed)')"
cmd 7 "$CONS" resubscribe 'select(.done == "resubscribe")'
wait_n "$PROV" 'select(.observed)' "$((o + 2))" "the app wasn't told off and on"
sleep 1
rig_assert_eq "$(readings)" "$n" "no reading event for a fresh snapshot"
echo "ok: a_fresh_snapshot_changes_nothing"

# an_app_is_listed_once: a second window of a listed app, read too.
(as_app app-flatpak-org.pikkoos.PapFlat-78.scope env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider org.example.NotMyName good) \
  </dev/null >"$TMP/flat2-provider.out" 2>"$TMP/flat2-provider.err" &
RIG_PIDS+=("$!")
wait_n "$CONS" 'select(.scene_added.app_id == "org.pikkoos.PapFlat")' 2 "the second PapFlat window reached no consumer"
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
wait_n "$TMP/flat2-provider.out" 'select(.observed.on == 1)' 1 "the second window isn't read"
sleep 1
rig_assert_eq "$(last_reading)" "$WANT" "each app once"
rig_assert_eq "$(readings)" "$n" "a second window of an app read changes nothing"
echo "ok: an_app_is_listed_once"

# a_minimised_window_is_listed: read while minimised (no longer on screen).
grant org.pikkoos.PapMin 1
(as_app app-flatpak-org.pikkoos.PapMin-79.scope env WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider org.example.PapMinWin good) \
  </dev/null >"$TMP/min-provider.out" 2>"$TMP/min-provider.err" &
RIG_PIDS+=("$!")
wait_n "$CONS" 'select(.scene_added.app_id == "org.pikkoos.PapMin")' 1 "the window to minimise reached no consumer"
MINIMISED='select(.app_id == "org.example.PapMinWin" and ((.state / 2 | floor) % 2) == 1)'
rig_wait 'jq -e "select(.app_id == \"org.example.PapMinWin\" and (.state % 2) == 1)" "$TMP/hooks-toplevels.out" >/dev/null' 15 \
  || fail "the new window never had the focus"
rig_key super+i
wait_n "$TMP/hooks-toplevels.out" "$MINIMISED" 1 "the window was not minimised"
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
rig_wait 'reads_app org.pikkoos.PapMin' 15 || fail "a minimised window's app isn't listed: $(last_reading)"
echo "ok: a_minimised_window_is_listed"

# unsubscribe_empties_the_list
cmd 7 "$CONS" unsubscribe 'select(.done == "unsubscribe")'
rig_wait '[ "$(last_reading)" = "[]" ]' 15 || fail "the list outlived the reads: $(last_reading)"
echo "ok: unsubscribe_empties_the_list"

# a_consumer_that_goes_ends_its_reads: a consumer that subscribes and then
# ends (as the helper's connection does after a dump).
n="$(readings)"
{ echo subscribe; sleep 2; } | timeout 4 "$BIN/pap-conformance" pap-consumer >"$TMP/brief.out" 2>"$TMP/brief.err" || true
grep -q '"done":"subscribe"' "$TMP/brief.out" || fail "the brief consumer didn't subscribe: $(cat "$TMP/brief.out" "$TMP/brief.err")"
rig_wait '[ "$(last_reading)" = "[]" ]' 15 || fail "the reads outlived their consumer: $(last_reading)"
rig_assert_eq "$(jq -c "$READING | .apps | length" "$ADM" | tail -n "+$((n + 1))" | sort -n | tail -n 1)" "$(($(jq length <<<"$WANT") + 1))" "while it read, every app was listed (PapMin too)"
kill -0 "$RIG_LABWC_PID" 2>/dev/null || fail "labwc died"
echo "ok: a_consumer_that_goes_ends_its_reads"

# ---- the shell's own surfaces: its dock, menu bar, app grid and home are
# scenes by name, with their place on the screen and fixed rights.
SHELL_ADDED='select(.shell_scene_added) | .shell_scene_added'
PLACE='select(.shell_scene_geometry) | .shell_scene_geometry'
GONE='select(.scene_removed) | .scene_removed'

# start_shell NAMESPACE: pikko-shell shows that surface, its commands on fd 6.
start_shell() {
  SHELL_OUT="$TMP/shell-$1-$RANDOM.out"
  rm -f "$TMP/shell.in"
  mkfifo "$TMP/shell.in"
  exec 6<>"$TMP/shell.in"
  "$BIN/pikko-shell" pap-shell "$1" <"$TMP/shell.in" >"$SHELL_OUT" 2>"$SHELL_OUT.err" &
  SHELL_PID=$!
  RIG_PIDS+=("$SHELL_PID")
  wait_n "$SHELL_OUT" 'select(.mapped)' 1 "pikko-shell's $1 did not map: $(cat "$SHELL_OUT" "$SHELL_OUT.err")"
}
stop_shell() { kill "$SHELL_PID" 2>/dev/null || true; exec 6>&-; }
shell_cmd() { cmd 6 "$SHELL_OUT" "$1" "select(.done == \"${1%% *}\")"; }
last() { jq -c "$2" "$1" | tail -n 1; }
# The last N lines of consumer A about shell scenes' places and commits.
tail_places() { jq -c 'select(.shell_scene_geometry or .scene_committed) | if .shell_scene_geometry then {place: .shell_scene_geometry.place} else {seq: .scene_committed.seq} end' "$CONS" | tail -n "$1" | tr '\n' ' '; }

# shell_surfaces_reach_the_consumer_by_name
n=0
for pair in pikko-dock:dock pikko-menubar:menubar pikko-appsgrid:appgrid pikko-home:home; do
  n=$((n + 1))
  start_shell "${pair%%:*}"
  wait_n "$CONS" "$SHELL_ADDED" "$n" "the consumer got no shell_scene_added for ${pair%%:*}"
  rig_assert_eq "$(last "$CONS" "$SHELL_ADDED | [.surface, .place, .rights, .size, .ring]")" \
    "[\"${pair##*:}\",[0,0,200,150],3,$RING_BYTES,\"ok\"]" "${pair%%:*}: its name, place, rights and ring"
  g="$(count "$CONS" "$GONE")"
  stop_shell
  wait_n "$CONS" "$GONE" "$((g + 1))" "no scene_removed when the shell went"
done
rig_assert_eq "$(count "$CONS" 'select((.scene_added.app_id // "") | test("pikko-shell"))')" 0 "a shell surface is never a scene_added"
echo "ok: shell_surfaces_reach_the_consumer_by_name"

# only_pikko_shell_publishes_shell_surfaces: those four from any other
# program, and any other layer surface from pikko-shell, stay refused. A
# sandboxed pikko-shell is not offered a layer shell at all.
for ns in pikko-dock pikko-menubar pikko-appsgrid pikko-home; do
  for exe in "$PROBE" "$BIN/pap-conformance"; do
    out="$TMP/not-shell.out"
    timeout 20 "$exe" pap-layer "$ns" </dev/null >"$out" 2>"$out.err" || true
    rig_assert_eq "$(head -n 1 "$out")" "protocol_error code=2 interface=plutos_agent_scene_v1" "$ns from $(basename "$exe") is not_a_toplevel"
  done
done
for ns in pikko-ccbar pikko-notif pikko-dock2 pikko-doc ""; do
  out="$TMP/other-ns.out"
  timeout 20 "$BIN/pikko-shell" pap-layer "$ns" </dev/null >"$out" 2>"$out.err" || true
  rig_assert_eq "$(head -n 1 "$out")" "protocol_error code=2 interface=plutos_agent_scene_v1" "pikko-shell's '$ns' is not_a_toplevel"
done
grep -qx zwlr_layer_shell_v1 "$TMP/apps.globals" && fail "the apps socket offers a layer shell: test a sandboxed pikko-shell's dock here"
rig_assert_eq "$(count "$CONS" "$SHELL_ADDED")" "$n" "none of them reached the consumer"
# A prompt of pikko-shell's own is still never readable: no error, no scene.
timeout 3 "$BIN/pikko-shell" pap-layer pikko-prompt </dev/null >"$TMP/shell-prompt.out" 2>"$TMP/shell-prompt.err" || true
rig_assert_eq "$(cat "$TMP/shell-prompt.out")" '{"mapped":true}' "pikko-shell's prompt maps and its scene is inert"
rig_assert_eq "$(count "$CONS" "$SHELL_ADDED")" "$n" "a prompt never reaches the consumer"
echo "ok: only_pikko_shell_publishes_shell_surfaces"

# shell_geometry_comes_before_its_commit
start_shell pikko-dock
n=$((n + 1))
wait_n "$CONS" "$SHELL_ADDED" "$n" "the dock did not come back"
DOCK="$(last "$CONS" "$SHELL_ADDED | .handle")"
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
c="$(count "$CONS" "$COMMITTED")"
shell_cmd "seq 3"
shell_cmd surface-commit
wait_n "$CONS" "$COMMITTED" "$((c + 1))" "no scene_committed for 3"
p="$(count "$CONS" "$PLACE")"
c="$(count "$CONS" "$COMMITTED")"
shell_cmd "move 30 40"
wait_n "$CONS" "$PLACE" "$((p + 1))" "no new place after the move"
rig_assert_eq "$(last "$CONS" "$PLACE")" "{\"handle\":$DOCK,\"place\":[30,40,200,150]}" "the dock's new place"
# Only the place changed: the seq on screen follows it, so a consumer whose
# reads split the two still takes them together.
wait_n "$CONS" "$COMMITTED" "$((c + 1))" "no scene_committed after a place alone"
rig_assert_eq "$(tail_places 2)" '{"place":[30,40,200,150]} {"seq":3} ' "the new place, then the seq on screen"
c="$(count "$CONS" "$COMMITTED")"
shell_cmd "size 260 90 7"
wait_n "$CONS" "$COMMITTED" "$((c + 1))" "no scene_committed for the resized frame"
rig_assert_eq "$(tail_places 2)" '{"place":[30,40,260,90]} {"seq":7} ' "the frame's place, then its seq"
shell_cmd "seq 8"
shell_cmd surface-commit
wait_n "$CONS" "$COMMITTED" "$((c + 2))" "no scene_committed for 8"
rig_assert_eq "$(count "$CONS" "$PLACE")" "$((p + 2))" "a commit in the same place says nothing about the place"
echo "ok: shell_geometry_comes_before_its_commit"

# shell_rights_are_fixed: no entry of the table raises them, whatever name it
# uses, and an invoke is refused with no_act.
for id in pikko-shell pikko-dock dock shell.dock; do grant "$id" 31; done
r="$(count "$CONS" 'select(.scene_rights)')"
x="$(count "$CONS" "$REFUSED")"
cmd 7 "$CONS" "invoke 0a" 'select(.done == "invoke")'
wait_n "$CONS" "$REFUSED" "$((x + 1))" "an invoke to the dock was not refused"
# Handle ids are used again, so only the refusals of this invoke count.
dock_refusal() { jq -c "$REFUSED" "$CONS" | tail -n "+$((x + 1))" | jq -c "select(.handle == $DOCK) | .reason"; }
rig_wait '[ -n "$(dock_refusal)" ]' 10 || fail "the invoke to the dock was not refused"
rig_assert_eq "$(dock_refusal)" 0 "it was refused with no_act"
rig_assert_eq "$(count "$CONS" 'select(.scene_rights)')" "$r" "the dock's rights did not change"
rig_assert_eq "$(count "$SHELL_OUT" "$INVOKED")" 0 "pikko-shell's dock never gets an invoke"
# A pikko-shell that runs in an app's unit with every right is no different.
grant org.pikkoos.PapShellish 31
(as_app app-org.pikkoos.PapShellish-11.scope timeout 4 "$BIN/pikko-shell" pap-layer pikko-home) </dev/null >"$TMP/shellish.out" 2>&1 || true
n=$((n + 1))
rig_assert_eq "$(last "$CONS" "$SHELL_ADDED | [.surface, .rights]")" '["home",3]' "see and see_text, whatever the unit's rights"
sleep 1
echo "ok: shell_rights_are_fixed"

# shell_scene_goes_when_it_is_not_shown: an unmap, and a fullscreen window
# over it (labwc hides the top layer then). It comes back as a new scene.
g="$(count "$CONS" "$GONE")"
shell_cmd unmap
wait_n "$CONS" "$GONE" "$((g + 1))" "no scene_removed after the dock's unmap"
rig_assert_eq "$(last "$CONS" "$GONE | .handle")" "$DOCK" "it names the dock"
shell_cmd remap
n=$((n + 1))
wait_n "$CONS" "$SHELL_ADDED" "$n" "no shell_scene_added after the remap"
rig_assert_eq "$(last "$CONS" "$SHELL_ADDED | .place")" "[30,40,260,90]" "back where it is now"
DOCK="$(last "$CONS" "$SHELL_ADDED | .handle")"
# A window of its own, the newest, so that nothing is above it.
rm -f "$TMP/full.in"
mkfifo "$TMP/full.in"
exec 4<>"$TMP/full.in"
WAYLAND_DISPLAY="$APPS" "$PROBE" pap-provider org.pikkoos.PapFull good <"$TMP/full.in" >"$TMP/full.out" 2>"$TMP/full.err" &
FULL=$!
RIG_PIDS+=("$FULL")
wait_n "$TMP/full.out" 'select(.mapped)' 1 "the fullscreen window did not map"
g="$(count "$CONS" "$GONE")"
cmd 4 "$TMP/full.out" "fullscreen on" 'select(.fullscreen == "on")'
wait_n "$CONS" "$GONE" "$((g + 1))" "the dock under a fullscreen window still has a scene"
rig_assert_eq "$(last "$CONS" "$GONE | .handle")" "$DOCK" "it names the dock"
cmd 4 "$TMP/full.out" "fullscreen off" 'select(.fullscreen == "off")'
n=$((n + 1))
wait_n "$CONS" "$SHELL_ADDED" "$n" "the dock did not come back after the fullscreen window"
DOCK="$(last "$CONS" "$SHELL_ADDED | .handle")"
kill "$FULL"
exec 4>&-
echo "ok: shell_scene_goes_when_it_is_not_shown"

# the_lock_holds_a_shell_scenes_place: the place moves with the commits.
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
rm -f "$TMP/lock2.in"
mkfifo "$TMP/lock2.in"
exec 4<>"$TMP/lock2.in"
(as_app app-org.pikkoos.PapLock-12.scope "$PROBE" pap-lock) <"$TMP/lock2.in" >"$TMP/lock2.out" 2>"$TMP/lock2.err" &
RIG_PIDS+=("$!")
wait_n "$TMP/lock2.out" 'select(.locked)' 1 "the session did not lock"
p="$(count "$CONS" "$PLACE")"
c="$(count "$CONS" "$COMMITTED")"
shell_cmd "size 300 80 12"
sleep 1
rig_assert_eq "$(count "$CONS" "$PLACE") $(count "$CONS" "$COMMITTED")" "$p $c" "no place and no commit while locked"
cmd 4 "$TMP/lock2.out" unlock 'select(.unlocked)'
exec 4>&-
wait_n "$CONS" "$COMMITTED" "$((c + 1))" "no scene_committed on unlock"
rig_assert_eq "$(tail_places 2)" '{"place":[30,40,300,80]} {"seq":12} ' "on unlock the place comes before its seq"
sleep 1
rig_assert_eq "$(count "$CONS" "$COMMITTED")" "$((c + 1))" "and the seq comes once"
echo "ok: the_lock_holds_a_shell_scenes_place"

# the_shells_mistakes_are_inert_scenes: none of them costs its connection,
# and the scene that is up stays up.
g="$(count "$CONS" "$GONE")"
shell_cmd late-ring
shell_cmd second-scene
for kind in unsealed size-lie pipe-wake; do shell_cmd "bad-ring $kind"; done
sleep 0.5
rig_assert_eq "$(count "$CONS" "$SHELL_ADDED")" "$n" "none of them became a scene"
rig_assert_eq "$(count "$CONS" "$GONE")" "$g" "the dock's own scene is still there"
c="$(count "$CONS" "$COMMITTED")"
shell_cmd "seq 13"
shell_cmd surface-commit
wait_n "$CONS" "$COMMITTED" "$((c + 1))" "the dock's scene no longer commits"
rig_assert_eq "$(last "$CONS" "$COMMITTED")" "{\"handle\":$DOCK,\"seq\":13}" "the first scene's seq, not the second's"
shell_cmd ring-again
wait_n "$CONS" "$GONE" "$((g + 1))" "a scene whose ring was sent twice is still there"
shell_cmd "seq 14"
shell_cmd surface-commit
kill -0 "$SHELL_PID" 2>/dev/null || fail "pikko-shell lost its connection: $(cat "$SHELL_OUT")"
grep -q protocol_error "$SHELL_OUT" && fail "pikko-shell got a protocol error: $(cat "$SHELL_OUT")"
echo "ok: the_shells_mistakes_are_inert_scenes"

# shell_scenes_leak_nothing: 100 rounds of unmap and map on one scene, then
# 100 with a new surface, scene and ring each.
shell_cmd "rounds 1"
n=$((n + 1))
wait_n "$CONS" "$SHELL_ADDED" "$n" "the dock did not come back"
sleep 1
BASE="$(fds)"
COUNTS="$(hook "pap count")"
shell_cmd "unmap-rounds 100"
shell_cmd "rounds 100"
n=$((n + 200))
wait_n "$CONS" "$SHELL_ADDED" "$n" "a round did not reach the consumer"
rig_wait '[ "$(fds)" -le "$BASE" ]' 15 ||
  fail "200 rounds left fds: $BASE before, $(fds) after: $(find "/proc/$RIG_LABWC_PID/fd" -mindepth 1 -printf '%l\n' | sed 's/[0-9]\{2,\}/N/g' | sort | uniq -c | sort -rn | head -n 5 | paste -sd, -)"
rig_wait '[ "$(hook "pap count")" = "$COUNTS" ]' 10 || fail "200 rounds left scenes or handles: $COUNTS before, $(hook "pap count") after"
stop_shell
rig_wait '[ "$(hook "pap count" | jq .shell)" = 0 ]' 10 || fail "a shell scene outlived the shell: $(hook "pap count")"
kill -0 "$RIG_LABWC_PID" 2>/dev/null || fail "labwc died"
cmd 7 "$CONS" unsubscribe 'select(.done == "unsubscribe")'
echo "ok: shell_scenes_leak_nothing ($BASE fds, $COUNTS)"

# ---- session 2: the shipped build (the .deb's labwc)
DEB="$(find os/pikko-labwc/out -maxdepth 1 -name 'pikko-labwc_*.deb' | head -n 1)"
[ -n "$DEB" ] || fail "no os/pikko-labwc/out/pikko-labwc_*.deb (build-run.sh --test-hooks writes it too)"
dpkg-deb -x "$DEB" "$TMP/release"
rig_assert_eq "$(grep -c -a PIKKO_LABWC_TEST_CGROUP_DIR "$TMP/release/usr/bin/labwc" || true)" 0 "the shipped labwc never reads cgroups from a test folder"
exec 5>&- 7>&- 8>&- 9>&-
rig_down
export RIG_LABWC="$TMP/release/usr/bin/labwc"
start_session rel
"$BIN/pap-conformance" globals >"$TMP/rel-conformance.globals"
"${HELPER[@]}" globals >"$TMP/rel-helper.globals"
grep -qx plutos_agent_consumer_v1 "$TMP/rel-helper.globals" || fail "the shipped build offers agentd's helper no plutos_agent_consumer_v1"
if grep -qx plutos_agent_consumer_v1 "$TMP/rel-conformance.globals"; then fail "the shipped build offers pap-conformance the consumer"; fi
refused plutos_agent_consumer_v1 "$BIN/pap-conformance" pap-consumer
echo "ok: pap_conformance_binds_consumer_only_with_test_hooks (the shipped build refuses it)"

start_consumer rel "${HELPER[@]}"
start_admin rel
start_provider rel
rig_wait '[ -n "$(window_id rel)" ]' 15 || fail "the shipped build never listed $APP"
# The xdg app_id, and the identity the test-hook build would read from the
# test folder: the shipped build reads the real cgroup, where the rig's
# provider is in no app scope.
grant "$APP" 31
grant "$ID" 31
cmd 7 "$CONS" subscribe 'select(.done == "subscribe")'
sleep 1.5
rig_assert_eq "$(count "$CONS" 'select(.scene_added)')" 0 "an app in no app scope gets no rights, whatever its app_id"
rig_assert_eq "$(count "$PROV" 'select(.observed)')" 0 "nobody observes it"
echo "ok: release_build_passes_no_ring_without_identity"

echo "pap_protocol OK"
