#!/usr/bin/env bash
# Session test: the command bar (Task 21).
# - Super+Space (labwc's shipped rc.xml runs `/usr/bin/pikko-shellctl
#   toggle-command-bar`; the rig's copy names the binary just built) opens
#   the command bar on the overlay layer of the screen in use; typing
#   "Test" lists TestApp (read through AT-SPI, as a screen reader would);
#   Enter launches it from its .desktop entry as its own service: a new
#   toplevel appears and has the keyboard, and the bar closes (hidden, its
#   view kept).
# - Super+Space and Esc close it; Super+Space opens it again.
# - Only the command bar searches, and only its menus are followed
#   (surface_menu from the dock is refused). Results are opened only by the tokens
#   the host issued with its latest results; Open with names only an app
#   the host listed for that result. Lock runs the shell's lock (pikko-lock.service);
#   the calculator answers.
# - The view is kept a while after the first open, then freed: with
#   PIKKO_CMDBAR_KEEP_S=10 (test hooks only; 5 min otherwise), 15 s after
#   it closes has_view=false, and Super+Space loads it again.
# - Esc always closes it: with focus out of the field (Tab), and with its
#   web process stopped (SIGSTOP), with or without the Actions menu open (a
#   hung page never keeps the keyboard). With the page working, Esc with the
#   Actions menu open closes only the menu. Typed at once after opening, a
#   search still runs ("lock" lists Lock).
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

# pikko-shell's package builds pikko-shellctl too.
shell_build
SHELLCTL="$PWD/desktop/target/debug/pikko-shellctl"

# labwc's shipped bindings run `/usr/bin/pikko-shellctl <verb>`; the rig's
# copy names the binary just built. Everything else is the shipped file.
LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
cp -R "$PWD/desktop/session/data/labwc/." "$LABWC_DIR/"
grep -q '<keybind key="W-space"><action name="Execute" command="/usr/bin/pikko-shellctl toggle-command-bar" /></keybind>' "$LABWC_DIR/rc.xml" ||
  rig_assert_eq "missing" "W-space → toggle-command-bar" "the shipped binding"
sed -i "s#command=\"/usr/bin/pikko-shellctl #command=\"$SHELLCTL #" "$LABWC_DIR/rc.xml"
rig_up --labwc-config "$LABWC_DIR"
export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
export XDG_STATE_HOME="$RIG_RUNTIME/state"
mkdir -p "$XDG_CONFIG_HOME/glib-2.0/settings" "$XDG_DATA_HOME/applications" "$XDG_STATE_HOME"

# One installed app, from its own .desktop entry.
cat >"$XDG_DATA_HOME/applications/org.pikkoos.TestApp.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=TestApp
Exec=python3 $PWD/desktop/docker/rig/testapp.py Launched
EOF

# systemd's user manager: StartTransientUnit and the apps' environment (an
# apps' socket that isn't the shell's own).
rig_mock_systemd
ln -s "$(rig_real_display)" "$RIG_RUNTIME/wayland-1"
# An app's own service runs from the mock, as systemd starts it.
rig_mock_systemd_units
gdbus call --session -d org.freedesktop.systemd1 -o /org/freedesktop/systemd1 \
  -m org.freedesktop.DBus.Mock.AddProperty org.freedesktop.systemd1.Manager \
  Environment "<['HOME=$HOME', 'WAYLAND_DISPLAY=wayland-1']>" >/dev/null
# logind, for Lock (this session is the rig's session 3).
rig_mock_start_file "$PWD/desktop/docker/rig/logind_mock.py" org.freedesktop.login1
export XDG_SESSION_ID=3

# Test hooks only: the view is freed 10 s after the first open, not 5 min.
export PIKKO_CMDBAR_KEEP_S=10
shell_start

call() { shell_call_as "$1" "{\"id\":1,\"body\":$2}"; }
err_of() { json_get "$1" 'j["err"]'; }
bar() { shell_json '[(x["visible"], x["has_view"]) for x in s["surfaces"] if x["kind"] == "command_bar"]'; }
expect_bar() { # WANT TIMEOUT WHAT
  if ! rig_wait "[ \"\$(bar)\" = \"$1\" ]" "$2"; then
    shell_state >&2 || true
    tail -20 "$RIG_OUT/shell.log" >&2 || true
    rig_assert_eq "$(bar)" "$1" "$3"
  fi
}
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
# The token of the first result titled TITLE in a search_query reply.
token_of() { # REPLY TITLE
  json_get "$1" "[i[\"token\"] for g in j[\"ok\"][\"groups\"] for i in g[\"items\"] if i[\"title\"] == \"$2\"][0]"
}

# ------------------------------------------------- Super+Space, type, Enter
rig_assert_eq "$(bar)" "[]" "no command bar until it is opened"
rig_key super+space
expect_bar "[(True, True)]" 20 "Super+Space opens the command bar"
rig_assert_eq "$(shell_json '[x["output"] for x in s["surfaces"] if x["kind"] == "command_bar"]')" \
  "['HEADLESS-1']" "on the screen in use"
expect '^combo box:Search\|^entry:Search\|Search apps' 30 "the search field"
rig_type "Test"
expect 'TestApp' 20 "typing Test lists TestApp"
rig_shot cmdbar-test
rig_log "command bar screenshot: $RIG_OUT/cmdbar-test.png"
rig_key Return
rig_wait 'grep -q "StartTransientUnit \"app-pikko-org.pikkoos.TestApp@[0-9a-f]\{8\}.service\" \"fail\"" "$RIG_SYSTEMD_CALLS"' 10 ||
  { cat "$RIG_SYSTEMD_CALLS" >&2; rig_assert_eq "no unit" "app-pikko-org.pikkoos.TestApp@*.service" "Enter starts TestApp as its own service"; }
apps() { shell_json '[(t["app_id"], t["activated"]) for t in s["toplevels"]]'; }
rig_wait '[ "$(apps)" = "[('"'"'org.pikkoos.TestApp'"'"', True)]" ]' 20 ||
  rig_assert_eq "$(apps)" "[('org.pikkoos.TestApp', True)]" "a new TestApp window, with the keyboard"
expect_bar "[(False, True)]" 10 "the bar closes after opening (its view kept)"
APP_PID="$(pgrep -f 'testapp.py Launched' | head -1)"
rig_assert_eq "$(tr '\0' '\n' <"/proc/$APP_PID/environ" | grep '^WAYLAND_DISPLAY=')" \
  "WAYLAND_DISPLAY=wayland-1" "the app has the apps' socket, not the shell's"
rig_wait '[ -s "$XDG_STATE_HOME/pikko/launch-counts.json" ]' 5 ||
  rig_assert_eq "missing" "launch-counts.json" "the launch is counted"
rig_assert_eq "$(json_get "$(cat "$XDG_STATE_HOME/pikko/launch-counts.json")" 'j["org.pikkoos.TestApp.desktop"]')" 1 \
  "one launch of TestApp counted"

# Super+Space opens and closes it; Esc closes it.
rig_key super+space
expect_bar "[(True, True)]" 10 "Super+Space opens it again"
rig_key super+space
expect_bar "[(False, True)]" 10 "Super+Space closes it"
rig_key super+space
expect_bar "[(True, True)]" 10 "and opens it"
rig_key Escape
expect_bar "[(False, True)]" 10 "Esc closes it"

# ------------------------------------------------------ the host's tokens
rig_assert_eq "$(err_of "$(call dock '{"call":"search_query","args":{"text":"Test","mode":"all"}}')")" \
  "not allowed: search" "only the command bar searches"
# Only the command bar's menus are followed (Esc reaches the page while one
# is open); another surface saying it has one is refused.
rig_assert_eq "$(err_of "$(call dock '{"call":"surface_menu","args":{"open":true}}')")" \
  "Only the command bar tells the shell about its menus." "surface_menu from the dock"
rig_assert_eq "$(err_of "$(call command_bar '{"call":"surface_menu","args":{"open":false}}')")" None \
  "surface_menu from the command bar"
rig_assert_eq "$(err_of "$(call command_bar '{"call":"search_open","args":{"token":"nope"}}')")" \
  "Those results are out of date. Search again." "an unknown token opens nothing"
first="$(call command_bar '{"call":"search_query","args":{"text":"Test","mode":"all"}}')"
rig_assert_eq "$(err_of "$first")" None "a search"
app_token="$(token_of "$first" TestApp)"
reply="$(call command_bar "{\"call\":\"search_action\",\"args\":{\"token\":\"$app_token\",\"action\":{\"kind\":\"open_with\",\"desktop_id\":\"org.pikkoos.TestApp.desktop\"}}}")"
rig_assert_eq "$(err_of "$reply")" "That can't be done with this result." "Open with only for an app the host listed"
reply="$(call command_bar "{\"call\":\"search_action\",\"args\":{\"token\":\"$app_token\",\"action\":{\"kind\":\"copy_path\"}}}")"
rig_assert_eq "$(err_of "$reply")" "That can't be done with this result." "an app has no path to copy"
lock="$(call command_bar '{"call":"search_query","args":{"text":"lock","mode":"all"}}')"
reply="$(call command_bar "{\"call\":\"search_open\",\"args\":{\"token\":\"$app_token\"}}")"
rig_assert_eq "$(err_of "$reply")" "Those results are out of date. Search again." "new results: the old tokens stop working"
rig_assert_eq "$(grep -c 'StartTransientUnit' "$RIG_SYSTEMD_CALLS")" 1 "nothing else was started"
reply="$(call command_bar "{\"call\":\"search_open\",\"args\":{\"token\":\"$(token_of "$lock" Lock)\"}}")"
rig_assert_eq "$(err_of "$reply")" None "Lock"
# Lock goes through the shell's lock manager (design 9.1.5): LockedHint on
# this session first, then systemd starts pikko-lock.service (mocked here:
# nothing covers the screen, so the keys below still work).
rig_wait 'grep -q "StartUnit \"pikko-lock.service\" \"replace\"" "$RIG_SYSTEMD_CALLS"' 15 ||
  rig_assert_eq "$(grep StartUnit "$RIG_SYSTEMD_CALLS" || true)" 'StartUnit "pikko-lock.service" "replace"' \
    "the command bar's Lock starts the lock screen"
grep -q "CALL SetLockedHint /org/freedesktop/login1/session/_3 true$" "$RIG_OUT/mock-logind.calls" ||
  rig_assert_eq "$(cat "$RIG_OUT/mock-logind.calls")" "CALL SetLockedHint …/session/_3 true" "LockedHint on this session"
# The shell never clears the hint; pikko-lock does after a real unlock (as here).
grep -q "CALL SetLockedHint /org/freedesktop/login1/session/_3 false$" "$RIG_OUT/mock-logind.calls" &&
  rig_assert_eq "set false" "left alone" "the shell never sets LockedHint false"
gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1/session/_3 \
  -m org.freedesktop.login1.Session.SetLockedHint false >/dev/null
answer="$(call command_bar '{"call":"search_query","args":{"text":"15% of 2400","mode":"all"}}')"
rig_assert_eq "$(json_get "$answer" '[(g["kind"], g["items"][0]["title"]) for g in j["ok"]["groups"]][0]')" \
  "('calculator', '360')" "the calculator answers"

# ------------------------------------------------- the view is freed later
expect_bar "[(False, False)]" 16 "PIKKO_CMDBAR_KEEP_S + 5 s after it closed, has_view=false"
rig_key super+space
expect_bar "[(True, True)]" 20 "Super+Space loads it again"
rig_key super+space
expect_bar "[(False, True)]" 5 "closed at once: its view is kept"
expect_bar "[(False, False)]" 16 "and freed again later"
kill -0 "$SHELL_PID" || rig_assert_eq "exited" "running" "the shell"

# --------------------------------------------------- Esc always closes it
visible() { shell_json '[x["visible"] for x in s["surfaces"] if x["kind"] == "command_bar"]'; }
expect_visible() { # WANT TIMEOUT WHAT
  if ! rig_wait "[ \"\$(visible)\" = \"$1\" ]" "$2"; then
    shell_state >&2 || true
    tail -20 "$RIG_OUT/shell.log" >&2 || true
    rig_assert_eq "$(visible)" "$1" "$3"
  fi
}
open_with_results() { # WHAT
  rig_key super+space
  expect_visible "[True]" 20 "$1: Super+Space opens it"
  rig_type "Test"
  expect 'TestApp' 20 "$1: typing Test lists TestApp"
}
web_pids() { shell_json '" ".join(str(p) for p in s["web_process_pids"])'; }

open_with_results "Tab"
rig_key Tab
rig_key Escape
expect_visible "[False]" 5 "Tab, then Esc closes the bar"

open_with_results "the Actions menu"
rig_key ctrl+k
expect '^menu item:Open' 10 "Ctrl+K opens the Actions menu"
# This session shows no dock, so the menu doesn't offer to pin to one (#425).
rig_assert_eq "$(has '^menu item:Pin to dock' && echo offered || echo "not offered")" "not offered" \
  "no Pin to dock without a dock"
rig_key Escape
sleep 1
rig_assert_eq "$(visible)" "[True]" "Esc with the Actions menu open closes only the menu"
rig_key Escape
expect_visible "[False]" 5 "a second Esc closes the bar"

# Typed at once after it opens: the search for it still runs.
rig_key super+space
rig_type "lock"
expect 'Lock the screen' 20 "typing at once after opening still searches"
rig_key Escape
expect_visible "[False]" 5 "Esc closes it"

# The page stops answering: Esc still closes the bar and frees the keyboard.
open_with_results "a stuck page"
PIDS="$(web_pids)"
# shellcheck disable=SC2086 # one or more pids
kill -STOP $PIDS
rig_key Escape
ok=0
rig_wait '[ "$(visible)" = "[False]" ]' 3 && ok=1
# shellcheck disable=SC2086
kill -CONT $PIDS
[ "$ok" = 1 ] || rig_assert_eq "$(visible)" "[False]" "with the page stuck, Esc closes the bar"

# Stuck with its Actions menu open: the host gives the page a moment to
# close the menu, then closes the bar itself.
open_with_results "a stuck page with its menu open"
rig_key ctrl+k
expect '^menu item:Open' 10 "Ctrl+K opens the Actions menu"
PIDS="$(web_pids)"
# shellcheck disable=SC2086
kill -STOP $PIDS
rig_key Escape
ok=0
rig_wait '[ "$(visible)" = "[False]" ]' 3 && ok=1
# shellcheck disable=SC2086
kill -CONT $PIDS
[ "$ok" = 1 ] || rig_assert_eq "$(visible)" "[False]" "with the page stuck and its menu open, Esc still closes the bar"
kill -0 "$SHELL_PID" || rig_assert_eq "exited" "running" "the shell"
