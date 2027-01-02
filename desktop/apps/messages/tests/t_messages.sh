#!/usr/bin/env bash
# App test: Messages, its own page and the real backend, in the rig (no
# Matrix server here; tests/homeserver.sh has one).
#   - the app starts and its page is up: the sign-in form, with nothing loaded
#     from outside pikko:// (the "Not supported" note is messages.spec.ts's
#     and the cc test's: a paragraph has no accessible name);
#   - nobody is signed in, and nothing is written until someone signs in;
#   - a server that isn't a name is refused before any password is asked;
#   - Messages may not call the agent, and other apps may not use its calls;
#   - atspi_check: every focusable node has a name and a role.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../../.."
# shellcheck source=../../../docker/rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../../../docker/session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../../../docker/app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/messages/index.html" ]; then
  echo "t_messages: the UI build has no messages page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
shell_start

DATA="$RIG_OUT/messages-data"
mkdir -p "$DATA"
export XDG_DATA_HOME="$DATA"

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

APP_PAGE="" app_start messages
rig_wait 'shows "^heading:Sign in to Matrix$" && shows "^button:Sign in…$"' 60 || {
  cat "$RIG_OUT/app-messages.log"
  names >&2 || true
  rig_assert_eq "no page" "the Messages page" "Messages' own page is up"
}
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

reply="$(app_call_as messages '{"id":2,"body":{"call":"messages_state"}}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]')" "{'account': None}" "nobody is signed in"
rig_assert_eq "$(find "$DATA" -mindepth 1 | wc -l | tr -d ' ')" 0 "nothing is written until someone signs in"

reply="$(app_call_as messages '{"id":3,"body":{"call":"messages_sign_in","args":{"server":"https://matrix.org","user":"rosa"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"].startswith("That isn'"'"'t a server name.")')" True "an address isn't a server name"
rig_assert_eq "$(shows "^password text" && echo asked || echo none)" none "no password was asked for it"

reply="$(app_call_as messages '{"id":4,"body":{"call":"messages_sign_in","args":{"server":"matrix.org","user":"rosa","password":"x"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "I didn't understand that request." "a password is never a field of a call"

reply="$(app_call_as messages '{"id":5,"body":{"call":"agent_ask","args":{"text":"hi"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Messages"
for other in notes files calculator; do
  reply="$(app_call_as "$other" '{"id":6,"body":{"call":"messages_rooms"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use Messages' calls"
done

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Sign in…"

echo "messages ok"
