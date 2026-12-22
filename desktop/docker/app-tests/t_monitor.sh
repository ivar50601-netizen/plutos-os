#!/usr/bin/env bash
# App test: the system monitor, its own page and the real backend.
#   - the rig has no user manager, so the backend reads a made-up cgroup tree
#     (PIKKO_TEST_MONITOR_CGROUP, test builds only) and the real /proc;
#   - the page is up: its totals and its Force quit button;
#   - monitor_view sums an app's units, and works out its processor share
#     between two readings;
#   - the monitor may not call the agent, and other apps may not use its calls;
#   - atspi_check: every focusable node has a name and a role.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/monitor/index.html" ]; then
  echo "t_monitor: the UI build has no monitor page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
shell_start

CG="$RIG_OUT/cgroup/user@1000.service"
CALC="app.slice/app-pikko-org.pikkoos.Calculator@0000000a.service"
unit() { # path usage_usec memory_bytes
  mkdir -p "$CG/$1"
  printf 'usage_usec %s\nuser_usec 0\n' "$2" >"$CG/$1/cpu.stat"
  printf '%s\n' "$3" >"$CG/$1/memory.current"
}
unit "$CALC" 0 52428800
unit app.slice/app-pikko-org.pikkoos.Calculator-12345678.scope 0 1048576
unit session.slice/pipewire.service 0 2097152
export PIKKO_TEST_MONITOR_CGROUP="$CG"

names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    if n["name"]:
        yield n["role"] + ":" + n["name"]
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { names | grep -q -- "$1"; }

APP_PAGE="" app_start monitor
rig_wait 'shows "^button:Force quit an app…$" && shows "^landmark:This computer$"' 60 || {
  cat "$RIG_OUT/app-monitor.log"
  names >&2 || true
  rig_assert_eq "no page" "the monitor's page" "the monitor's own page is up"
}
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

view() { app_call_as monitor '{"id":2,"body":{"call":"monitor_view"}}'; }
reply="$(view)"
rig_assert_eq "$(json_get "$reply" '[a["id"] for a in j["ok"]["apps"]]')" "['org.pikkoos.Calculator.desktop']" "one app, from its two units"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["apps"][0]["memory"]')" 53477376 "its units' memory added up"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["background"]["memory"], j["ok"]["background"]["name"]')" "(2097152, 'Background')" "the rest is the background"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["memory_total"] > 0')" True "the computer's memory, from /proc"

# The page asks too, so a reading may land between ours: keep the unit busy
# until one reading sees it.
used=0
busy() {
  used=$((used + 500000))
  printf 'usage_usec %s\nuser_usec 0\n' "$used" >"$CG/$CALC/cpu.stat"
  sleep 0.3
  [ "$(json_get "$(view)" 'j["ok"]["apps"][0]["cpu"] > 0')" = True ]
}
rig_wait 'busy' 30 || rig_assert_eq "0" "more than 0" "a busy app gets a share of the processor"

reply="$(app_call_as monitor '{"id":3,"body":{"call":"agent_ask","args":{"text":"hi"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for the monitor"
for other in notes files calculator; do
  reply="$(app_call_as "$other" '{"id":4,"body":{"call":"monitor_view"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use the monitor's calls"
done

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Force quit an app…"

echo "monitor ok"
