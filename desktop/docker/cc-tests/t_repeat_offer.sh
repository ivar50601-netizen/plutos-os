#!/usr/bin/env bash
# Suggestions for repeated jobs (plutos-os #94, slice 1), against the real
# agentd (`--fake-system`, the date moved through PIKKO_TEST_NOW_FILE) and the
# home page:
#   off_by_default        the same job run on 3 faked days: no offer, and
#                         nothing noticed
#   on_three_days_offer   switched on, 3 more days: one offer, the event right
#                         after that run's result, and the Home thread keeps
#                         the card after the job's result
#   make_sets_a_schedule  the card's Make, through the home's own call, puts
#                         the job on the offered schedule
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# The home needs no trusted layout or test-hook compositor.
unset RIG_LABWC RIG_TRUSTED
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=lib.sh
. desktop/docker/cc-tests/lib.sh
trap rig_down EXIT

SCHEMA_DIR="$(mktemp -d /tmp/pikko-schemas.XXXXXX)"
glib-compile-schemas --strict --targetdir="$SCHEMA_DIR" "$PWD/desktop/session/data/schemas"
export GSETTINGS_SCHEMA_DIR="$SCHEMA_DIR"
export GSETTINGS_BACKEND=keyfile

shell_build
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"
export PATH="$PWD/desktop/target/debug:$PATH"

rig_up
export XDG_CONFIG_HOME="$RIG_RUNTIME/config"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$XDG_CONFIG_HOME/glib-2.0/settings" "$XDG_DATA_HOME"

NOW="$RIG_OUT/now"
SCRIPT="$RIG_OUT/job-script.json"
# Each run of the job looks for a file by name: a read-only step that runs
# by itself and ends with a result.
echo '[{"tool":"files.find","args":{"name":"setup"}}]' >"$SCRIPT"
# 1 December 2026, 09:00 UTC, and one day after another from there.
day() { python3 -c 'import sys, datetime as d; print(int(d.datetime(2026, 12, int(sys.argv[1]), 9, 0, tzinfo=d.timezone.utc).timestamp()))' "$1"; }
day 1 >"$NOW"

PIKKO_TEST_AGENT_JOBS=1 PIKKO_TEST_JOB_SCRIPT="$SCRIPT" PIKKO_TEST_NOW_FILE="$NOW" \
  rig_spawn "$AGENTD_BIN" --fake-system >>"$RIG_OUT/agentd.log" 2>&1
rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 20 || { echo "agentd did not start" >&2; exit 1; }

PIKKO_TEST_NO_HOME=0 PIKKO_TEST_NO_MENUBAR=0 shell_start
homes() { shell_json 'sorted(x["output"] for x in s["surfaces"] if x["kind"] == "home" and x["visible"])'; }
rig_wait '[ "$(homes)" = "['"'"'HEADLESS-1'"'"']" ]' 30 ||
  rig_assert_eq "$(homes)" "['HEADLESS-1']" "the home is up"

# One request to agentd on its own connection; prints the reply line.
agent() {
  python3 - "$1" <<'PY'
import os
import socket
import sys

s = socket.socket(socket.AF_UNIX)
s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], "pikko", "agentd.sock"))
s.settimeout(30)
s.sendall(sys.argv[1].encode() + b"\n")
buf = b""
while b"\n" not in buf:
    data = s.recv(65536)
    if not data:
        break
    buf += data
print(buf.split(b"\n", 1)[0].decode())
PY
}

EVENTS="$RIG_OUT/events.jsonl"
cc_watch "$EVENTS"
results() { grep -c '"kind":"result"' "$EVENTS" || true; }
offers() { grep -c '"type":"offer"' "$EVENTS" || true; }

reply="$(agent '{"type":"job_create","job":{"name":"Bills","what":"Find my setup files.","schedule":{"kind":"manual"},"looks_at":["files"]}}')"
JOB="$(json_get "$reply" '[x for x in j["data"] if x["name"] == "Bills"][0]["id"]')"

# Runs the job once on day $1 of December and waits for its result.
run_on() {
  local want
  want=$(($(results) + 1))
  day "$1" >"$NOW"
  agent "{\"type\":\"job_run_now\",\"id\":\"$JOB\"}" >/dev/null
  if ! rig_wait '[ "$(results)" -ge '"$want"' ]' 30; then
    tail -n 20 "$EVENTS"
    rig_assert_eq "$(results)" "$want" "the run on day $1 ended with a result"
  fi
}

# ---- off_by_default
for d in 1 2 3; do run_on "$d"; done
sleep 1
rig_assert_eq "$(offers)" 0 "off: three days of the same job offer nothing"
reply="$(agent '{"type":"repeats"}')"
rig_assert_eq "$(json_get "$reply" 'j["data"]["on"]')" False "off by default"
rig_assert_eq "$(json_get "$reply" 'len(j["data"].get("noticed", []))')" 0 "off: nothing noticed"

# ---- on_three_days_offer
reply="$(agent '{"type":"repeats_set","on":true}')"
rig_assert_eq "$(json_get "$reply" 'j["data"]["on"]')" True "switched on"
run_on 4
run_on 5
sleep 1
rig_assert_eq "$(offers)" 0 "on: two days are not a repeat"
run_on 6
rig_wait '[ "$(offers)" -ge 1 ]' 10 || true
rig_assert_eq "$(offers)" 1 "on: the third day brings one offer"
order="$(python3 - "$EVENTS" "$JOB" <<'PY'
import json
import sys

lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
result = max(i for i, e in enumerate(lines)
             if e.get("type") == "job_event" and e["data"]["kind"] == "result" and e["data"]["id"] == sys.argv[2])
offer = next(i for i, e in enumerate(lines) if e.get("type") == "offer")
# Only the job list may come between them.
between = [lines[i]["type"] for i in range(result + 1, offer)]
print(offer > result and all(t == "jobs" for t in between))
PY
)"
rig_assert_eq "$order" True "the offer comes right after the run's result"
OFFER="$(python3 -c 'import json,sys; print([json.loads(l) for l in open(sys.argv[1]) if "\"type\":\"offer\"" in l][0]["data"]["id"])' "$EVENTS")"
KIND="$(python3 -c 'import json,sys; print([json.loads(l) for l in open(sys.argv[1]) if "\"type\":\"offer\"" in l][0]["data"]["kind"])' "$EVENTS")"
rig_assert_eq "$KIND" schedule "a job run by hand is offered a schedule first"

THREAD="$XDG_DATA_HOME/pikko/home/thread.json"
in_thread() {
  python3 - "$THREAD" <<'PY'
import json
import sys

try:
    items = json.load(open(sys.argv[1]))["items"]
except Exception:
    print("none")
    sys.exit(0)
kinds = [i["kind"] for i in items]
if "offer" not in kinds:
    print("none")
    sys.exit(0)
offer = kinds.index("offer")
results = [n for n, i in enumerate(items) if i["kind"] == "assistant"]
print("after" if results and offer > max(results) else "before")
PY
}
if ! rig_wait '[ "$(in_thread)" = after ]' 20; then
  cat "$THREAD" || true
  rig_assert_eq "$(in_thread)" after "the Home thread keeps the offer after the job's result"
fi
rig_shot repeat-offer

# ---- make_sets_a_schedule
reply="$(shell_call_as home "{\"id\":1,\"body\":{\"call\":\"home_offer_answer\",\"args\":{\"id\":\"$OFFER\",\"answer\":\"make\"}}}")"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Make is answered"
reply="$(agent '{"type":"job_list"}')"
rig_assert_eq "$(json_get "$reply" '[x for x in j["data"] if x["name"] == "Bills"][0]["schedule"]')" \
  "{'kind': 'daily', 'at': '09:00'}" "the job now runs every day at 09:00"
reply="$(shell_call_as home "{\"id\":2,\"body\":{\"call\":\"home_offer_answer\",\"args\":{\"id\":\"$OFFER\",\"answer\":\"make\"}}}")"
rig_assert_eq "$(json_get "$reply" 'j["err"] is not None')" True "an offer is answered once"
reply="$(agent '{"type":"repeats"}')"
rig_assert_eq "$(json_get "$reply" '[n["days"] for n in j["data"]["noticed"]]')" "[3]" \
  "Settings' list counts the three days since it was turned on"

rig_log "t_repeat_offer: ok"
