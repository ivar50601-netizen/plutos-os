#!/usr/bin/env bash
# App test: Weather, its own page and the real backend, with the real assistant's service
# (`--fake-system`: This device only is on) and a made-up weather server on this computer.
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

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/weather/index.html" ]; then
  echo "t_weather: the UI build has no Weather page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build
cargo build -q --manifest-path core/Cargo.toml -p agentd

rig_up
shell_start
SOCKET="$XDG_RUNTIME_DIR/pikko/agentd.sock"
rig_spawn core/target/debug/agentd --fake-system >"$RIG_OUT/agentd.log" 2>&1
rig_wait '[ -S "$SOCKET" ]' 20 || rig_assert_eq "no socket" "agentd's socket" "the assistant's service started"

PORT=8231
export PIKKO_TEST_WEATHER_SERVER="http://127.0.0.1:$PORT"
ASKED="$RIG_OUT/weather-asked"
: >"$ASKED"
cat >"$RIG_OUT/weather_server.py" <<'PY'
import json, sys
from datetime import datetime, timedelta, timezone
from email.utils import format_datetime
from http.server import BaseHTTPRequestHandler, HTTPServer

CHANGED = "Sun, 20 Dec 2026 11:20:00 GMT"
UNITS = {"air_temperature": "celsius", "precipitation_amount": "mm", "wind_speed": "m/s"}


def step(at):
    details = {"air_temperature": -2.6, "wind_speed": 3.4, "wind_from_direction": 225.0}
    hour = {"summary": {"symbol_code": "lightsnow"}, "details": {"precipitation_amount": 0.4}}
    return {"time": at.strftime("%Y-%m-%dT%H:%M:%SZ"), "data": {"instant": {"details": details}, "next_1_hours": hour}}


class Weather(BaseHTTPRequestHandler):
    def do_GET(self):
        with open(sys.argv[2], "a") as asked:
            asked.write(json.dumps({"for": self.path, **self.headers}) + "\n")
        now = datetime.now(timezone.utc)
        hour = now.replace(minute=0, second=0, microsecond=0)
        steps = [step(hour + timedelta(hours=h)) for h in range(60)]
        same = self.headers["If-Modified-Since"] == CHANGED
        reply = {"properties": {"meta": {"units": UNITS}, "timeseries": steps}}
        body = b"" if same else json.dumps(reply).encode()
        self.send_response(304 if same else 200)
        self.send_header("Expires", format_datetime(now + timedelta(minutes=30), usegmt=True))
        self.send_header("Last-Modified", CHANGED)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


HTTPServer(("127.0.0.1", int(sys.argv[1])), Weather).serve_forever()
PY
serve() {
  rig_spawn python3 "$RIG_OUT/weather_server.py" "$PORT" "$ASKED" 2>"$RIG_OUT/weather-server.log"
  SERVER="$RIG_LAST_PID"
  rig_wait '(: </dev/tcp/127.0.0.1/$PORT) 2>/dev/null' 10 || rig_assert_eq "no server" "a server" "the weather server started"
}
serve
asked() { wc -l <"$ASKED"; }

says() { rig_atspi_dump | grep -qF -- "$1"; }
expect() { # TEXT WHAT
  rig_wait "says $(printf %q "$1")" 60 || {
    tail -20 "$RIG_OUT/app-weather.log" >&2
    rig_atspi_dump >&2 || true
    rig_assert_eq "not there" "$1" "$2"
  }
}
restart() {
  kill -KILL "$APP_PID"
  rig_wait '! kill -0 "$APP_PID" 2>/dev/null' 10 || rig_assert_eq "alive" "gone" "Weather was stopped"
  APP_PAGE="" app_start weather
}
weather() { app_call_as weather "{\"id\":2,\"body\":$1}"; }
AGAIN='{"call":"weather_refresh","args":{"again":true}}'

# This device only is on: a city is added by the keyboard, and nothing is asked.
APP_PAGE="" app_start weather
expect "Add a city to see its weather." "Weather opens with no city"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
# The first keys may be lost while the window takes the keyboard.
rig_wait 'rig_key ctrl+a; rig_type oslo; sleep 0.5; says "Oslo, Norway"' 30 || rig_assert_eq "no Oslo" "Oslo, Norway" "a city is found by its name"
rig_key Return
expect "This device only is on, so Weather doesn't ask for a forecast." "it says why there is no forecast"
rig_assert_eq "$(json_get "$(weather "$AGAIN")" 'j["err"], j["ok"]["trouble"]["settings"], j["ok"]["updated"]')" "(None, True, None)" "nor when the person wants it"
rig_assert_eq "$(asked)" 0 "nothing left the computer"
python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "combo box:Add a city" --require "push button:Remove Oslo" --require "push button:Open Settings"

# It is turned off: the city's position goes out, once, and nothing about the person.
python3 - "$SOCKET" <<'PY'
import socket, sys

s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall(b'{"type":"set_device_only","on":false}\n')
reply = s.makefile().readline()
assert '"error"' not in reply, reply
PY
restart
expect "Light snow" "the city was kept, and its forecast is shown"
expect "Updated today at " "and when it is from"
rig_shot weather
first="$(tail -1 "$ASKED")"
rig_assert_eq "$(json_get "$first" 'j["for"]')" "/weatherapi/locationforecast/2.0/complete?lat=59.91&lon=10.75" "it asked for where Oslo is"
rig_assert_eq "$(json_get "$first" 'j["User-Agent"]')" "PlutosOS (+https://github.com/plutos-operating-system/plutos-os)" "in the project's name"
rig_assert_eq "$(json_get "$first" 'sorted(j)')" "['Accept-Encoding', 'Connection', 'Host', 'User-Agent', 'for']" "and sent nothing else"
rig_assert_eq "$(json_get "$(weather "$AGAIN")" 'j["ok"]["trouble"], len(j["ok"]["hours"])')" "(None, 24)" "wanted again, it is as new as can be"
rig_assert_eq "$(asked)" 1 "so the server wasn't asked again"

# The server is gone and the forecast is old: it stays, and is asked for again with its own time.
kill "$SERVER"
rig_wait '! kill -0 "$SERVER" 2>/dev/null' 10 || rig_assert_eq "alive" "gone" "the weather server was stopped"
FILE="$XDG_STATE_HOME/pikko/apps/weather/3143244.json"
python3 - "$FILE" <<'PY'
import json, sys

last = json.load(open(sys.argv[1]))
last["until"] = last["checked"]
json.dump(last, open(sys.argv[1], "w"))
PY
restart
expect "MET Norway didn't answer. Try again in a moment." "no answer is said"
expect "Light snow" "with the last forecast"
serve
rig_assert_eq "$(json_get "$(weather "$AGAIN")" 'j["ok"]["trouble"], len(j["ok"]["hours"])')" "(None, 24)" "wanted again, it is asked again"
rig_assert_eq "$(json_get "$(tail -1 "$ASKED")" 'j["If-Modified-Since"]')" "Sun, 20 Dec 2026 11:20:00 GMT" "for something newer only"
rig_assert_eq "$(asked)" 2 "with one ask"
rig_assert_eq "$(stat -c %a "$FILE") $(stat -c %a "$XDG_STATE_HOME/pikko/apps/weather.json")" "600 600" "what is kept is private"

reply="$(weather '{"call":"agent_ask","args":{"text":"hi"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Weather"
for other in notes clock photos; do
  reply="$(app_call_as "$other" '{"id":4,"body":{"call":"weather_view"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use Weather's calls"
done

echo "weather ok"
