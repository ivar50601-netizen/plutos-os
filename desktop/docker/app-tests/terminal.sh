# shellcheck shell=bash
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# Helpers for app tests that drive pikko-terminal through its test hooks
# (org.pikkoos.TerminalTest1, built only with --features test-hooks). Source
# after rig.sh, from the repository root:
#   . desktop/docker/rig/rig.sh
#   . desktop/docker/app-tests/terminal.sh
#   trap rig_down EXIT
#   rig_up
#   term_build [release] && term_start [ARG…]
#
# term_build [release]   cargo build pikko-terminal and gtk-empty with test hooks
#                        (TERM_BIN, EMPTY_BIN are set)
# term_start [ARG…]      start pikko-terminal with ARG… (rig_down stops it);
#                        TERM_PID is set. PIKKO_TERMINAL_DATA is a copy of the source tree's
#                        data folder and XDG_CONFIG_HOME is $RIG_OUT/config.
# term_call METHOD [ARG…]  call a TerminalTest1 method that takes strings or no arguments
# term_state             State() JSON
# term_json EXPR         a Python expression over the state `s`, e.g. term_json 's["panes"]'
# term_feed PANE TEXT    Feed(): write TEXT (UTF-8) to that pane's pty
# term_link PANE COL ROW LinkAt(): the address a Ctrl+click on that cell would open
# term_search            Search() JSON
# term_row_of TEXT       the row number whose text is exactly TEXT, or nothing
# term_has_row REGEX     succeeds when a visible row of the focused pane matches REGEX
# term_ready             succeeds once the focused pane shows something (the prompt)

TERM_BUS_NAME=org.pikkoos.Terminal
TERM_BIN=""
EMPTY_BIN=""
TERM_PID=""

term_build() {
  local profile=() dir=debug
  if [ "${1:-}" = release ]; then
    profile=(--release)
    dir=release
  fi
  if ! cargo build -q --manifest-path desktop/Cargo.toml -p pikko-terminal --features test-hooks "${profile[@]}"; then
    echo "term_build: pikko-terminal did not build (see cargo's error above)" >&2
    return 1
  fi
  TERM_BIN="$PWD/desktop/target/$dir/pikko-terminal"
  # shellcheck disable=SC2034 # read by t_terminal_mem.sh
  EMPTY_BIN="$PWD/desktop/target/$dir/gtk-empty"
}

term_bus_up() {
  rig_bus_has session "$TERM_BUS_NAME" && term_state >/dev/null 2>&1
}

term_start() {
  # A copy: zsh writes its completion cache into ZDOTDIR, never into the source tree.
  rm -rf "$RIG_OUT/terminal-data"
  cp -R "$PWD/desktop/apps/data/terminal" "$RIG_OUT/terminal-data"
  export PIKKO_TERMINAL_DATA="$RIG_OUT/terminal-data"
  export XDG_CONFIG_HOME="$RIG_OUT/config"
  export LANG=C.UTF-8
  mkdir -p "$XDG_CONFIG_HOME"
  rig_spawn "$TERM_BIN" "$@" >"$RIG_OUT/terminal.log" 2>&1
  # shellcheck disable=SC2034 # for tests (rig_mem "$TERM_PID")
  TERM_PID="$RIG_LAST_PID"
  if ! rig_wait 'term_bus_up' 30; then
    rig_log "pikko-terminal did not start:"
    cat "$RIG_OUT/terminal.log" >&2
    return 1
  fi
}

term_call() {
  python3 - "$@" <<'PY'
import sys

import dbus

method, args = sys.argv[1], sys.argv[2:]
bus = dbus.SessionBus()
iface = dbus.Interface(
    bus.get_object("org.pikkoos.Terminal", "/org/pikkoos/TerminalTest1"),
    "org.pikkoos.TerminalTest1",
)
out = getattr(iface, method)(*args)
if out is not None:
    print(str(out))
PY
}

term_state() {
  term_call State
}

term_json() {
  term_state | python3 -c 'import json, sys; s = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"
}

term_feed() {
  python3 - "$1" "$2" <<'PY'
import sys

import dbus

pane, text = int(sys.argv[1]), sys.argv[2]
bus = dbus.SessionBus()
iface = dbus.Interface(
    bus.get_object("org.pikkoos.Terminal", "/org/pikkoos/TerminalTest1"),
    "org.pikkoos.TerminalTest1",
)
iface.Feed(dbus.UInt32(pane), dbus.ByteArray(text.encode("utf-8")))
PY
}

term_link() {
  python3 - "$1" "$2" "$3" <<'PY'
import sys

import dbus

pane, col, row = (int(a) for a in sys.argv[1:4])
bus = dbus.SessionBus()
iface = dbus.Interface(
    bus.get_object("org.pikkoos.Terminal", "/org/pikkoos/TerminalTest1"),
    "org.pikkoos.TerminalTest1",
)
print(str(iface.LinkAt(dbus.UInt32(pane), dbus.UInt32(col), dbus.UInt32(row))))
PY
}

term_search() {
  term_call Search
}

term_row_of() {
  term_state | python3 -c '
import json, sys
rows = json.load(sys.stdin)["rows"]
want = sys.argv[1]
for i, r in enumerate(rows):
    if r == want:
        print(i)
        break
' "$1"
}

term_has_row() {
  term_state | python3 -c '
import json, re, sys
rows = json.load(sys.stdin)["rows"]
sys.exit(0 if any(re.search(sys.argv[1], r) for r in rows) else 1)
' "$1"
}

term_ready() {
  term_has_row '[$#%] *$'
}
