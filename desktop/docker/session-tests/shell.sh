# shellcheck shell=bash
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# Helpers for session tests that drive pikko-shell through its test hooks
# (org.pikkoos.ShellTest1, built only with --features test-hooks). Source
# after rig.sh, from the repository root:
#   . desktop/docker/rig/rig.sh
#   . desktop/docker/session-tests/shell.sh
#   trap rig_down EXIT
#   rig_up
#   shell_build && shell_start
#
# shell_ui_ready               check the prebuilt UI (below) and set PIKKO_UI_DIST
# shell_build                  cargo build pikko-shell with test hooks. The rig
#                              has no npm, so the UI comes prebuilt from
#                              desktop/ui/dist (PIKKO_UI_DIST): build it first
#                              with `desktop/docker/ui-run.sh npm run build:test`
#                              (with the test page; a plain build has none).
# shell_start                  start it (no wallpaper unless PIKKO_TEST_NO_WALLPAPER=0, no
#                              menu bar unless PIKKO_TEST_NO_MENUBAR=0, no dock unless
#                              PIKKO_TEST_NO_DOCK=0, no conversation home unless
#                              PIKKO_TEST_NO_HOME=0 (it replaces the dock: the dock only
#                              shows with PIKKO_TEST_NO_HOME=1), the screens' layout left alone
#                              unless PIKKO_TEST_NO_DISPLAYS=0) (rig_down stops it);
#                              SHELL_PID is set
# shell_test METHOD [ARG…]     call a ShellTest1 method; prints its string reply
# shell_state                  State() JSON
# shell_json EXPR              a Python expression over the state `s`, e.g.
#                              shell_json 'len(s["surfaces"])'
# shell_call_as SURFACE JSON   CallAs(); prints the Reply JSON
# atspi_press NAME             press the pikko-shell button named exactly NAME through AT-SPI
#                              (as a screen reader would; a keyboard-style press, no pointer)
# json_get JSON EXPR           a Python expression over parsed JSON `j`
# proc_tcp_sockets PID…        TCP sockets (local remote state) those processes
#                              own, from /proc (what `ss -tnp` shows; the rig
#                              has no iproute2)

SHELL_BUS_NAME=org.pikkoos.Shell
SHELL_BIN=""
SHELL_PID=""

# The rig has no npm: the shell embeds the prebuilt desktop/ui/dist, which
# must be current. Sets PIKKO_UI_DIST.
shell_ui_ready() {
  if ! command -v npm >/dev/null 2>&1; then
    export PIKKO_UI_DIST="${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}"
    local stamp="$PIKKO_UI_DIST/inputs.sha256" want
    if [ ! -f "$stamp" ]; then
      echo "shell_build: no UI build at $PIKKO_UI_DIST; run desktop/docker/ui-run.sh npm run build:test" >&2
      return 1
    fi
    # The inputs' content, hashed the way build.mjs does (every app's own ui
    # folder, desktop/apps/*/ui, and the list of apps in their own folders).
    want="$(cd desktop/ui && find src packages ../apps/*/ui ../apps/apps.gen.json build.mjs package-lock.json tsconfig.json -type f |
      LC_ALL=C sort | xargs sha256sum | sha256sum | cut -d' ' -f1)"
    if [ "$(cat "$stamp")" != "$want" ]; then
      echo "shell_build: the UI build at $PIKKO_UI_DIST is stale; run desktop/docker/ui-run.sh npm run build:test" >&2
      return 1
    fi
    # The rig's shell has test hooks, which open the test page.
    if [ ! -f "$PIKKO_UI_DIST/testpage/index.html" ]; then
      echo "shell_build: the UI build at $PIKKO_UI_DIST has no test page; run desktop/docker/ui-run.sh npm run build:test" >&2
      return 1
    fi
  fi
}

shell_build() {
  shell_ui_ready || return 1
  if ! cargo build -q --manifest-path desktop/Cargo.toml -p pikko-shell --features test-hooks; then
    echo "shell_build: pikko-shell did not build (see cargo's error above)" >&2
    return 1
  fi
  SHELL_BIN="$PWD/desktop/target/debug/pikko-shell"
}

# Up once the test hooks answer (the name is owned a moment before).
shell_bus_up() {
  rig_bus_has session "$SHELL_BUS_NAME" && shell_test State >/dev/null 2>&1
}

shell_start() {
  # Wallpapers, menu bars, the dock and the screens' layout (profiles and
  # the first-plug card) are off unless a test asks (PIKKO_TEST_NO_WALLPAPER=0,
  # PIKKO_TEST_NO_MENUBAR=0, PIKKO_TEST_NO_DOCK=0, PIKKO_TEST_NO_DISPLAYS=0):
  # other tests count surfaces and plug screens in. Test hooks only.
  # The disk the shell watches is a roomy 100 GiB with half free unless a test
  # sets PIKKO_TOTAL_BYTES/PIKKO_FREE_BYTES (empty = the real disk): the rig
  # sees the host's /, and a full host would put the low-disk notice (a
  # banner with Free up space) into every test.
  PIKKO_TOTAL_BYTES="${PIKKO_TOTAL_BYTES-107374182400}" \
    PIKKO_FREE_BYTES="${PIKKO_FREE_BYTES-53687091200}" \
    PIKKO_TEST_NO_WALLPAPER="${PIKKO_TEST_NO_WALLPAPER-1}" \
    PIKKO_TEST_NO_MENUBAR="${PIKKO_TEST_NO_MENUBAR-1}" \
    PIKKO_TEST_NO_DOCK="${PIKKO_TEST_NO_DOCK-1}" \
    PIKKO_TEST_NO_HOME="${PIKKO_TEST_NO_HOME-1}" \
    PIKKO_TEST_NO_DISPLAYS="${PIKKO_TEST_NO_DISPLAYS-1}" \
    rig_spawn "$SHELL_BIN" >"$RIG_OUT/shell.log" 2>&1
  # shellcheck disable=SC2034 # for tests (rig_mem "$SHELL_PID")
  SHELL_PID="$RIG_LAST_PID"
  if ! rig_wait 'shell_bus_up' 30; then
    rig_log "pikko-shell did not start:"
    cat "$RIG_OUT/shell.log" >&2
    return 1
  fi
}

shell_test() {
  python3 - "$SHELL_BUS_NAME" "$@" <<'PY'
import sys

import dbus

name, method, args = sys.argv[1], sys.argv[2], sys.argv[3:]
bus = dbus.SessionBus()
iface = dbus.Interface(bus.get_object(name, "/org/pikkoos/ShellTest1"), "org.pikkoos.ShellTest1")
out = getattr(iface, method)(*args)
if out is not None:
    print(str(out))
PY
}

shell_state() {
  shell_test State
}

shell_json() {
  shell_state | python3 -c 'import json, sys; s = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"
}

json_get() {
  python3 -c 'import json, sys; j = json.loads(sys.argv[1]); print(eval(sys.argv[2]))' "$1" "$2"
}

shell_call_as() {
  shell_test CallAs "$1" "$2"
}

atspi_press() {
  python3 - "$1" <<'PY'
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

want = sys.argv[1]


def find(acc, inside):
    name = acc.get_name() or ""
    inside = inside or (acc.get_role_name() == "application" and "pikko" in name.lower())
    if inside and acc.get_role_name() in ("button", "push button") and name == want:
        return acc
    for i in range(acc.get_child_count()):
        c = acc.get_child_at_index(i)
        if c is not None:
            hit = find(c, inside)
            if hit is not None:
                return hit
    return None


hit = find(Atspi.get_desktop(0), False)
if hit is None:
    sys.exit(f"no button {want!r}")
hit.get_action_iface().do_action(0)
PY
}

proc_tcp_sockets() {
  python3 - "$@" <<'PY'
import os
import sys

inodes = set()
for pid in sys.argv[1:]:
    try:
        for fd in os.listdir(f"/proc/{pid}/fd"):
            try:
                link = os.readlink(f"/proc/{pid}/fd/{fd}")
            except OSError:
                continue
            if link.startswith("socket:["):
                inodes.add(link[8:-1])
    except OSError:
        pass
for table in ("/proc/net/tcp", "/proc/net/tcp6"):
    try:
        lines = open(table).read().splitlines()[1:]
    except OSError:
        continue
    for line in lines:
        f = line.split()
        if f[9] in inodes:
            print(f[1], f[2], f[3])
PY
}

