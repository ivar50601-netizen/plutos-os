# shellcheck shell=bash
# shellcheck source-path=SCRIPTDIR
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# Helpers for app tests that drive pikko-app through its test hooks
# (org.pikkoos.AppTest1, built only with --features test-hooks). Source after
# rig.sh and session-tests/shell.sh (for shell_ui_ready), from the repository
# root:
#   . desktop/docker/rig/rig.sh
#   . desktop/docker/session-tests/shell.sh
#   . desktop/docker/app-tests/apphost.sh
#   trap rig_down EXIT
#   rig_up
#   app_build && app_start calculator
#
# app_build              check the prebuilt UI (the test app included), then cargo
#                        build pikko-app with test hooks (APP_BIN is set). The rig
#                        has no npm: build the UI first with
#                        `desktop/docker/ui-run.sh npm run build:test`.
# app_start APP [ARG…]   start `pikko-app APP ARG…` with the test app page in
#                        place of the app's own (PIKKO_APP_TEST_PAGE=testapp);
#                        rig_down stops it; APP_PID and APP_BUS are set.
#                        APP_PAGE="" app_start APP runs the app's own page (a
#                        test of the app itself; the test page needs no UI of
#                        the app, the app's own page does)
# app_call METHOD [ARG…] call an AppTest1 method that takes strings or none
# app_state              State() JSON
# app_json EXPR          a Python expression over the state `s`, e.g.
#                        app_json 'len(s["windows"])'
# app_call_as APP JSON   CallAs(): prints the Reply JSON
# app_action NAME PARAM  activate the app's GAction (what `gapplication action` does)
# app_title              the first window's title
# app_procs APP          how many `pikko-app APP` processes run

# The apps in their own folders: apps_gen_bus.
# shellcheck source=../../apps/apps.gen.sh
. "$(dirname "${BASH_SOURCE[0]}")/../../apps/apps.gen.sh"

APP_BIN=""
APP_PID=""
APP_BUS=""

app_build() {
  shell_ui_ready || return 1
  if [ ! -f "$PIKKO_UI_DIST/apps/testapp/index.html" ]; then
    echo "app_build: the UI build at $PIKKO_UI_DIST has no test app; run desktop/docker/ui-run.sh npm run build:test" >&2
    return 1
  fi
  if ! cargo build -q --manifest-path desktop/Cargo.toml -p pikko-app-host --features test-hooks; then
    echo "app_build: pikko-app-host did not build (see cargo's error above)" >&2
    return 1
  fi
  APP_BIN="$PWD/desktop/target/debug/pikko-app"
}

app_bus_up() {
  rig_bus_has session "$APP_BUS" && app_state >/dev/null 2>&1
}

app_start() {
  local app="$1"
  shift
  case "$app" in
    calculator) APP_BUS=org.pikkoos.Calculator ;;
    calendar) APP_BUS=org.pikkoos.Calendar ;;
    contacts) APP_BUS=org.pikkoos.Contacts ;;
    notes) APP_BUS=org.pikkoos.Notes ;;
    files) APP_BUS=org.pikkoos.Files ;;
    viewer) APP_BUS=org.pikkoos.Viewer ;;
    editor) APP_BUS=org.pikkoos.Editor ;;
    office) APP_BUS=org.pikkoos.Office ;;
    video) APP_BUS=org.pikkoos.Video ;;
    *)
      # An app in its own folder (desktop/apps/<dir>/app.toml).
      APP_BUS="$(apps_gen_bus "$app")" || { echo "app_start: no app $app" >&2; return 1; }
      ;;
  esac
  PIKKO_APP_TEST_PAGE="${APP_PAGE-testapp}" rig_spawn "$APP_BIN" "$app" "$@" >"$RIG_OUT/app-$app.log" 2>&1
  # shellcheck disable=SC2034 # for tests (rig_mem "$APP_PID")
  APP_PID="$RIG_LAST_PID"
  if ! rig_wait 'app_bus_up' 30; then
    rig_log "pikko-app $app did not start:"
    cat "$RIG_OUT/app-$app.log" >&2
    return 1
  fi
}

app_call() {
  python3 - "$APP_BUS" "$@" <<'PY'
import sys

import dbus

name, method, args = sys.argv[1], sys.argv[2], sys.argv[3:]
bus = dbus.SessionBus()
iface = dbus.Interface(bus.get_object(name, "/org/pikkoos/AppTest1"), "org.pikkoos.AppTest1")
out = getattr(iface, method)(*args)
if out is not None:
    print(str(out))
PY
}

app_state() {
  app_call State
}

app_json() {
  app_state | python3 -c 'import json, sys; s = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"
}

app_call_as() {
  app_call CallAs "$1" "$2"
}

app_action() {
  if command -v gapplication >/dev/null 2>&1; then
    gapplication action "$APP_BUS" "$1" "$2"
    return
  fi
  python3 - "$APP_BUS" "$1" "$2" <<'PY'
import sys

import dbus

name, action, param = sys.argv[1:4]
path = "/" + name.replace(".", "/")
bus = dbus.SessionBus()
iface = dbus.Interface(bus.get_object(name, path), "org.gtk.Actions")
value = {"true": True, "false": False}[param]
iface.Activate(action, [dbus.Boolean(value)], dbus.Dictionary({}, signature="sv"))
PY
}

app_title() {
  app_json 's["windows"][0]["title"]'
}

app_procs() {
  pgrep -fc "^$APP_BIN $1( |\$)" || true
}
