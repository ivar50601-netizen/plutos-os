#!/usr/bin/env bash
# Rig self-test: a gtk4-layer-shell WebKit view renders under headless labwc,
# takes typed text, runs one web process, shows up in AT-SPI, survives
# plugging and unplugging any output (HEADLESS-1 included), and the rig
# restarts cleanly in one script. Run it through the rig:
#   desktop/docker/rig-run.sh desktop/docker/rig/selftest.sh
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=rig.sh
. desktop/docker/rig/rig.sh

# RIG_PROBE_PROFILE=release measures an optimised probe (default: debug).
PROFILE="${RIG_PROBE_PROFILE:-debug}"
cargo build --manifest-path desktop/Cargo.toml -p rig-probe --profile "${PROFILE/debug/dev}"
PROBE="$PWD/desktop/target/$PROFILE/rig-probe"

trap rig_down EXIT
rig_up

# Real web and network processes only, not their bubblewrap launchers.
web_pids() { pgrep -f "^/usr/lib/[^ ]*/webkitgtk-6.0/$1" || true; }

rig_spawn "$PROBE" >"$RIG_OUT/probe.log" 2>&1
PROBE_PID="$RIG_LAST_PID"
if ! rig_wait 'grep -qx loaded "$RIG_OUT/probe.log"' 60; then
  cat "$RIG_OUT/probe.log" >&2
  rig_assert_eq "no load" "loaded" "probe page loads"
fi

rig_wait 'rig_shot shot && [ "$(rig_pixel shot 20 20)" = "#8FB0FF" ]' 15 || true
rig_shot shot
rig_assert_eq "$(rig_pixel shot 20 20)" "#8FB0FF" "the layer-shell web view draws the page"

rig_type hello
rig_wait 'grep -qx title=hello "$RIG_OUT/probe.log"' 10 || true
rig_assert_eq "$(grep -x title=hello "$RIG_OUT/probe.log" | tail -n 1)" "title=hello" "typed text reaches the page"

rig_assert_eq "$(web_pids WebKitWebProcess | wc -l)" "1" "one web process"

outputs() { rig_output_names | sort -V | paste -sd' '; }

rig_output_add || true
rig_assert_eq "$(outputs)" "HEADLESS-1 HEADLESS-2" "rig_output_add plugs in HEADLESS-2"

has_entry='rig_atspi_dump | python3 -c "import json, sys
def roles(n):
    yield n[\"role\"]
    for c in n.get(\"children\", []):
        yield from roles(c)
sys.exit(0 if \"entry\" in roles(json.load(sys.stdin)) else 1)"'
rig_wait "$has_entry" 20 || true
rig_atspi_dump >"$RIG_OUT/atspi.json" || true
rig_assert_eq "$(grep -o '"role": "entry"' "$RIG_OUT/atspi.json" | head -n 1)" '"role": "entry"' "AT-SPI shows the text entry"

# Measured now: unplugging HEADLESS-1 below takes the probe's surface away.
# shellcheck disable=SC2046 # one PID per word
PSS="PSS labwc=$(rig_mem "$RIG_LABWC_PID")kB probe=$(rig_mem "$PROBE_PID")kB\
 web=$(rig_mem $(web_pids WebKitWebProcess))kB net=$(rig_mem $(web_pids WebKitNetworkProcess))kB"

# Any output can be unplugged, including HEADLESS-1, and plugged back.
rig_output_remove HEADLESS-1 || true
rig_assert_eq "$(outputs)" "HEADLESS-2" "rig_output_remove HEADLESS-1 leaves only HEADLESS-2"
rig_output_add HEADLESS-1 || true
rig_assert_eq "$(outputs)" "HEADLESS-1 HEADLESS-2" "rig_output_add HEADLESS-1 plugs it back"
rig_shot_output h1 HEADLESS-1
rig_assert_eq "$(python3 -c 'import sys; from PIL import Image; print(Image.open(sys.argv[1]).size)' "$RIG_OUT/h1.png")" \
  "(1440, 900)" "the re-plugged HEADLESS-1 is 1440x900"
# The short W-F12 / W-F11 bindings unplug and replug HEADLESS-2.
rig_key super+F12
rig_wait '[ "$(outputs)" = HEADLESS-1 ]' 10 || true
rig_assert_eq "$(outputs)" "HEADLESS-1" "W-F12 unplugs HEADLESS-2"
rig_key super+F11
rig_wait '[ "$(outputs)" = "HEADLESS-1 HEADLESS-2" ]' 10 || true
rig_assert_eq "$(outputs)" "HEADLESS-1 HEADLESS-2" "W-F11 plugs HEADLESS-2 back"

# rig_down then rig_up starts clean: a fresh runtime, compositor and buses.
OLD_RUNTIME="$RIG_RUNTIME"
rig_mock_start logind
rig_down
rig_assert_eq "${RIG_SYSTEM_BUS:-}${DBUS_SYSTEM_BUS_ADDRESS:-}${RIG_LABWC_PID:-}${WAYLAND_DISPLAY:-}" "" \
  "rig_down forgets the rig's state"
rig_up
rig_assert_eq "$(outputs)" "HEADLESS-1" "the second rig_up has one output"
rig_mock_start logind || true
rig_assert_eq "$(rig_bus_has system org.freedesktop.login1 && echo up)" "up" "a mock starts after a restart"
rig_assert_eq "${DBUS_SYSTEM_BUS_ADDRESS#"unix:path=$OLD_RUNTIME"}" "$DBUS_SYSTEM_BUS_ADDRESS" \
  "the new system bus is not the old one"

# ---------------------------------------------------------------------------
# Shared scaffolding for the sign-in work (sub-project 3, Task 0).
# ---------------------------------------------------------------------------
rig_down
rig_up
rig_assert_eq "${PIKKO_NO_FIRST_RUN:-}" "1" "rig_env_defaults_to_no_first_run"
rig_assert_eq "${XDG_SESSION_ID:-}" "3" "rig_up exports the logind mock's session id"
rig_assert_eq "${XDG_STATE_HOME:-}" "$RIG_RUNTIME/state" "rig_up gives a fresh XDG_STATE_HOME"
rig_assert_eq "$([ -d "$XDG_STATE_HOME" ] && echo dir)" "dir" "XDG_STATE_HOME exists"

rig_mock_start_file "$RIG_DIR/logind_mock.py" org.freedesktop.login1
rig_mock_start_file "$RIG_DIR/accounts_mock.py" org.freedesktop.Accounts

LOGIND=org.freedesktop.login1
SESSION3=/org/freedesktop/login1/session/_3
bus_call() { # OBJECT METHOD [ARG…] on the private system bus, as the logind mock
  local dest="$1" obj="$2" method="$3"
  shift 3
  gdbus call --system -d "$dest" -o "$obj" -m "$method" "$@"
}
logind_call() { bus_call "$LOGIND" "$@"; }

# logind_self_path_does_not_exist: the rig session answers, `self` does not.
rig_assert_eq "$(logind_call $SESSION3 org.freedesktop.DBus.Properties.Get org.freedesktop.login1.Session Id)" \
  "(<'3'>,)" "the rig session is _3"
if logind_call /org/freedesktop/login1/session/self org.freedesktop.DBus.Properties.Get \
  org.freedesktop.login1.Session Id >/dev/null 2>&1; then
  rig_assert_eq "answered" "failed" "logind_self_path_does_not_exist"
fi
rig_assert_eq "$(logind_call /org/freedesktop/login1 org.freedesktop.login1.Manager.GetSession 3)" \
  "(objectpath '$SESSION3',)" "GetSession 3 is session/_3"
if logind_call /org/freedesktop/login1 org.freedesktop.login1.Manager.GetSession self >/dev/null 2>&1; then
  rig_assert_eq "answered" "failed" "GetSession of an unknown id fails"
fi
rig_assert_eq "$(logind_call /org/freedesktop/login1 org.freedesktop.login1.Manager.ListSessions)" \
  "([('3', uint32 1000, 'ubuntu', 'seat0', objectpath '$SESSION3')],)" "ListSessions lists the rig session"
rig_assert_eq "$(logind_call $SESSION3 org.freedesktop.DBus.Properties.Get org.freedesktop.login1.Session Class)" \
  "(<'user'>,)" "the rig session's class is user"
rig_assert_eq "$(logind_call /org/freedesktop/login1/user/_1000 org.freedesktop.DBus.Properties.Get org.freedesktop.login1.User Display)" \
  "(<('3', objectpath '$SESSION3')>,)" "the user's Display is the rig session"

# set_locked_hint_is_logged_with_its_path_and_changes_the_property
rig_assert_eq "$(logind_call $SESSION3 org.freedesktop.DBus.Properties.Get org.freedesktop.login1.Session LockedHint)" \
  "(<false>,)" "LockedHint starts false"
logind_call $SESSION3 org.freedesktop.login1.Session.SetLockedHint true >/dev/null
rig_assert_eq "$(logind_call $SESSION3 org.freedesktop.DBus.Properties.Get org.freedesktop.login1.Session LockedHint)" \
  "(<true>,)" "SetLockedHint true changes LockedHint"
rig_assert_eq "$(grep -c " CALL SetLockedHint $SESSION3 true\$" "$RIG_OUT/mock-logind.calls")" "1" \
  "SetLockedHint is logged with its object path"

# Manager calls are logged with the manager's path.
logind_call /org/freedesktop/login1 org.freedesktop.login1.Manager.ActivateSession 3 >/dev/null
rig_assert_eq "$(grep -c ' CALL ActivateSession /org/freedesktop/login1 3$' "$RIG_OUT/mock-logind.calls")" "1" \
  "ActivateSession is logged with its object path"

# inhibit_fd_close_is_logged
python3 - <<'PY'
import os
import sys
import time

import dbus

bus = dbus.SystemBus()
mgr = dbus.Interface(bus.get_object("org.freedesktop.login1", "/org/freedesktop/login1"),
                     "org.freedesktop.login1.Manager")
fd = mgr.Inhibit("sleep", "selftest", "holding", "delay").take()
held = len(mgr.ListInhibitors())
os.close(fd)
for _ in range(50):
    if not mgr.ListInhibitors():
        break
    time.sleep(0.1)
if held != 1 or mgr.ListInhibitors():
    sys.exit(f"inhibitor lifecycle wrong: held={held} after={len(mgr.ListInhibitors())}")
PY
rig_wait 'grep -q " InhibitorClosed sleep$" "$RIG_OUT/mock-logind.calls"' 10 || true
rig_assert_eq "$(grep -c ' InhibitorClosed sleep$' "$RIG_OUT/mock-logind.calls")" "1" "inhibit_fd_close_is_logged"

# accounts_lists_cached_users
ACCOUNTS=org.freedesktop.Accounts
rig_assert_eq "$(bus_call $ACCOUNTS /org/freedesktop/Accounts org.freedesktop.Accounts.ListCachedUsers)" \
  "(@ao [],)" "no cached users at start"
bus_call $ACCOUNTS /org/freedesktop/Accounts org.freedesktop.DBus.Mock.AddUser \
  1001 sam "Sam Example" /var/lib/AccountsService/icons/sam false false >/dev/null
rig_assert_eq "$(bus_call $ACCOUNTS /org/freedesktop/Accounts org.freedesktop.Accounts.ListCachedUsers)" \
  "([objectpath '/org/freedesktop/Accounts/User1001'],)" "accounts_lists_cached_users"
for prop in "UserName <'sam'>" "RealName <'Sam Example'>" "IconFile <'/var/lib/AccountsService/icons/sam'>" \
  "Locked <false>" "SystemAccount <false>" "Uid <uint64 1001>"; do
  rig_assert_eq "$(bus_call $ACCOUNTS /org/freedesktop/Accounts/User1001 org.freedesktop.DBus.Properties.Get \
    org.freedesktop.Accounts.User "${prop%% *}")" "(${prop#* },)" "Accounts user property ${prop%% *}"
done

# run_sh_reports_pass_fail_and_skip
RUN_SH=desktop/docker/session-tests/run.sh
TESTS_DIR="$(mktemp -d)"
printf '#!/usr/bin/env bash\nexit 0\n' >"$TESTS_DIR/t_good.sh"
printf '#!/usr/bin/env bash\necho boom\nexit 1\n' >"$TESTS_DIR/t_bad.sh"
printf '#!/usr/bin/env bash\necho "SKIP: no hotplug while locked"\nexit 0\n' >"$TESTS_DIR/t_skipped.sh"
OUT="$(PIKKO_SESSION_TESTS_DIR="$TESTS_DIR" bash "$RUN_SH" 2>&1)" && RC=0 || RC=$?
rig_assert_eq "$(grep -cE '^PASS good \([0-9]+ s\)$' <<<"$OUT")" "1" "run.sh prints PASS with the seconds"
rig_assert_eq "$(grep -cE '^FAIL bad \([0-9]+ s\)$' <<<"$OUT")" "1" "run.sh prints FAIL with the seconds"
rig_assert_eq "$(grep -cE '^SKIP skipped no hotplug while locked \([0-9]+ s\)$' <<<"$OUT")" "1" "run.sh prints SKIP with the reason and the seconds"
rig_assert_eq "$(tail -n 1 <<<"$OUT")" "FAILED: bad" "run.sh ends a failed run with the failed names"
rig_assert_eq "$([ "$RC" -ne 0 ] && echo nonzero)" "nonzero" "run.sh exits non-zero when a test fails"
rig_assert_eq "$(grep -c 'ALL SESSION TESTS PASSED' <<<"$OUT")" "0" "run.sh does not claim success after a failure"
OUT="$(PIKKO_SESSION_TESTS_DIR="$TESTS_DIR" bash "$RUN_SH" good skipped 2>&1)" && RC=0 || RC=$?
rig_assert_eq "$RC" "0" "run.sh NAME… runs only those tests, all pass or skip"
rig_assert_eq "$(tail -n 1 <<<"$OUT")" "ALL SESSION TESTS PASSED" "run.sh ends with ALL SESSION TESTS PASSED"
rig_assert_eq "$(grep -c bad <<<"$OUT")" "0" "run.sh NAME… leaves the others out"
OUT="$(PIKKO_SESSION_TESTS_DIR="$TESTS_DIR" bash "$RUN_SH" t_good 2>&1)"
rig_assert_eq "$(grep -cE '^PASS good \([0-9]+ s\)$' <<<"$OUT")" "1" "run.sh accepts t_NAME as well as NAME"
rig_assert_eq "$(PIKKO_SESSION_TESTS_DIR="$TESTS_DIR" bash "$RUN_SH" --list | sort | tr '\n' ' ')" "bad good skipped " "run.sh --list prints the names"
rm -rf "$TESTS_DIR"

# The PAM test service accepts exactly the passphrase the test wrote this run.
[ -d /etc/pikko-test ] && [ -w /etc/pikko-test ] || rig_assert_eq "missing" "writable" "/etc/pikko-test is writable by the test user"
PASSPHRASE="$(head -c 18 /dev/urandom | base64)"
printf '%s' "$PASSPHRASE" >/etc/pikko-test/passphrase
pam_try() { # TYPED_TEXT -> prints ok or denied
  python3 - "$1" <<'PY'
import ctypes
import ctypes.util
import sys

libpam = ctypes.CDLL(ctypes.util.find_library("pam"))
libc = ctypes.CDLL(ctypes.util.find_library("c"))
libc.calloc.restype = ctypes.c_void_p
libc.strdup.restype = ctypes.c_void_p


class Msg(ctypes.Structure):
    _fields_ = [("style", ctypes.c_int), ("msg", ctypes.c_char_p)]


class Resp(ctypes.Structure):
    _fields_ = [("resp", ctypes.c_void_p), ("code", ctypes.c_int)]


CONV = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_int, ctypes.POINTER(ctypes.POINTER(Msg)),
                        ctypes.POINTER(ctypes.POINTER(Resp)), ctypes.c_void_p)
secret = sys.argv[1].encode()


def conv(n, msgs, resp, _data):
    arr = libc.calloc(n, ctypes.sizeof(Resp))
    resp[0] = ctypes.cast(arr, ctypes.POINTER(Resp))
    for i in range(n):
        resp[0][i].resp = libc.strdup(secret)
    return 0


class Conv(ctypes.Structure):
    _fields_ = [("conv", CONV), ("data", ctypes.c_void_p)]


cb = CONV(conv)
c = Conv(cb, None)
handle = ctypes.c_void_p()
libpam.pam_start.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.POINTER(Conv), ctypes.POINTER(ctypes.c_void_p)]
assert libpam.pam_start(b"pikko-test", b"ubuntu", ctypes.byref(c), ctypes.byref(handle)) == 0
libpam.pam_authenticate.argtypes = [ctypes.c_void_p, ctypes.c_int]
rc = libpam.pam_authenticate(handle, 0)
if rc == 0:
    libpam.pam_acct_mgmt.argtypes = [ctypes.c_void_p, ctypes.c_int]
    rc = libpam.pam_acct_mgmt(handle, 0)
print("ok" if rc == 0 else "denied")
PY
}
rig_assert_eq "$(pam_try "$PASSPHRASE")" "ok" "pikko-test PAM accepts the passphrase"
rig_assert_eq "$(pam_try "${PASSPHRASE}x")" "denied" "pikko-test PAM refuses a wrong passphrase"
rig_assert_eq "$(pam_try "")" "denied" "pikko-test PAM refuses an empty passphrase"
: >/etc/pikko-test/passphrase
rig_assert_eq "$(pam_try "")" "denied" "pikko-test PAM refuses everything while the passphrase file is empty"
rm -f /etc/pikko-test/passphrase

# The workspace has the five new crates and builds them.
META="$(cargo metadata --manifest-path desktop/Cargo.toml --no-deps --format-version 1)"
for crate in lock-probe pikko-signin-core pikko-auth pikko-login pikko-polkit; do
  rig_assert_eq "$(grep -c "\"name\":\"$crate\"" <<<"$META")" "1" "workspace member $crate"
done
# pikko-shell embeds the UI (npm), which the rig image lacks; its own session tests build it from a prebuilt dist.
cargo build --manifest-path desktop/Cargo.toml --workspace --exclude pikko-shell

# rig_down forgets what rig_up exported.
rig_down
rig_assert_eq "${XDG_STATE_HOME:-}${XDG_SESSION_ID:-}${PIKKO_NO_FIRST_RUN:-}" "" "rig_down_unsets_xdg_state_home"

echo "$PSS"
echo "RIG SELFTEST OK"
