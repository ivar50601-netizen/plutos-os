#!/usr/bin/env bash
# Session test: the safe desktop (Task 30, design 9.5.6), against the
# session-bus systemd mock, logind's mock and labwc with the shipped menus.
# - The units: pikko-shell.service gives up after 3 starts in 300 s and then
#   starts pikko-safe.service (OnFailure=); pikko-safe restarts itself on
#   failure, within a limit of its own that a user pressing Try again can
#   never reach, and starts nothing when it fails.
# - pikko-safe is native GTK: it never links WebKit.
# - The card shows the exact words (AT-SPI) and exactly three buttons: Try
#   again, Open Terminal, Log out ("Go back to the Ubuntu desktop" is for
#   converted machines, not SP1).
# - It never takes the keyboard by itself: typing in an app (Tab, Enter and
#   Space too) while it shows reaches the app and presses nothing.
# - Super (pikko-shellctl focus-ask-bar, with the shell down) gives it the
#   keyboard, Try again focused; Tab moves through the three buttons and
#   wraps, Shift+Tab goes back. Esc gives the keyboard back to the app, and
#   so does a second Super. A second copy of the card exits non-zero.
# - Super, then a click on the app: the app has the keyboard again, and
#   "\t\tx\n\ty\n" goes into it, logging nobody out.
# - Any other key (a letter) gives the keyboard back and cancels the Log
#   out question.
# - Log out asks a second time ("Log out now? Unsaved work in open apps may
#   be lost.", Cancel focused). Tab never leaves Cancel there, so
#   Super "\t\t\n\t\n" logs nobody out; Esc cancels and gives the keyboard
#   back; Super, Shift+Tab, Enter, Right, Enter (keyboard only, once the
#   confirm arms) records logind TerminateSession("3"), once.
# - When systemd can't start the terminal, the card says so in two plain
#   lines and starts nothing itself.
# - Open Terminal starts the first installed terminal of the fixed list on
#   the apps' socket as a transient service of its own: systemd (the mock)
#   starts it, never the card, so its forked child is never in the card's
#   unit; the card stays and gives the keyboard back.
# - Try again (Super, Enter, on a fresh card) records ResetFailedUnit
#   ("pikko-shell.service") and then StartUnit("pikko-shell.service",
#   "replace"), nothing else, and the card exits 0; the terminal and its
#   forked child keep running. It works with no agentd and opens no network
#   socket.
# - labwc's root menu (ruling P31): with no shell running, Log out ends the
#   session through logind at once (there is no question to ask); with the
#   shell running, it asks "Log out now?" and logs nobody out.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
trap 'rig_down; kill ${APP:-} 2>/dev/null || true; pkill -f "sleep 600.3" 2>/dev/null || true' EXIT

D="$PWD/desktop/session/data"
COPY="Plutos's desktop keeps stopping. Your apps and files are safe."
QUESTION="Log out now? Unsaved work in open apps may be lost."

# ------------------------------------------------------------- the units
key() { # FILE KEY: every value of KEY
  sed -n "s/^$2=//p" "$1"
}
S="$D/units/pikko-shell.service"
F="$D/units/pikko-safe.service"
rig_assert_eq "$(key "$S" StartLimitBurst)" 3 "the shell: 3 starts"
rig_assert_eq "$(key "$S" StartLimitIntervalSec)" 300 "the shell: in 300 s"
rig_assert_eq "$(key "$S" RestartMode)" direct "the shell: no card while systemd retries"
rig_assert_eq "$(key "$S" Restart)" on-failure "the shell restarts on failure"
rig_assert_eq "$(key "$S" RestartSec)" 1 "the shell waits 1 s before each restart"
rig_assert_eq "$(key "$S" OnFailure)" pikko-safe.service "the shell's failure starts the safe desktop"
[ -f "$F" ] || rig_assert_eq "missing" "$F" "the safe desktop's unit"
rig_assert_eq "$(key "$F" ExecStart)" /usr/libexec/pikko/pikko-safe "pikko-safe's fixed path"
rig_assert_eq "$(key "$F" EnvironmentFile)" "%t/pikko/trusted.env" "pikko-safe draws on the real socket (layer shell)"
rig_assert_eq "$(key "$F" PartOf)" graphical-session.target "pikko-safe ends with the session"
rig_assert_eq "$(key "$F" Restart)" on-failure "pikko-safe restarts on failure"
rig_assert_eq "$(key "$F" RestartSec)" 1 "pikko-safe waits 1 s before a restart"
rig_assert_eq "$(key "$F" OnFailure)" "" "pikko-safe's own failure starts nothing (the root menu remains)"
# pikko-safe's start limit: a crashing card stops after BURST starts, but a
# user can never reach it. Each card after a Try again needs 3 shell
# starts, with 2 RestartSec waits between them, plus the card's 600 ms
# arming: at least 2.6 s per card, so at most ceil(INTERVAL / 2.6) cards
# start in any window of INTERVAL seconds.
burst="$(key "$F" StartLimitBurst)"
interval="$(key "$F" StartLimitIntervalSec)"
[ -n "$burst" ] && [ -n "$interval" ] || rig_assert_eq "none" "a limit" "pikko-safe has a start limit of its own"
most=$(((interval * 10 + 25) / 26))
[ "$most" -lt "$burst" ] || rig_assert_eq "$most cards in ${interval}s vs burst $burst" "fewer than the burst" \
  "pressing Try again never reaches pikko-safe's start limit"
[ "$burst" -le 5 ] || rig_assert_eq "$burst" "<= 5" "a crashing card stops within a few starts"
# The root menu still offers Terminal and Log out (Task 14).
for item in '<item label="Terminal"><action name="Execute" command="/usr/bin/pikko-shellctl open-terminal" /></item>' \
  '<item label="Log out"><action name="Execute" command="/usr/bin/pikko-shellctl log-out" /></item>'; do
  grep -qF "$item" "$D/labwc/menu.xml" || rig_assert_eq "missing" "$item" "the root menu"
done

# ------------------------------------------------------------ the builds
shell_ui_ready
cargo build -q --manifest-path desktop/Cargo.toml -p pikko-shell --bin pikko-shellctl --bin pikko-safe
SHELLCTL="$PWD/desktop/target/debug/pikko-shellctl"
SAFE_BIN="$PWD/desktop/target/debug/pikko-safe"
cargo build -q --manifest-path desktop/Cargo.toml -p rig-probe --bin rig-click
CLICK="$PWD/desktop/target/debug/rig-click"
libs="$(readelf -d "$SAFE_BIN")"
grep -q 'libwebkitgtk' <<<"$libs" && rig_assert_eq "links WebKit" "no WebKit" "pikko-safe's libraries"
grep -q 'libgtk-4' <<<"$libs" || rig_assert_eq "no GTK" "GTK 4" "pikko-safe is a native GTK card"

LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
cp -R "$D/labwc/." "$LABWC_DIR/"
sed -i "s#command=\"/usr/bin/pikko-shellctl #command=\"$SHELLCTL #" "$LABWC_DIR/rc.xml" "$LABWC_DIR/menu.xml"
# labwc starts before the private system bus (logind's mock) exists, so
# its children (the root menu's pikko-shellctl) find that bus through a
# fixed path, linked to it once it runs.
printf '\nDBUS_SYSTEM_BUS_ADDRESS=unix:path=%s/system_bus\n' "$LABWC_DIR" >>"$LABWC_DIR/environment"
XDG_DATA_HOME="$(mktemp -d /tmp/pikko-data.XXXXXX)"
export XDG_DATA_HOME
mkdir -p "$XDG_DATA_HOME/applications"
# A stand-in terminal (the rig has none installed) that, like foot, forks a
# child of its own at once (sleep 600.36) and runs on (sleep 600.35).
STUB="$XDG_DATA_HOME/fork-stub"
cat >"$STUB" <<'STUB'
#!/bin/bash
sleep 600.36 &
exec sleep 600.35
STUB
chmod +x "$STUB"
cat >"$XDG_DATA_HOME/applications/foot.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Test terminal
Exec=$STUB %U
DESKTOP
export GIO_USE_VFS=local

rig_up --labwc-config "$LABWC_DIR"
rig_mock_systemd
# StartTransientUnit, as systemd does it for a service: the call is logged,
# then the unit's ExecStart runs (from the mock, never from the caller)
# with exactly the unit's Environment.
rig_mock_systemd_units
rig_mock_start_file "$PWD/desktop/docker/rig/logind_mock.py" org.freedesktop.login1
CALLS="$RIG_OUT/mock-logind.calls"
ln -s "$RIG_RUNTIME/system_bus" "$LABWC_DIR/system_bus"
mkdir -p "$RIG_RUNTIME/pikko"
echo "WAYLAND_DISPLAY=wayland-7" >"$RIG_RUNTIME/pikko/apps.env"
# No agentd: its socket isn't there (the card never needs it).
[ ! -e "$RIG_RUNTIME/pikko/agentd.sock" ] || rig_assert_eq "agentd" "none" "no assistant in this test"

# Every accessible in pikko-safe as "role:name", "*" after the focused one.
safe_tree() {
  python3 - <<'PY'
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi


def walk(n, depth):
    focused = n.get_state_set().contains(Atspi.StateType.FOCUSED)
    yield f"{n.get_role_name()}:{n.get_name() or ''}{'*' if focused else ''}"
    if depth < 32:
        for i in range(n.get_child_count()):
            c = n.get_child_at_index(i)
            if c is not None:
                yield from walk(c, depth + 1)


desk = Atspi.get_desktop(0)
for i in range(desk.get_child_count()):
    app = desk.get_child_at_index(i)
    if app is not None and app.get_name() == "pikko-safe":
        print("\n".join(walk(app, 0)))
PY
}
buttons() { safe_tree | sed -n 's/^push button:\(.*\)$/\1/p; s/^button:\(.*\)$/\1/p' | tr -d '*'; }
focused() { safe_tree | sed -n 's/^.*:\(.*\)\*$/\1/p'; }
focus_is() { # NAME WHAT
  rig_wait "[ \"\$(focused)\" = $(printf %q "$1") ]" 10 || rig_assert_eq "$(focused)" "$1" "$2"
}
safe_start() {
  rig_spawn "$SAFE_BIN"
  SAFE="$RIG_LAST_PID"
  rig_wait 'safe_tree | grep -qxF -- "label:$COPY"' 30 || {
    safe_tree >&2 || true
    rig_assert_eq "missing" "$COPY" "the card's words"
  }
  sleep 1 # its buttons arm
}
systemd_calls() { grep -cE 'ResetFailedUnit|StartUnit|StopUnit|RestartUnit' "$RIG_SYSTEMD_CALLS" || true; }
terminates() { grep -c 'CALL TerminateSession ' "$CALLS" || true; }
typed() { cat "$TYPED" 2>/dev/null || true; }
# The keyboard is back with the editor: CHAR, typed once after the
# compositor has had time to apply the card's letting go (a frame later).
# Never typed again: any key the card gets gives the keyboard back, so a
# retry would land in the editor even when Esc or Super did nothing.
keyboard_back() { # CHAR WHAT
  sleep 1
  rig_type "$1"
  rig_wait "[ \"\$(typed | tail -c 1)\" = $1 ]" 5 || rig_assert_eq "$(typed)" "…$1" "$2"
}
# Super: labwc's binding runs pikko-shellctl focus-ask-bar, which with the
# shell down gives the card the keyboard.
card_takes_keyboard() {
  rig_key super
  focus_is "Try again" "Super gives the card the keyboard"
}
asking() { safe_tree | grep -qxF -- "label:$QUESTION"; }
typed_ends_with() { # PYTHON-STRING
  python3 -c 'import sys; sys.exit(0 if open(sys.argv[1]).read().endswith(eval(sys.argv[2])) else 1)' "$TYPED" "$1"
}
# A point inside the editor's text area (testapp --record paints it
# #13579B), found on screen.
editor_point() {
  rig_shot editor
  python3 - "$RIG_OUT/editor.png" <<'PY'
import sys
from PIL import Image

im = Image.open(sys.argv[1]).convert("RGB")
w, h = im.size
pts = [(x, y) for x in range(0, w, 4) for y in range(0, h, 4) if im.getpixel((x, y)) == (0x13, 0x57, 0x9B)]
if len(pts) < 50:
    sys.exit(1)
xs, ys = [p[0] for p in pts], [p[1] for p in pts]
print((min(xs) + max(xs)) // 2, (min(ys) + max(ys)) // 2)
PY
}

# An app with unsaved work, focused, before the card shows.
TYPED="$RIG_RUNTIME/typed.txt"
python3 desktop/docker/rig/testapp.py --record "$TYPED" "Editor" >"$RIG_OUT/editor.log" 2>&1 &
APP=$!
sleep 3
rig_type "a"
rig_wait '[ "$(typed)" = a ]' 20 || rig_assert_eq "$(typed)" "a" "the editor has the keyboard"

# -------------------------------------------------------------- the card
safe_start
rig_assert_eq "$(buttons | tr '\n' '|')" "Try again|Open Terminal|Log out|" "exactly the three buttons, in order"
safe_tree | grep -qi 'ubuntu' && rig_assert_eq "offered" "hidden" "no Ubuntu desktop in SP1"
# It opens no network socket and needs no agentd.
rig_assert_eq "$(proc_tcp_sockets "$SAFE")" "" "pikko-safe opens no TCP socket"

# ------------------------------------------- typing goes on in the app
rig_type "bc"
rig_key Tab
rig_key Tab
rig_key Return
rig_key space
want="$(printf 'abc\t\t\n ')"
rig_wait '[ "$(typed)" = "$want" ]' 10 ||
  rig_assert_eq "$(typed | od -c | head -2)" "abc\\t\\t\\n " "typing while the card shows reaches the app"
sleep 1
rig_assert_eq "$(terminates)" 0 "typing presses nothing on the card (logind)"
rig_assert_eq "$(systemd_calls)" 0 "typing presses nothing on the card (systemd)"
kill -0 "$SAFE" 2>/dev/null || rig_assert_eq "gone" "shown" "the card is still there"

# ------------------------------ Super, then a click on the app, then typing
card_takes_keyboard
read -r ex ey < <(editor_point) || rig_assert_eq "none" "the editor" "the editor on screen"
"$CLICK" "$ex" "$ey"
sleep 1
rig_key Tab
rig_key Tab
rig_type "x"
rig_key Return
rig_key Tab
rig_type "y"
rig_key Return
clicked_and_typed() { typed_ends_with '"\t\tx\n\ty\n"'; }
rig_wait 'clicked_and_typed' 10 ||
  rig_assert_eq "$(typed | tail -c 12 | od -c | head -2)" "…\t\tx\n\ty\n" "after a click on the app, typing reaches the app"
sleep 1
asking && rig_assert_eq "asking" "not" "the click on the app left no question behind"
rig_assert_eq "$(terminates)" 0 "typing in the app after a click logs nobody out"
rig_assert_eq "$(systemd_calls)" 0 "and starts nothing"

# ---------------------------------------------------------- the keyboard
card_takes_keyboard
rig_key Tab
focus_is "Open Terminal" "Tab moves to Open Terminal"
rig_key Tab
focus_is "Log out" "Tab moves to Log out"
rig_key Tab
focus_is "Try again" "Tab wraps to Try again"
rig_key Escape
keyboard_back d "Esc gives the keyboard back to the app"
kill -0 "$SAFE" 2>/dev/null || rig_assert_eq "gone" "shown" "Esc keeps the card"
rig_assert_eq "$(systemd_calls)" 0 "Esc calls nothing (systemd)"
rig_assert_eq "$(terminates)" 0 "Esc calls nothing (logind)"
# Super again gives it back (a toggle).
card_takes_keyboard
rig_key super
keyboard_back h "a second Super gives the keyboard back"

# ------------------------- Super, then "\t\t\n\t\n": the question holds
card_takes_keyboard
rig_key Tab
rig_key Tab
rig_key Return
rig_key Tab
rig_key Return
sleep 1
rig_assert_eq "$(terminates)" 0 "Super, Tab, Tab, Enter, Tab, Enter logs nobody out"
asking && rig_assert_eq "asking" "cancelled" "Enter on Cancel cancelled the question"
rig_key Escape
keyboard_back i "Esc gives the keyboard back"

# ------------------------------ any other key resets the card
card_takes_keyboard
rig_key Tab
rig_key Tab
rig_key Return
rig_wait 'asking' 10 || rig_assert_eq "missing" "$QUESTION" "the question"
rig_type "z"
rig_wait '! asking' 10 || rig_assert_eq "asking" "cancelled" "a letter cancels the question"
keyboard_back j "a letter gives the keyboard back"
rig_assert_eq "$(terminates)" 0 "a letter logs nobody out"

# ---------------------------------------- Log out asks a second time
card_takes_keyboard
rig_key Tab
rig_key Tab
rig_key Return
rig_wait 'asking' 10 || { safe_tree >&2; rig_assert_eq "missing" "$QUESTION" "Log out asks a second time"; }
focus_is "Cancel" "the question has Cancel focused"
rig_assert_eq "$(buttons | tr '\n' '|')" "Cancel|Log out|" "the question's buttons"
sleep 1 # armed, and still Tab can't reach the confirm
rig_key Tab
sleep 0.5
focus_is "Cancel" "Tab never leaves Cancel in the question"
rig_key Return
rig_wait '! asking' 10 || rig_assert_eq "asking" "back" "Enter on Cancel cancels"
sleep 1
rig_assert_eq "$(terminates)" 0 "Tab, Tab, Enter never logs out"
# Esc on the question cancels it and gives the keyboard back.
rig_key Tab
rig_key Tab
rig_key Return
rig_wait 'asking' 10 || rig_assert_eq "missing" "$QUESTION" "asked again"
rig_key Escape
rig_wait '! asking' 10 || rig_assert_eq "asking" "cancelled" "Esc cancels the question"
keyboard_back e "Esc on the question gives the keyboard back"
rig_assert_eq "$(terminates)" 0 "Esc never logs out"

# ------------------------------------------- Log out, keyboard only
card_takes_keyboard
# A real keyboard's Shift+Tab is ISO_Left_Tab with Shift (wtype's own
# keymap would send plain Tab, which GTK doesn't bind with Shift).
rig_key shift+ISO_Left_Tab
focus_is "Log out" "Shift+Tab goes back (wrapping) to Log out"
rig_key Return
rig_wait 'asking' 10 || rig_assert_eq "missing" "$QUESTION" "the question"
focus_is "Cancel" "Cancel first"
sleep 1 # the confirm arms
rig_key Right
focus_is "Log out" "Right arrow to the question's Log out"
rig_key Return
rig_wait '[ "$(terminates)" = 1 ]' 10 || rig_assert_eq "$(terminates)" 1 "the confirmed Log out ends the session"
grep -q 'CALL TerminateSession /org/freedesktop/login1 3$' "$CALLS" ||
  rig_assert_eq "$(grep 'CALL TerminateSession' "$CALLS")" "TerminateSession 3" "this session, by \$XDG_SESSION_ID"
rig_assert_eq "$(systemd_calls)" 0 "Log out starts nothing"
keyboard_back g "the confirmed Log out gives the keyboard back"
rig_key Return
sleep 1
rig_assert_eq "$(terminates)" 1 "one Log out per confirm"

# ----------------------------------------------------- a second copy
# A second copy can't be the card: it exits non-zero (Restart=on-failure
# then tries again), and the card stays as it was.
rc=0
"$SAFE_BIN" >"$RIG_OUT/safe-second.log" 2>&1 || rc=$?
[ "$rc" != 0 ] || rig_assert_eq "$rc" "non-zero" "a second pikko-safe exits non-zero"
kill -0 "$SAFE" 2>/dev/null || rig_assert_eq "gone" "shown" "the first card stays"

# --------------------------------------------------------- Open Terminal
kill "$SAFE"
wait "$SAFE" 2>/dev/null || true
safe_start
# systemd refuses the terminal's unit: the card says so and starts nothing
# itself (a terminal in the card's own unit would die with it).
python3 - <<'PY'
import dbus

bus = dbus.SessionBus()
mock = dbus.Interface(bus.get_object("org.freedesktop.systemd1", "/org/freedesktop/systemd1"),
                      "org.freedesktop.DBus.Mock")
mock.AddMethod("org.freedesktop.systemd1.Manager", "StartTransientUnit", "ssa(sv)a(sa(sv))", "o",
               "raise dbus.exceptions.DBusException('refused', name='org.freedesktop.DBus.Error.AccessDenied')")
PY
card_takes_keyboard
rig_key Tab
rig_key Return
rig_wait "safe_tree | grep -qF -- \"label:Plutos couldn't open a terminal.\"" 10 ||
  { safe_tree >&2; rig_assert_eq "nothing said" "Plutos couldn't open a terminal." "a refused unit is said on the card"; }
sleep 1
pgrep -f 'sleep 600.35' >/dev/null && rig_assert_eq "started" "nothing" "the card starts no terminal itself"
rig_mock_systemd_units
card_takes_keyboard
rig_key Tab
focus_is "Open Terminal" "Tab to Open Terminal"
rig_key Return
rig_wait 'pgrep -f "sleep 600.35"' 15 || { cat "$RIG_SYSTEMD_CALLS" >&2 || true; rig_assert_eq "none" "a terminal" "Open Terminal"; }
rig_wait 'pgrep -f "sleep 600.36"' 5 || rig_assert_eq "none" "its child" "the terminal's own child"
TPID="$(pgrep -f 'sleep 600.35' | head -n 1)"
CPID="$(pgrep -f 'sleep 600.36' | head -n 1)"
tenv="$(tr '\0' '\n' <"/proc/$TPID/environ")"
grep -qxF 'WAYLAND_DISPLAY=wayland-7' <<<"$tenv" ||
  rig_assert_eq "$(grep '^WAYLAND_DISPLAY=' <<<"$tenv")" "WAYLAND_DISPLAY=wayland-7" "the terminal gets the apps' socket"
grep -qF "$(basename "$(rig_real_display)")" <<<"$tenv" && rig_assert_eq "the real socket" "the apps' one" "the terminal's environment"
grep -q 'StartTransientUnit "app-pikko-foot@[0-9a-f]\{8\}.service" "fail"' "$RIG_SYSTEMD_CALLS" ||
  { cat "$RIG_SYSTEMD_CALLS" >&2; rig_assert_eq "no unit" "app-pikko-foot@*.service" "the terminal runs as a unit of its own"; }
# systemd started it (in the unit's own cgroup from its first instruction),
# not the card: neither the terminal nor its child is the card's.
for p in "$TPID" "$CPID"; do
  ppid="$(awk '{print $4}' "/proc/$p/stat")"
  [ "$ppid" != "$SAFE" ] || rig_assert_eq "pikko-safe's child" "systemd's" "the terminal isn't started by the card"
done
kill -0 "$SAFE" 2>/dev/null || rig_assert_eq "gone" "shown" "the card stays after Open Terminal"
rig_assert_eq "$(systemd_calls)" 0 "Open Terminal starts no other unit"
keyboard_back f "Open Terminal gives the keyboard back"

# ------------------------------------------------------------- Try again
card_takes_keyboard
rig_key Return
rc=0
for _ in $(seq 1 100); do
  kill -0 "$SAFE" 2>/dev/null || break
  sleep 0.1
done
wait "$SAFE" || rc=$?
rig_assert_eq "$rc" 0 "Try again: the card exits 0"
rig_assert_eq "$(grep -cE 'ResetFailedUnit|StartUnit' "$RIG_SYSTEMD_CALLS")" 2 "exactly two calls"
first="$(grep -nE 'ResetFailedUnit|StartUnit' "$RIG_SYSTEMD_CALLS" | head -1)"
second="$(grep -nE 'ResetFailedUnit|StartUnit' "$RIG_SYSTEMD_CALLS" | tail -1)"
[[ "$first" == *'ResetFailedUnit "pikko-shell.service"' ]] ||
  rig_assert_eq "$first" 'ResetFailedUnit "pikko-shell.service"' "first, the failed state goes"
[[ "$second" == *'StartUnit "pikko-shell.service" "replace"' ]] ||
  rig_assert_eq "$second" 'StartUnit "pikko-shell.service" "replace"' "then the shell starts"
rig_assert_eq "$(terminates)" 1 "Try again logs nobody out"
kill -0 "$TPID" 2>/dev/null || rig_assert_eq "gone" "running" "the terminal outlives the card"
kill -0 "$CPID" 2>/dev/null || rig_assert_eq "gone" "running" "the terminal's forked child outlives the card"

# ---------------------------------------- the root menu, with no shell
rig_bus_has session "$SHELL_BUS_NAME" && rig_assert_eq "running" "stopped" "no shell yet"
sleep 1
rig_key super+F10 # W-F10: ShowMenu root-menu (labwc-test/rc.xml)
sleep 1
rig_key Down
rig_key Down
rig_key Return
rig_wait '[ "$(terminates)" = 2 ]' 10 || {
  tail -20 "$RIG_OUT/labwc.log" >&2
  rig_assert_eq "$(terminates)" 2 "no shell: the root menu's Log out ends the session"
}
grep 'CALL TerminateSession' "$CALLS" | tail -1 | grep -q ' 3$' ||
  rig_assert_eq "$(grep 'CALL TerminateSession' "$CALLS" | tail -1)" "… 3" "this session"

# ---------------------------------- the root menu, with the shell running
shell_build
shell_start
rig_key super+F10
sleep 1
rig_key Down
rig_key Down
rig_key Return
rig_wait '[[ "$(shell_json "sorted(x[\"kind\"] for x in s[\"surfaces\"] if x[\"visible\"])")" == *power_dialog* ]]' 20 ||
  rig_assert_eq "$(shell_json 's["surfaces"]')" "power_dialog" "the shell asks first"
sleep 2
rig_assert_eq "$(terminates)" 2 "the shell running: nobody is logged out without the answer"
rig_key Escape
echo "t_safe: OK"
