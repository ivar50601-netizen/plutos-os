#!/usr/bin/env bash
# Session test: the keys that lead to the ask box, in the shipped session
# where the conversation home replaces the dock (issue #406). Through
# labwc's shipped rc.xml (its copy names the binaries just built) and the
# real agentd (`--fake-system`).
# - A Super tap puts the keyboard in the home's "Ask Plutos" line, with
#   nothing open and with an app in front; what is typed goes there, not to
#   the app. A second tap, or Esc, gives the keyboard back to the app.
# - Super+D puts it on the home's first app (Files), and Super+Shift+D too
#   (the home replaced the desktop icons); Esc gives it back.
# - The menu bar's Ask Plutos (`shell_open ask_bar`) puts it in the line.
# - A window that opens while the home holds the keyboard gets it.
# - Up over an app, the line under the greeting says what is open (ADR-0066);
#   back under the windows, it doesn't.
# Read through the AT-SPI tree, as a screen reader would.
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
cargo build -q --manifest-path desktop/Cargo.toml -p pikko-shell --bin pikko-shellctl
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"
SHELLCTL="$PWD/desktop/target/debug/pikko-shellctl"
TESTAPP="$PWD/desktop/docker/rig/testapp.py"

LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
cp -R "$PWD/desktop/session/data/labwc/." "$LABWC_DIR/"
for b in 'Super_L:focus-ask-bar' 'W-d:focus-dock' 'W-S-d:focus-desktop'; do
  grep -q "key=\"${b%%:*}\".*command=\"/usr/bin/pikko-shellctl ${b#*:}\"" "$LABWC_DIR/rc.xml" ||
    rig_assert_eq "missing" "${b%%:*}" "the shipped rc.xml binds ${b#*:}"
done
sed -i "s#command=\"/usr/bin/pikko-shellctl #command=\"$SHELLCTL #" "$LABWC_DIR/rc.xml"
rig_up --labwc-config "$LABWC_DIR"
export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$XDG_CONFIG_HOME/glib-2.0/settings" "$XDG_DATA_HOME"

rig_spawn "$AGENTD_BIN" --fake-system >>"$RIG_OUT/agentd.log" 2>&1

# The shipped session: the home, the menu bar, no dock.
PIKKO_TEST_NO_HOME=0 PIKKO_TEST_NO_MENUBAR=0 shell_start
homes() { shell_json 'sorted(x["output"] for x in s["surfaces"] if x["kind"] == "home" and x["visible"])'; }
rig_wait '[ "$(homes)" = "['"'"'HEADLESS-1'"'"']" ]' 30 || {
  tail -30 "$RIG_OUT/shell.log" >&2
  rig_assert_eq "$(homes)" "['HEADLESS-1']" "one visible home on the main output"
}
rig_assert_eq "$(shell_json 'len([x for x in s["surfaces"] if x["kind"] == "dock"])')" 0 "no dock"

# The line where one types: "focused" or "not", a bar, and what is in it. "none|" without one.
composer() {
  python3 - <<'PY'
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def text_of(acc):
    try:
        t = acc.get_text_iface()
        return Atspi.Text.get_text(t, 0, Atspi.Text.get_character_count(t)) if t else ""
    except GLib.Error:
        return ""


def walk(acc, inside, depth=0):
    if depth > 64:
        return
    name = acc.get_name() or ""
    inside = inside or (acc.get_role_name() == "application" and "pikko" in name.lower())
    states = acc.get_state_set()
    if inside and name.startswith("Ask ") and states.contains(Atspi.StateType.EDITABLE):
        focused = states.contains(Atspi.StateType.FOCUSED)
        yield ("focused" if focused else "not") + "|" + text_of(acc)
    for i in range(acc.get_child_count()):
        child = acc.get_child_at_index(i)
        if child is not None:
            yield from walk(child, inside, depth + 1)


try:
    found = next(walk(Atspi.get_desktop(0), False), "none|")
except Exception as e:  # the tree changed meanwhile
    found = f"none|{e}"
print(found)
PY
}
# The AT-SPI node that has the keyboard inside pikko-shell, as "role:name", or "" when none does.
focused() {
  python3 - <<'PY'
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi


def find(acc, inside, depth=0):
    name = acc.get_name() or ""
    inside = inside or (acc.get_role_name() == "application" and "pikko" in name.lower())
    if inside and acc.get_state_set().contains(Atspi.StateType.FOCUSED):
        if acc.get_role_name() not in ("frame", "window", "document web", "scroll pane", "panel", "filler"):
            return f"{acc.get_role_name()}:{name}"
    if depth > 60:
        return None
    for i in range(acc.get_child_count()):
        c = acc.get_child_at_index(i)
        if c is not None:
            hit = find(c, inside, depth + 1)
            if hit:
                return hit
    return None


try:
    print(find(Atspi.get_desktop(0), False) or "")
except Exception:  # the tree changed meanwhile
    print("")
PY
}
fail() { # GOT WANT WHAT
  echo "composer: '$(composer)' focused: '$(focused)'" >&2
  tail -20 "$RIG_OUT/shell.log" >&2 || true
  rig_shot home-keys-failed || true
  rig_assert_eq "$1" "$2" "$3"
}
expect_line() { # WHAT: the line has the keyboard
  rig_wait '[[ "$(composer)" == focused\|* ]]' 10 || fail "$(composer)" "focused|…" "$1"
}
expect_line_let_go() { # WHAT
  rig_wait '[[ "$(composer)" == not\|* ]]' 10 || fail "$(composer)" "not|…" "$1"
}
expect_focus() { # PATTERN WHAT
  rig_wait "focused | grep -q -- $(printf %q "$1")" 10 || fail "$(focused)" "$1" "$2"
}
# What the app in front has been typed (its text, as it writes it).
typed() { cat "$1" 2>/dev/null || true; }
expect_typed() { # FILE TEXT WHAT
  rig_wait "[ \"\$(typed $1)\" = $(printf %q "$2") ]" 10 || fail "$(typed "$1")" "$2" "$3"
}

rig_wait '[ "$(composer)" != "none|" ]' 30 || fail "$(composer)" "the Ask Plutos line" "the home's line is there"

# ------------------------------------------------ nothing open: a Super tap
rig_key super
expect_line "Super, nothing open: the keyboard is in the Ask Plutos line"
rig_type "hi"
rig_wait '[ "$(composer)" = "focused|hi" ]' 10 || fail "$(composer)" "focused|hi" "what is typed goes in the line"
rig_key ctrl+a
rig_key BackSpace
rig_key super
expect_line_let_go "a second Super tap gives the keyboard back"

# ------------------------------------------------ an app in front
APP_TEXT="$RIG_RUNTIME/app-a.txt"
rig_spawn python3 "$TESTAPP" --record "$APP_TEXT" "Front app" >"$RIG_OUT/testapp-a.log" 2>&1
activated() { shell_json '[t["activated"] for t in s["toplevels"]]'; }
rig_wait '[ "$(activated)" = "[True]" ]' 20 || fail "$(activated)" "[True]" "the app is in front"
rig_type "a"
expect_typed "$APP_TEXT" "a" "the app has the keyboard to start with"

rig_key super
expect_line "Super, app in front: the keyboard is in the Ask Plutos line"
says_open() { rig_atspi_dump | grep -qF "TestApp is open."; }
rig_wait 'says_open' 10 || fail "not said" "TestApp is open." "up over the app, the home says what is open"
rig_type "q"
rig_wait '[ "$(composer)" = "focused|q" ]' 10 || fail "$(composer)" "focused|q" "typing goes in the line, over the app"
rig_assert_eq "$(typed "$APP_TEXT")" "a" "and not to the app"
rig_key Escape
expect_line_let_go "Esc gives the keyboard back"
rig_wait '! says_open' 10 || fail "still said" "Nothing is running." "back under the windows, it doesn't"
rig_type "b"
expect_typed "$APP_TEXT" "ab" "after Esc the app has the keyboard again"

rig_key super
expect_line "Super again"
rig_key super
expect_line_let_go "a second tap gives it back"
rig_type "c"
expect_typed "$APP_TEXT" "abc" "after a second tap the app has the keyboard again"

# ------------------------------------------------ Super+D and Super+Shift+D
rig_key super+d
expect_focus ':Files$' "Super+D puts the keyboard on the home's first app"
rig_key Escape
rig_wait '[ -z "$(focused)" ]' 10 || fail "$(focused)" "" "Esc gives Super+D's keyboard back"
rig_type "d"
expect_typed "$APP_TEXT" "abcd" "the app has it again"

rig_key super+shift+d
expect_focus ':Files$' "Super+Shift+D: the home replaced the desktop icons"
rig_key super+shift+d
rig_wait '[ -z "$(focused)" ]' 10 || fail "$(focused)" "" "a second Super+Shift+D gives it back"
rig_type "e"
expect_typed "$APP_TEXT" "abcde" "the app has it again"

# ------------------------------------------------ the menu bar's Ask Plutos
reply="$(shell_call_as menu_bar '{"id":6,"body":{"call":"shell_open","args":{"target":"ask_bar"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Ask Plutos is answered"
expect_line "the menu bar's Ask Plutos puts the keyboard in the line"
rig_key Escape
expect_line_let_go "Esc gives it back"

# ------------------------------------------------ a window that opens meanwhile
rig_key super
expect_line "Super before a window opens"
APP_TEXT2="$RIG_RUNTIME/app-b.txt"
rig_spawn python3 "$TESTAPP" --record "$APP_TEXT2" "Second app" >"$RIG_OUT/testapp-b.log" 2>&1
expect_line_let_go "a window that opens takes the keyboard back from the home"
rig_wait '[ "$(shell_json "[t[\"title\"] for t in s[\"toplevels\"] if t[\"activated\"]]")" = "['"'"'Second app'"'"']" ]' 20 ||
  fail "$(shell_json 's["toplevels"]')" "Second app activated" "the new window is in front"
rig_type "z"
expect_typed "$APP_TEXT2" "z" "and has the keyboard"

rig_log "t_home_keys: ok"
