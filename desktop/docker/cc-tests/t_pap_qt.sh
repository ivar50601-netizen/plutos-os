#!/usr/bin/env bash
# The Qt 6 provider plugin for PAP (Task 42, desktop/pap-qt), in Qt apps on a
# live rig: the PySide6 practice app (desktop/docker/rig/practice/
# practice_qt.py) with the plugin on its QT_PLUGIN_PATH.
#   c_bindings_are_current: the committed protobuf-c bindings are what
#     protoc-c makes of core/pap-schema/proto/pap-v1.proto (regen.sh --check)
#   qt_ring_reads_in_rust_consumer: the plugin's C ring producer (ring.c)
#     against pap-schema's RingConsumer (pap-qt-ring-check driving the
#     ring_peer example): sizes and seals, frames in order across many wraps,
#     a largest part that waits on Full without resync, a drop that sets
#     resync, lengths no frame has
#   qt_practice_passes_conformance: pap-conformance passes all thirteen
#     scenarios on the practice app's conformance page
#   qt_send_button_has_press: the mail page's Send button arrives as a button
#     that offers press
#   qt_password_has_no_value: the login page's password, typed in and then
#     shown as plain text, arrives as a secure password input, and its text
#     is in no frame the plugin wrote
#   qt_refuses_another_qt_version: in an app on a Qt other than the one it
#     was built for (faked, PLUTOS_PAP_QT_TEST_RUNTIME_VERSION), the plugin
#     says so in one line and starts nothing: no window reaches the consumer
#   qt_password_revealed_before_observed_stays_secure: the same password
#     shown as plain text while nobody observes yet (the checker observes
#     4 s after the window shows; the reveal is 1.5 s in) is still secure
#     and in no frame
#   qt_tree_items_offer_expand_and_collapse: a folded tree item offers
#     expand (5), an open one collapse (6)
#   qt_qml_password_has_no_value: in Qt Quick, a TextField in password mode
#     arrives secure, and its text is in no frame
# It also prints what the secure pass costs a window's show (5,000 rows),
# against the accessible walk the first version did.
#
# The checker binds the consumer on the trusted socket, which the test-hook
# labwc allows a program named pap-conformance (Task 21, F4). The probe's
# pap-admin plays the shell and grants the practice app its rights.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh

TMP="$(mktemp -d /tmp/cc-pap-qt.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in "$TMP"/*.json "$TMP"/*.jsonl "$TMP"/*.err "$TMP"/*.log "${RIG_OUT:-/nonexistent}/labwc.log"; do [ -f "$f" ] || continue; echo "--- $f" >&2; tail -n 60 "$f" | cut -c -800 >&2; done; }; exec 5>&-; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
fail() { echo "$*" >&2; exit 1; }

# ---- c_bindings_are_current
[ -x desktop/pap-qt/regen.sh ] || fail "there is no Qt provider plugin (desktop/pap-qt)"
desktop/pap-qt/regen.sh --check
echo "ok: c_bindings_are_current"

export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pap-conformance
cargo build --quiet --manifest-path core/Cargo.toml -p pap-schema --example ring_peer
PROBE="$PWD/core/target/debug/examples/probe"
# labwc knows the checker by its program's name.
CONF="$PWD/core/target/debug/pap-conformance"
PEER="$PWD/core/target/debug/examples/ring_peer"

BUILD="$TMP/build"
cmake -S desktop/pap-qt -B "$BUILD" -DCMAKE_BUILD_TYPE=Release >"$TMP/cmake.log" 2>&1 ||
  fail "cmake could not configure desktop/pap-qt"
cmake --build "$BUILD" -j "$(nproc)" >"$TMP/build.log" 2>&1 || fail "desktop/pap-qt did not build"
[ -f "$BUILD/plugins/accessiblebridge/libpap-qt.so" ] || fail "no plugin at plugins/accessiblebridge"

# ---- qt_ring_reads_in_rust_consumer
"$BUILD/pap-qt-ring-check" "$PEER" >"$TMP/ring.log" 2>&1 || true
cat "$TMP/ring.log"
grep -qx "ok: all" "$TMP/ring.log" || fail "the C ring and the Rust consumer disagree"
echo "ok: qt_ring_reads_in_rust_consumer"

PAP_DIR="$TMP/pap"
mkdir -p "$PAP_DIR/bin" "$PAP_DIR/cgroups"
cp "$PROBE" "$PAP_DIR/bin/pikko-shell"
export PIKKO_LABWC_TEST_CGROUP_DIR="$PAP_DIR/cgroups"
export PIKKO_LABWC_TEST_SOCK="$PAP_DIR/hook.sock"

# The practice app as an app of its own, in a Flatpak scope.
QT_ID=org.plutos.PracticeQt
cat >"$PAP_DIR/bin/as-qt" <<E2
#!/usr/bin/env bash
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-$QT_ID-%s.scope\n' "\$\$" >"$PAP_DIR/cgroups/\$\$"
exec "\$@"
E2
chmod +x "$PAP_DIR/bin/as-qt"
PRACTICE="'$PAP_DIR/bin/as-qt' python3 -I '$PWD/desktop/docker/rig/practice/practice_qt.py'"

rig_up --trusted
pap_admin_up
pap_grant "$QT_ID" 7
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
mkdir -p "$HOME"
# Qt on the rig's compositor, with the plugin, saying what it does.
export QT_QPA_PLATFORM=wayland QT_PLUGIN_PATH="$BUILD/plugins" QT_WAYLAND_DISABLE_WINDOWDECORATION=1
export PLUTOS_PAP_QT_DEBUG=1

# ---- qt_practice_passes_conformance
SCENARIOS='["hello_lists_features","snapshot_then_diffs_apply_cleanly","upserts_carry_only_changed_fields","text_delta_matches_value","snapshot_parts_complete","overflow_sets_resync_and_next_commit_is_snapshot","secure_nodes_have_no_value","invoke_press_returns_done_with_result_seq","late_invoke_is_refused_late_and_not_run","unknown_verb_is_refused","no_frames_while_unobserved","ids_never_reused","unknown_role_keeps_raw_string"]'
RC=0
"$CONF" --provider "$PRACTICE --page conformance --log '$TMP/conformance.log'" --json \
  >"$TMP/conformance.json" 2>"$TMP/conformance.err" || RC=$?
echo "conformance: exit $RC"
jq -r '.scenarios[] | "  \(if .pass then "PASS" else "FAIL" end) \(.name)\(if .pass then "" else ": \(.detail)" end)"' "$TMP/conformance.json" || true
rig_assert_eq "$(jq -c '[.scenarios[].name]' "$TMP/conformance.json")" "$SCENARIOS" "the report names every scenario, in order"
rig_assert_eq "$(jq -c '[.scenarios[] | select(.pass | not) | .name]' "$TMP/conformance.json")" "[]" "the Qt provider passes every scenario"
rig_assert_eq "$RC" 0 "and the checker says so with its exit code"
echo "ok: qt_practice_passes_conformance"

# ---- qt_send_button_has_press
RC=0
"$CONF" --provider "$PRACTICE --page mail" --dump 3 >"$TMP/mail.jsonl" 2>"$TMP/mail.err" || RC=$?
rig_assert_eq "$RC" 0 "the mail page's tree was read"
send="$(jq -c 'select(.name == "Send")' "$TMP/mail.jsonl")"
rig_assert_eq "$(jq -r '.role' <<<"$send")" "Button" "Send is a button"
rig_assert_eq "$(jq -c '.actions | index(1) != null' <<<"$send")" "true" "that offers press (action 1)"
rig_assert_eq "$(jq -c 'select(.key == "To") | .role' "$TMP/mail.jsonl")" '"TextInput"' "and To is a text field, keyed by its name"
echo "ok: qt_send_button_has_press"

# ---- qt_password_has_no_value
PW="practice-qt-pw-5c1e"
RC=0
"$CONF" --provider "$PRACTICE --page login --fill Password=$PW --fill Username=student --reveal 1500 --log '$TMP/login.log'" \
  --dump 4 --raw "$TMP/login.raw" >"$TMP/login.jsonl" 2>"$TMP/login.err" || RC=$?
rig_assert_eq "$RC" 0 "the login page's tree was read"
grep -qx "revealed:Password" "$TMP/login.log" || fail "the password was never shown as plain text"
pw="$(jq -c 'select(.key == "Password")' "$TMP/login.jsonl")"
rig_assert_eq "$(jq -r '.role' <<<"$pw")" "PasswordInput" "the password field is a password input"
rig_assert_eq "$(jq -r '.secure' <<<"$pw")" "true" "marked secure, though it shows its text now"
rig_assert_eq "$(jq -c 'select(.key == "Username") | .value' "$TMP/login.jsonl")" '"student"' "the user name field's value is read"
[ -s "$TMP/login.raw" ] || fail "no frame came"
rig_assert_eq "$(grep -c -a -F "$PW" "$TMP/login.raw" || true)" 0 "and the password's text is in no frame"
echo "ok: qt_password_has_no_value"

# ---- qt_refuses_another_qt_version
RC=0
PLUTOS_PAP_QT_TEST_RUNTIME_VERSION=6.99.0 "$CONF" --provider "$PRACTICE --page mail" --dump 2 --wait 8 \
  >"$TMP/version.jsonl" 2>"$TMP/version.err" || RC=$?
rig_assert_eq "$RC" 1 "no window of an app on another Qt reaches the consumer"
grep -q "^pap-qt: built for Qt [0-9.]*, this app runs Qt 6.99.0: not started$" "$TMP/version.err" ||
  fail "the plugin did not say in one line why it did not start"
echo "ok: qt_refuses_another_qt_version"

# ---- qt_password_revealed_before_observed_stays_secure
PW2="practice-qt-early-9d2b"
RC=0
"$CONF" --provider "$PRACTICE --page login --fill Password=$PW2 --reveal 1500 --log '$TMP/early.log'" \
  --dump 3 --observe-after 4 --raw "$TMP/early.raw" >"$TMP/early.jsonl" 2>"$TMP/early.err" || RC=$?
rig_assert_eq "$RC" 0 "the login page's tree was read"
grep -qx "revealed:Password" "$TMP/early.log" || fail "the password was never shown as plain text"
pw="$(jq -c 'select(.key == "Password")' "$TMP/early.jsonl")"
rig_assert_eq "$(jq -r '.secure' <<<"$pw")" "true" "shown as plain text before anybody observed, it is still secure"
[ -s "$TMP/early.raw" ] || fail "no frame came"
rig_assert_eq "$(grep -c -a -F "$PW2" "$TMP/early.raw" || true)" 0 "and its text is in no frame"
echo "ok: qt_password_revealed_before_observed_stays_secure"

# ---- qt_tree_items_offer_expand_and_collapse
RC=0
"$CONF" --provider "$PRACTICE --page tree" --dump 3 >"$TMP/tree.jsonl" 2>"$TMP/tree.err" || RC=$?
rig_assert_eq "$RC" 0 "the tree page's tree was read"
rig_assert_eq "$(jq -c 'select(.name == "Documents") | [(.actions | index(5) != null), (.actions | index(6) != null)]' "$TMP/tree.jsonl")" \
  "[true,false]" "the folded folder offers expand, not collapse"
rig_assert_eq "$(jq -c 'select(.name == "Pictures") | [(.actions | index(5) != null), (.actions | index(6) != null)]' "$TMP/tree.jsonl")" \
  "[false,true]" "the open folder offers collapse, not expand"
echo "ok: qt_tree_items_offer_expand_and_collapse"

# ---- qt_qml_password_has_no_value
PW3="practice-qml-pw-4e7a"
RC=0
"$CONF" --provider "$PRACTICE --page qml --fill Password=$PW3 --fill Username=student" \
  --dump 4 --raw "$TMP/qml.raw" >"$TMP/qml.jsonl" 2>"$TMP/qml.err" || RC=$?
rig_assert_eq "$RC" 0 "the QML page's tree was read"
pw="$(jq -c 'select(.key == "Password")' "$TMP/qml.jsonl")"
rig_assert_eq "$(jq -r '.secure' <<<"$pw")" "true" "the QML password field is secure"
rig_assert_eq "$(jq -c 'select(.key == "Username") | .secure' "$TMP/qml.jsonl")" "false" "the user name field is there, not secure"
[ -s "$TMP/qml.raw" ] || fail "no frame came"
rig_assert_eq "$(grep -c -a -F "$PW3" "$TMP/qml.raw" || true)" 0 "and the password's text is in no frame"
echo "ok: qt_qml_password_has_no_value"

# ---- what the secure pass costs a window's show (measured, not judged)
PLUTOS_PAP_QT_MEASURE=1 "$CONF" --provider "$PRACTICE --page list --rows 5000" --dump 1 \
  >/dev/null 2>"$TMP/measure.err" || true
grep "^pap-qt: measure:" "$TMP/measure.err" || fail "no measurement"
