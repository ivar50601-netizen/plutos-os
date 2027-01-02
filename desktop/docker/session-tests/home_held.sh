# shellcheck shell=bash
# What the session tests of the home held over the windows share (ADR-0066:
# a Super tap brings the home up over the windows with the keyboard in its
# "Ask Plutos" line). Sourced by t_home_chosen.sh, t_home_fullscreen.sh and
# t_home_other_screen.sh, after rig.sh and shell.sh.
#   home_held_up [OUTPUTS]   builds, starts labwc (with the shipped rc.xml,
#                            naming the binaries just built) on OUTPUTS
#                            screens, agentd and the shipped session's shell
#                            (the home and the menu bar, no dock); apps start
#                            through the systemd mock, as the shell starts
#                            them; a test's function home_held_before_shell,
#                            when there is one, runs just before the shell
#                            (apps in $RIG_RUNTIME/bin and
#                            $XDG_DATA_HOME/applications). Sets HOME_OUTPUT (the screen with the home),
#                            TESTAPP and SHELLCTL.
#   composer                 the Ask Plutos line: "focused|text", "not|text"
#                            or "none|" (read through AT-SPI)
#   front                    the titles of the activated windows, as a list
#   typed FILE               what an app started with --record FILE has
#   expect_line WHAT / expect_line_let_go WHAT / expect_typed FILE TEXT WHAT
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016

home_held_up() {
  local outputs="${1:-1}"
  SCHEMA_DIR="$(mktemp -d /tmp/pikko-schemas.XXXXXX)"
  glib-compile-schemas --strict --targetdir="$SCHEMA_DIR" "$PWD/desktop/session/data/schemas"
  export GSETTINGS_SCHEMA_DIR="$SCHEMA_DIR"
  export GSETTINGS_BACKEND=keyfile

  shell_build
  cargo build -q --manifest-path desktop/Cargo.toml -p pikko-shell --bin pikko-shellctl
  cargo build -q --manifest-path core/Cargo.toml -p agentd
  AGENTD_BIN="$PWD/core/target/debug/agentd"
  SHELLCTL="$PWD/desktop/target/debug/pikko-shellctl"
  # shellcheck disable=SC2034 # for the tests
  TESTAPP="$PWD/desktop/docker/rig/testapp.py"

  LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
  cp -R "$PWD/desktop/session/data/labwc/." "$LABWC_DIR/"
  sed -i "s#command=\"/usr/bin/pikko-shellctl #command=\"$SHELLCTL #" "$LABWC_DIR/rc.xml"
  rig_up --outputs "$outputs" --labwc-config "$LABWC_DIR"
  export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
  export XDG_DATA_HOME="$RIG_RUNTIME/data"
  mkdir -p "$XDG_CONFIG_HOME/glib-2.0/settings" "$XDG_DATA_HOME/applications" "$RIG_RUNTIME/bin"
  export PATH="$RIG_RUNTIME/bin:$PATH"

  rig_mock_systemd
  ln -s "$(rig_real_display)" "$RIG_RUNTIME/wayland-1" 2>/dev/null || true
  rig_mock_systemd_units
  gdbus call --session -d org.freedesktop.systemd1 -o /org/freedesktop/systemd1 \
    -m org.freedesktop.DBus.Mock.AddProperty org.freedesktop.systemd1.Manager Environment \
    "<['HOME=$HOME', 'PATH=$PATH', 'WAYLAND_DISPLAY=wayland-1', 'DBUS_SESSION_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS', 'XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR']>" >/dev/null
  rig_spawn "$AGENTD_BIN" --fake-system >>"$RIG_OUT/agentd.log" 2>&1
  # A test's own apps go in before the shell reads the installed ones.
  if declare -F home_held_before_shell >/dev/null; then
    home_held_before_shell
  fi

  PIKKO_TEST_NO_HOME=0 PIKKO_TEST_NO_MENUBAR=0 shell_start
  rig_wait '[[ "$(home_outputs)" == *HEADLESS* ]]' 30 || {
    tail -30 "$RIG_OUT/shell.log" >&2
    rig_assert_eq "$(home_outputs)" "one visible home" "the home is up"
  }
  # shellcheck disable=SC2034 # for the tests
  HOME_OUTPUT="$(home_outputs | grep -oE 'HEADLESS-[0-9]+' | head -1)"
  rig_assert_eq "$(shell_json 'len([x for x in s["surfaces"] if x["kind"] == "dock"])')" 0 "no dock"
  rig_wait '[ "$(composer)" != "none|" ]' 30 || fail "$(composer)" "the Ask Plutos line" "the home's line is there"
}

home_outputs() { shell_json 'sorted(x["output"] for x in s["surfaces"] if x["kind"] == "home" and x["visible"])'; }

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

front() { shell_json '[t["title"] for t in s["toplevels"] if t["activated"]]'; }

fail() { # GOT WANT WHAT
  echo "composer: '$(composer)' front: $(front)" >&2
  tail -20 "$RIG_OUT/shell.log" >&2 || true
  rig_shot home-held-failed || true
  rig_assert_eq "$1" "$2" "$3"
}
expect_line() { # WHAT: the line has the keyboard
  rig_wait '[[ "$(composer)" == focused\|* ]]' 10 || fail "$(composer)" "focused|…" "$1"
}
expect_line_let_go() { # WHAT
  rig_wait '[[ "$(composer)" == not\|* ]]' 10 || fail "$(composer)" "not|…" "$1"
}
typed() { cat "$1" 2>/dev/null || true; }
expect_typed() { # FILE TEXT WHAT
  rig_wait "[ \"\$(typed $1)\" = $(printf %q "$2") ]" 10 || fail "$(typed "$1")" "$2" "$3"
}
expect_front() { # TITLE WHAT
  rig_wait "[ \"\$(front)\" = $(printf %q "['$1']") ]" 20 || fail "$(front)" "['$1']" "$2"
}
