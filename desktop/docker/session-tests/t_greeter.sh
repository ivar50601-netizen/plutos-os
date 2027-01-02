#!/usr/bin/env bash
# Session test: pikko-greeter's greetd flow, people, power and accessibility
# switches (SP3 Task 14), against the fake greetd (auth/src/bin/greetd_fake.rs),
# the rig's Accounts and logind mocks and a passphrase generated per run
# (never committed).
#   desktop/docker/rig-run.sh desktop/docker/session-tests/run.sh t_greeter
# Needs the prebuilt UI (desktop/docker/ui-run.sh npm run build).
# Also checks that pikko-session leaves and removes its crash marker.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -uo pipefail
cd "$(dirname "$0")/../../.." || exit 2
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=lock.sh
. desktop/docker/session-tests/lock.sh
cleanup() {
  rm -f /etc/pikko-test/slow /etc/pikko-test/power-deny
  rig_down
}
trap cleanup EXIT

shell_ui_ready || exit 1
cargo build -q --manifest-path desktop/Cargo.toml -p pikko-greeter --features test-hooks || exit 1
cargo build -q --manifest-path desktop/Cargo.toml -p pikko-auth --features fake --bin greetd_fake || exit 1
cargo build -q --manifest-path desktop/Cargo.toml -p pikko-session --features test-hooks || exit 1
BIN="$PWD/desktop/target/debug"
rm -f /etc/pikko-test/slow /etc/pikko-test/power-deny

GT_PID=""
GT_LOG=""
GT_N=0
GREETD_LOG=""

# --- the pikko-session crash marker (no compositor needed) -----------------
SESS_RT="$(mktemp -d /tmp/pikko-greeter-session.XXXXXX)"
chmod 700 "$SESS_RT"
mkdir -p "$SESS_RT/markers" "$SESS_RT/bin"
printf '%s\n' '#!/bin/sh' \
  '[ -f "$PIKKO_GREETER_RUN_DIR/started-$(id -u)" ] || exit 9' \
  'exit "${LABWC_EXIT:-0}"' >"$SESS_RT/bin/labwc"
chmod +x "$SESS_RT/bin/labwc"
run_session() { # EXIT_CODE: runs pikko-session over the stub labwc; its status
  XDG_RUNTIME_DIR="$SESS_RT" XDG_SESSION_ID=7 PIKKO_SESSION_NO_SYSTEMD=1 \
    GSETTINGS_BACKEND=keyfile XDG_CONFIG_HOME="$SESS_RT/config" \
    PIKKO_SESSION_LABWC="$SESS_RT/bin/labwc" PIKKO_SESSION_LABWC_CONFIG=/nonexistent \
    PIKKO_SESSION_START=/bin/true PIKKO_GREETER_RUN_DIR="$SESS_RT/markers" LABWC_EXIT="$1" \
    "$BIN/pikko-session" >"$SESS_RT/session.log" 2>&1
}
MARKER="$SESS_RT/markers/started-$(id -u)"
run_session 0
rig_assert_eq "$?" 0 "pikko-session returns labwc's status 0 (marker present while labwc ran)"
rig_assert_eq "$([ -e "$MARKER" ] && echo there || echo gone)" gone "a clean end removes the marker"
run_session 3
rig_assert_eq "$?" 3 "pikko-session returns labwc's status 3"
rig_assert_eq "$([ -e "$MARKER" ] && echo there || echo gone)" there "a crash leaves the marker"
rm -f "$MARKER"
rm -rf "$SESS_RT/markers"
run_session 0
rig_assert_eq "$?" 9 "no marker folder: no marker, and the session still runs"
rm -rf "$SESS_RT"

# --- helpers ---------------------------------------------------------------
greetd_up() { # starts the fake greetd (call after rig_up); sets GREETD_LOG, GREETD_SOCK
  GREETD_SOCK="$RIG_RUNTIME/greetd.sock"
  GREETD_LOG="$RIG_OUT/greetd-$$.log"
  : >"$GREETD_LOG"
  export GREETD_SOCK
  GREETD_FAKE_LOG="$GREETD_LOG" rig_spawn "$BIN/greetd_fake" >"$RIG_OUT/greetd-fake.out" 2>&1
  rig_wait 'grep -qx READY "$GREETD_LOG"' 10 || rig_assert_eq "no" "READY" "the fake greetd starts"
}

gt_start() { # [VAR=val…]: starts the greeter; sets GT_PID, GT_LOG
  GT_N=$((GT_N + 1))
  GT_LOG="$RIG_OUT/greeter-$GT_N.log"
  rig_spawn env PIKKO_GREETER_RUN_DIR="$RIG_RUNTIME/gruns" PIKKO_GREETER_STATE_DIR="$RIG_RUNTIME/gstate" \
    "$@" "$BIN/pikko-greeter" >"$GT_LOG" 2>&1
  GT_PID="$RIG_LAST_PID"
}

gt_state() {
  python3 - <<'PY'
import dbus

bus = dbus.SessionBus()
o = bus.get_object("org.pikkoos.Greeter", "/org/pikkoos/GreeterTest1")
print(dbus.Interface(o, "org.pikkoos.GreeterTest1").State())
PY
}

gt_json() { # EXPR over the state `s`
  gt_state | python3 -c 'import json, sys; s = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"
}

gt_call() { # JSON-BODY: one bridge call made as the greeter page; prints the reply JSON
  python3 - "$1" <<'PY'
import json
import sys

import dbus

bus = dbus.SessionBus()
o = bus.get_object("org.pikkoos.Greeter", "/org/pikkoos/GreeterTest1")
print(dbus.Interface(o, "org.pikkoos.GreeterTest1").Call(json.dumps({"id": 1, "body": json.loads(sys.argv[1])})))
PY
}

gt_wait_listed() { # waits until the greeter has its people (or a notice)
  if ! rig_wait '[ "$(gt_json "bool(s[\"users\"] or s[\"notice\"])" 2>/dev/null)" = True ]' 60; then
    cat "$GT_LOG" >&2
    rig_assert_eq "no state" "state" "the greeter shows its people"
  fi
}

gt_wait_typing() { # waits until greetd has the person and the field has the keyboard
  gt_wait_listed
  WANT_CREATES="$1" # read by the rig_wait below
  export WANT_CREATES
  if ! rig_wait '[ "$(grep -c "^CREATE " "$GREETD_LOG")" -ge "$WANT_CREATES" ]' 20; then
    cat "$GREETD_LOG" "$GT_LOG" >&2
    rig_assert_eq "no session" "session" "greetd was asked for a session"
  fi
  rig_wait '[ "$(lock_atspi focused)" = yes ]' 30 || true
}

greetd_count() { grep -c "^$1" "$GREETD_LOG" || true; }

wait_auth() { # TEXT: an AUTH line containing TEXT in the greeter's log
  WANT_AUTH="$1"
  if ! rig_wait 'grep "^AUTH " "$GT_LOG" | grep -qF "$WANT_AUTH"' 15; then
    cat "$GT_LOG" >&2
    rig_assert_eq "no line" "$WANT_AUTH" "the greeter reported $WANT_AUTH"
  fi
}

gt_wait_exit() { # waits for the greeter to end; returns its status
  if ! rig_wait '! kill -0 "$GT_PID" 2>/dev/null' "${1:-20}"; then
    cat "$GT_LOG" >&2
    rig_assert_eq "still running" "exited" "the greeter exits"
  fi
  wait "$GT_PID"
}

gt_stop() {
  kill "$GT_PID" 2>/dev/null || true
  wait "$GT_PID" 2>/dev/null || true
}

fresh() { # [VAR=val…]: a greeter with one person that is ready for typing
  gt_start "$@"
  gt_wait_typing "$((CREATES_SO_FAR + 1))"
  CREATES_SO_FAR=$((CREATES_SO_FAR + 1))
}
CREATES_SO_FAR=0

# ===========================================================================
# Scenario A: no AccountsService (the list comes from /etc/passwd): one person.
# ===========================================================================
rig_up
rig_mock_start_file desktop/docker/rig/logind_mock.py org.freedesktop.login1 || exit 1
mkdir -p "$RIG_RUNTIME/gruns" "$RIG_RUNTIME/gstate"
greetd_up
lock_passphrase

# --- accounts_service_down_falls_back_to_passwd, single_user_goes_straight_to_password
fresh
rig_assert_eq "$(gt_json '[u["uid"] for u in s["users"]]')" "[1000]" "accounts_service_down_falls_back_to_passwd"
rig_assert_eq "$(gt_json 's["selected"]')" 1000 "single_user_goes_straight_to_password"
rig_assert_eq "$(gt_json 's["users"][0]["signed_in"]')" True "the rig's session marks the person signed in"
rig_assert_eq "$(gt_json 's["notice"]')" None "no notice"
rig_assert_eq "$(gt_json 's["page_output"]')" "HEADLESS-1" "the page is on the first output"
rig_assert_eq "$(gt_json 's["wallpaper_outputs"]')" "[]" "one output: no wallpaper windows"

# --- the page is sent the state when it says it listens (surface_ready), not only when it has
# loaded: what is sent before its listeners are there is lost.
TOLD_BEFORE="$(gt_json 's["told_page"]')"
export TOLD_BEFORE
gt_call '{"call":"surface_ready"}' >/dev/null
if rig_wait '[ "$(gt_json "s[\"told_page\"]")" -gt "$TOLD_BEFORE" ]' 5; then told=yes; else told=no; fi
rig_assert_eq "$told" yes "the_page_is_told_its_state_once_it_listens"

# --- empty_password_is_not_submitted
rig_key Return
sleep 1
rig_assert_eq "$(greetd_count ANSWER)" 0 "empty_password_is_not_submitted"

# --- oversized_password_is_wrong_and_not_sent (600 bytes)
BIG="$(head -c 600 /dev/zero | tr '\0' 'a')"
rig_type "$BIG"
rig_key Return
wait_auth '"kind":"wrong","attempts":1'
sleep 0.5
rig_assert_eq "$(greetd_count ANSWER)" 0 "oversized_password_is_wrong_and_not_sent"
rig_assert_eq "$(gt_json 's["auth"]["kind"]')" wrong "the page is told the password was wrong"

# --- wrong_password_shows_words_and_starts_a_new_session
rig_wait '[ "$(lock_atspi focused)" = yes ]' 10 || true
rig_type "wrong-$RANDOM"
rig_key Return
wait_auth '"kind":"wrong","attempts":2'
rig_wait '[ "$(greetd_count CREATE)" -ge 2 ]' 10 || true
rig_assert_eq "$(greetd_count 'AUTH_FAILED')" 1 "greetd refused the wrong password"
rig_assert_eq "$(grep -c '^CREATE ' "$GREETD_LOG")" 2 "wrong_password_shows_words_and_starts_a_new_session: a new session"
rig_assert_eq "$(grep '^CREATE ' "$GREETD_LOG" | sort -u | wc -l)" 1 "the new session is for the same person"
rig_assert_eq "$(grep -c '^CANCEL' "$GREETD_LOG")" 1 "greetd cancelled the failed one"
# The same greeter takes the right password next, and then ends.
rig_wait '[ "$(lock_atspi focused)" = yes ]' 20 || true
lock_type_and_enter "$PASSPHRASE"
gt_wait_exit
rig_assert_eq "$?" 0 "the greeter exits 0 after sign-in"
rig_assert_eq "$(grep '^START ' "$GREETD_LOG")" 'START ["/usr/bin/pikko-session"] []' "right_password_starts_exact_session_and_exits_0"
CREATES_SO_FAR="$(grep -c '^CREATE ' "$GREETD_LOG")"

# --- greeter_exit_leaves_no_greeter_or_web_process
rig_wait '! pgrep -x pikko-greeter >/dev/null' 5 || rig_assert_eq "running" "gone" "no pikko-greeter process after sign-in"
rig_wait '! pgrep -f WebKitWebProcess >/dev/null' 5 || {
  pgrep -af WebKitWebProcess >&2
  rig_assert_eq "running" "gone" "greeter_exit_leaves_no_greeter_or_web_process"
}

# --- double_enter_sends_one_answer (greetd takes 3 s)
: >"$GREETD_LOG"
CREATES_SO_FAR=0
fresh
touch /etc/pikko-test/slow
rig_type "slow-$RANDOM"
rig_key Return
rig_wait '[ "$(greetd_count ANSWER)" -ge 1 ]' 10 || true
rig_assert_eq "$(lock_atspi insensitive)" yes "the field is insensitive while greetd checks"
rig_key Return
rig_key Return
sleep 5
rig_assert_eq "$(greetd_count ANSWER)" 1 "double_enter_sends_one_answer"
rm -f /etc/pikko-test/slow
gt_stop

# --- password_never_in_dom_state_or_logs
: >"$GREETD_LOG"
CREATES_SO_FAR=0
lock_passphrase "secret-fx-$RANDOM$RANDOM"
fresh
rig_type "$PASSPHRASE"
sleep 1
STATE="$(gt_state)"
if grep -qF "$PASSPHRASE" <<<"$STATE"; then
  rig_assert_eq "in the state" "not in the state" "password_never_in_dom_state_or_logs: State()"
fi
if gt_json 's["dom_input_types"]' | grep -qi password; then
  rig_assert_eq "$(gt_json 's["dom_input_types"]')" "no password" "no web view has a password input"
fi
rig_assert_eq "$(gt_json 's["web_process_count"]')" 1 "one shared web process"
rig_key Return # the right passphrase is already typed; it must not appear anywhere
gt_wait_exit
rig_assert_eq "$?" 0 "the typed passphrase signs in"
for f in "$GT_LOG" "$GREETD_LOG" "$RIG_OUT/greetd-fake.out" "$RIG_OUT/labwc.log"; do
  if grep -qF "$PASSPHRASE" "$f"; then
    rig_assert_eq "in $f" "not in a log" "password_never_in_dom_state_or_logs"
  fi
done
lock_passphrase

# --- crash_notice_shows_once_per_marker (a marker with no live session)
: >"$GREETD_LOG"
CREATES_SO_FAR=0
mkdir -p "$RIG_RUNTIME/gruns"
: >"$RIG_RUNTIME/gruns/started-1234"
fresh
rig_assert_eq "$(gt_json 's["notice"]')" "Your last session stopped unexpectedly. Your files are safe." "the crash notice shows"
gt_stop
fresh
rig_assert_eq "$(gt_json 's["notice"]')" None "crash_notice_shows_once_per_marker: the notice is absent after a restart"
gt_stop

# --- orca_started_with_fixed_argv_and_missing_orca_is_reported
ORCA_LOG="$RIG_RUNTIME/orca-argc"
printf '%s\n' '#!/bin/sh' "echo \"argc=\$#\" >>\"$ORCA_LOG\"" 'exec sleep 60' >"$RIG_RUNTIME/orca-stub"
chmod +x "$RIG_RUNTIME/orca-stub"
fresh PIKKO_GREETER_ORCA="$RIG_RUNTIME/orca-stub"
gt_call '{"call":"greeter_access","args":{"setting":"screen_reader","on":true}}' >/dev/null
rig_wait '[ -s "$ORCA_LOG" ]' 10 || rig_assert_eq "never started" "started" "the screen reader starts"
rig_assert_eq "$(head -1 "$ORCA_LOG")" "argc=0" "orca runs with a fixed (empty) argv"
rig_assert_eq "$(gt_json 's["access"]["screen_reader"]')" True "the switch is on"
gt_call '{"call":"greeter_access","args":{"setting":"screen_reader","on":false}}' >/dev/null
rig_assert_eq "$(gt_json 's["access"]["screen_reader"]')" False "the switch is off"
gt_stop
fresh PIKKO_GREETER_ORCA=/nonexistent/orca
gt_call '{"call":"greeter_access","args":{"setting":"screen_reader","on":true}}' >/dev/null
rig_assert_eq "$(gt_json 's["notice"]')" "Screen reader isn't installed" "a missing screen reader is reported"
rig_assert_eq "$(gt_json 's["access"]["screen_reader"]')" False "and the switch stays off"
gt_call '{"call":"greeter_access","args":{"setting":"high_contrast","on":true}}' >/dev/null
gt_call '{"call":"greeter_access","args":{"setting":"bigger_text","on":true}}' >/dev/null
rig_assert_eq "$(gt_json '(s["access"]["high_contrast"], s["access"]["bigger_text"])')" "(True, True)" "the other two switches apply to the greeter"
# The page may not ask for anything outside the greeter's own calls.
rig_assert_eq "$(gt_call '{"call":"agent_ask","args":{"text":"hi"}}' | python3 -c 'import json, sys; print(json.load(sys.stdin)["err"] is not None)')" True "an agent call from the greeter is refused"
gt_stop
rig_down

# ===========================================================================
# Scenario B: AccountsService is up and lists nobody who can sign in.
# ===========================================================================
rig_up
rig_mock_start_file desktop/docker/rig/logind_mock.py org.freedesktop.login1 || exit 1
rig_mock_start_file desktop/docker/rig/accounts_mock.py org.freedesktop.Accounts || exit 1
mkdir -p "$RIG_RUNTIME/gruns" "$RIG_RUNTIME/gstate"
greetd_up
gdbus call --system -d org.freedesktop.Accounts -o /org/freedesktop/Accounts \
  -m org.freedesktop.DBus.Mock.AddUser 999 sys "System" "" false true >/dev/null
gt_start
gt_wait_listed
rig_assert_eq "$(gt_json 's["notice"]')" "No one can sign in on this computer yet." "no_users_shows_notice"
rig_assert_eq "$(gt_json 's["users"]')" "[]" "no people listed"
rig_assert_eq "$(greetd_count CREATE)" 0 "greetd is not asked for a session"
gt_stop
rig_down

# ===========================================================================
# Scenario C: several people (two outputs).
# ===========================================================================
rig_up --outputs 2
rig_mock_start_file desktop/docker/rig/logind_mock.py org.freedesktop.login1 || exit 1
rig_mock_start_file desktop/docker/rig/accounts_mock.py org.freedesktop.Accounts || exit 1
mkdir -p "$RIG_RUNTIME/gruns" "$RIG_RUNTIME/gstate"
greetd_up
lock_passphrase
add_user() { # UID NAME REAL ICON LOCKED SYSTEM
  gdbus call --system -d org.freedesktop.Accounts -o /org/freedesktop/Accounts \
    -m org.freedesktop.DBus.Mock.AddUser "$1" "$2" "$3" "$4" "$5" "$6" >/dev/null
}
add_user 1000 ubuntu Zoe "/etc/passwd" false false
add_user 1001 asha Asha "/tmp/not-in-the-icon-folder.png" false false
add_user 1002 ravi ravi "" false false
add_user 1003 lockd Locked "" true false
add_user 999 sys System "" false true
# ravi is signed in too (ubuntu already is, through the mock's own session).
gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1 \
  -m org.freedesktop.DBus.Mock.AddSession 4 seat0 1002 ravi false >/dev/null
gt_start
gt_wait_listed

# --- many_users_are_sorted_with_signed_in_flag
rig_assert_eq "$(gt_json '[(u["display"], u["signed_in"]) for u in s["users"]]')" \
  "[('Asha', False), ('ravi', True), ('Zoe', True)]" "many_users_are_sorted_with_signed_in_flag"
rig_assert_eq "$(gt_json 's["selected"]')" None "nobody is picked when there are several"
rig_assert_eq "$(greetd_count CREATE)" 0 "greetd is not asked until someone is picked"

# --- avatar_outside_accountsservice_icons_is_refused
rig_assert_eq "$(gt_json '[u["avatar"] for u in s["users"]]')" "[None, None, None]" "avatar_outside_accountsservice_icons_is_refused"

# --- the page is on the first output, the wallpaper on the other
rig_assert_eq "$(gt_json '(s["page_output"], s["wallpaper_outputs"])')" "('HEADLESS-1', ['HEADLESS-2'])" "page on the first output only"

# --- pick, then back
rig_assert_eq "$(gt_call '{"call":"greeter_select","args":{"uid":4242}}' | python3 -c 'import json, sys; print(json.load(sys.stdin)["err"] is not None)')" True "an unlisted person cannot be picked"
gt_call '{"call":"greeter_select","args":{"uid":1001}}' >/dev/null
rig_assert_eq "$(gt_json 's["selected"]')" 1001 "a picked person is selected"
rig_wait '[ "$(greetd_count CREATE)" = 1 ]' 10 || rig_assert_eq "no session" "session" "the pick asks greetd for a session"
rig_assert_eq "$(grep '^CREATE ' "$GREETD_LOG")" "CREATE asha" "the session is for the picked person"
gt_call '{"call":"greeter_back"}' >/dev/null
rig_assert_eq "$(gt_json 's["selected"]')" None "back returns to the list"
rig_wait '[ "$(greetd_count CANCEL)" = 1 ]' 10 || rig_assert_eq "no cancel" "cancel" "back cancels the half-open session"

# --- power_denied_names_other_signed_in_users
touch /etc/pikko-test/power-deny
gt_call '{"call":"greeter_power","args":{"action":"shut_down"}}' >/dev/null
rig_wait '[ "$(gt_json "bool(s[\"notice\"])")" = True ]' 10 || rig_assert_eq "no notice" "notice" "a refused shut down is explained"
NOTICE="$(gt_json 's["notice"]')"
rig_assert_eq "$NOTICE" "Other people are signed in (ravi, Zoe). Sign in as one of them to shut down." "power_denied_names_other_signed_in_users"
rm -f /etc/pikko-test/power-deny
gt_call '{"call":"greeter_power","args":{"action":"sleep"}}' >/dev/null
rig_wait '[ "$(gt_json "s[\"notice\"]")" = None ]' 10 || rig_assert_eq "$(gt_json 's["notice"]')" None "an allowed power action clears the notice"
rig_assert_eq "$(grep -c 'CALL Suspend' "$RIG_OUT/mock-logind.calls")" 1 "Suspend(false) reached logind"
rig_assert_eq "$(grep 'CALL Suspend' "$RIG_OUT/mock-logind.calls" | tail -1 | awk '{print $NF}')" false "non-interactive"
gt_stop

echo "GREETER TEST OK"
