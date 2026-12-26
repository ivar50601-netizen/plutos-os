#!/usr/bin/env bash
# Offline end to end (PAP Task 39). The container has no network at all
# (RIG_NETWORK=none), "This device only" is on, and a whole task in a
# built-in app finishes on the on-device text route, reading Notes's own tree
# over its ring:
#   offline_notes_task_finishes: "Make a note called Groceries with milk and
#     eggs" is asked as work on this device, ends Done, and the saved note
#     says Groceries, milk, eggs
#   no_socket_leaves_the_box: the container has its loopback only; nothing in
#     it tried to reach another address (the kernel's count of sends with no
#     route stays where it was, and a send that has none moves it), and no
#     socket in it had a remote end off this computer
#   no_picture_taken: no step sent a picture (agentd's step log), the model
#     was given none, and nothing said "cloud"
# agentd plays the on-device model from a script (--fake-local-script, test
# builds only): the on-device model's tools only, and never a picture.
#
# Nothing can be built without the network. With one, this test builds what
# it needs and skips (exit 77); then it runs offline:
#   desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh pap_offline
#   RIG_NETWORK=none desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh pap_offline
#
# A real on-device model (Task 39's measurement): fetch it with the network
# (desktop/docker/rig/offline/fetch_model.sh DIR), then, offline, set
# PAP_OFFLINE_MODEL=DIR. After the checks above the same task runs on that
# model, PAP_OFFLINE_RUNS times (default 5) for each tool set in
# PAP_OFFLINE_TOOLSETS (default "device all": the on-device model's 9 tools,
# and every text-loop tool), with the same network checks. Whether the model
# finishes the task is a measurement, not a failure; the numbers go to
# $RIG_OUT/pap-offline/. Give it time: CC_TEST_TIMEOUT=7200.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh
# shellcheck source=lib.sh
. desktop/docker/cc-tests/lib.sh

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
TMP="$(mktemp -d /tmp/cc-pap-offline.XXXXXX)"
EVENTS="$TMP/events.jsonl"
DUMP="$TMP/dump"
STEPS="$TMP/steps.jsonl"
NET_BAD="$TMP/net-bad.txt"
NET_LOOP="$TMP/net-loopback.txt"
GOAL="Make a note called Groceries with milk and eggs"
SCRIPT=desktop/docker/cc-tests/scripts/offline-notes-groceries.json
END_PHASES="Done HandedOver GaveUp Stopped LimitReached"
OUT="${RIG_OUT:-/tmp/rig-out}/pap-offline"
AGENTD_PID="" CC_WATCH_PID="" WATCH_PID=""

fail() { echo "$*" >&2; exit 1; }
diagnostics() {
  local f
  for f in "$TMP/agentd.log" "$EVENTS" "$NET_BAD" "$TMP/llama-server.log" "${RIG_OUT:-/nonexistent}/app-notes.log"; do
    echo "--- $f" >&2
    tail -n 40 "$f" >&2 2>/dev/null || echo "(none)" >&2
  done
  echo "--- what the model was shown last" >&2
  cat "$DUMP/outline.txt" >&2 2>/dev/null || echo "(none)" >&2
  echo "--- pending" >&2
  [ -z "${PIKKO:-}" ] || "$PIKKO" pending >&2 2>&1 || true
}
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || [ "$rc" -eq 77 ] || diagnostics; exec 5>&-; rig_down; rm -rf "$TMP"' EXIT

# ---------------------------------------------------------------- build, or not

# Every interface the container has, by name.
interfaces() { find /sys/class/net -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C sort | paste -sd' '; }
# The sources the binaries are built from, hashed: the offline pass runs only
# what the online pass built from these same sources.
sources_hash() {
  find core desktop \( -name target -o -name node_modules \) -prune -o -type f \
    \( -name '*.rs' -o -name Cargo.toml -o -name Cargo.lock \) -print |
    LC_ALL=C sort | xargs sha256sum | sha256sum | cut -d' ' -f1
}
STAMP="$PWD/core/target/pap-offline.stamp"
# The online pass's own copies of what it built. Other tests between the two
# passes rebuild the same binaries in target/ with other features (agentd
# without test hooks, for one), so the offline pass never runs those.
KEEP="$PWD/core/target/pap-offline"
KEPT="pikko agentd pikko-input-helper probe drive pikko-shell pikko-app"

if [ "$(interfaces)" != lo ]; then
  export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
  pap_build "$TMP/pap"
  cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli
  cargo build --quiet --manifest-path core/Cargo.toml -p agentd --features test-hooks
  shell_build
  app_build
  rm -rf "$KEEP"
  mkdir -p "$KEEP"
  cp core/target/debug/pikko core/target/debug/agentd core/target/debug/pikko-input-helper \
    core/target/debug/examples/probe core/target/debug/examples/drive "$SHELL_BIN" "$APP_BIN" "$KEEP/"
  sources_hash >"$STAMP"
  echo "SKIP pap_offline: this container has a network ($(interfaces)). Built; now run it with RIG_NETWORK=none." >&2
  exit 77
fi
[ -f "$STAMP" ] && [ "$(cat "$STAMP")" = "$(sources_hash)" ] ||
  fail "pap_offline: the build is missing or older than the sources; run it once with the network first (it builds, then skips)"
for b in $KEPT; do
  [ -x "$KEEP/$b" ] || fail "pap_offline: the online pass kept no $b; run it once with the network first"
done
# Offline nothing is built: what the online pass built and kept is used as it is.
cargo() { :; }
pap_build "$TMP/pap"
shell_build
app_build
cp "$KEEP/probe" "$PAP_DIR/bin/pikko-shell"
cp "$KEEP/probe" "$PAP_DIR/bin/pap-conformance"
cp "$KEEP/drive" "$PAP_DIR/bin/agentd"
export PIKKO_INPUT_HELPER="$KEEP/pikko-input-helper"
SHELL_BIN="$KEEP/pikko-shell"
APP_BIN="$(pap_app_bin "$KEEP/pikko-app")"
PIKKO="$KEEP/pikko"
AGENTD_BIN="$KEEP/agentd"
for b in "$PIKKO" "$AGENTD_BIN" "$PIKKO_INPUT_HELPER" "$SHELL_BIN"; do
  [ -x "$b" ] || fail "pap_offline: $b was not built"
done

# ---------------------------------------------------------------- the network

# Sends the kernel found no route for, IPv4 and IPv6: in a container with
# only its loopback, every try to reach another address counts here.
no_routes() {
  python3 -I - <<'PY'
def ip4():
    lines = open("/proc/net/snmp").read().splitlines()
    for head, vals in zip(lines, lines[1:]):
        if head.startswith("Ip: ") and vals.startswith("Ip: "):
            h, v = head.split()[1:], vals.split()[1:]
            if "OutNoRoutes" in h:
                return int(v[h.index("OutNoRoutes")])
    return 0
def ip6():
    try:
        for line in open("/proc/net/snmp6"):
            k, _, v = line.partition(" ")
            if k == "Ip6OutNoRoutes":
                return int(v)
    except OSError:
        pass
    return 0
print(ip4() + ip6())
PY
}

# Tries to reach two documentation addresses (RFC 5737, RFC 3849); prints
# how each try ended. None may connect.
try_outside() {
  python3 -I - <<'PY'
import socket, sys
for fam, addr in ((socket.AF_INET, ("192.0.2.1", 9)), (socket.AF_INET6, ("2001:db8::1", 9))):
    try:
        s = socket.socket(fam, socket.SOCK_STREAM)
    except OSError as e:
        print(f"family {int(fam)}: no socket ({e.errno})")
        continue
    s.settimeout(3)
    try:
        s.connect(addr)
    except OSError as e:
        print(f"{addr[0]}: {e.strerror or e}")
    else:
        sys.exit(f"{addr[0]}: connected")
    finally:
        s.close()
PY
}

# Watches every TCP and UDP socket in the container 20 times a second until
# it is stopped. A socket whose remote end is off this computer goes to
# $NET_BAD; one connected to this computer's loopback goes to $NET_LOOP (so
# a real model's connections show the watch sees them).
net_watch_start() {
  : >"$NET_BAD"
  : >"$NET_LOOP"
  python3 -I - "$NET_BAD" "$NET_LOOP" <<'PY' &
import sys, time
bad_out = open(sys.argv[1], "a", buffering=1)
loop_out = open(sys.argv[2], "a", buffering=1)
seen = set()
def addr(hexaddr, v6):
    ip = hexaddr.split(":")[0]
    if not v6:
        return bytes.fromhex(ip)[::-1]
    return b"".join(bytes.fromhex(ip[i:i + 8])[::-1] for i in range(0, 32, 8))
def kind(b):
    if b == bytes(len(b)):
        return "none"
    if len(b) == 4:
        return "loop" if b[0] == 127 else "off"
    if b == bytes(15) + b"\1":
        return "loop"
    if b[:12] == bytes(10) + b"\xff\xff":
        return "loop" if b[12] == 127 else "off"
    return "off"
while True:
    for name, v6 in (("tcp", 0), ("udp", 0), ("tcp6", 1), ("udp6", 1)):
        try:
            lines = open(f"/proc/net/{name}").read().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            f = line.split()
            if len(f) < 3:
                continue
            k = kind(addr(f[2], v6))
            key = (name, f[1], f[2])
            if k == "none" or key in seen:
                continue
            seen.add(key)
            (bad_out if k == "off" else loop_out).write(f"{name} {f[1]} -> {f[2]}\n")
    time.sleep(0.05)
PY
  WATCH_PID=$!
  RIG_PIDS+=("$WATCH_PID")
}
net_watch_stop() {
  [ -z "$WATCH_PID" ] || { kill "$WATCH_PID" 2>/dev/null || true; wait "$WATCH_PID" 2>/dev/null || true; }
  WATCH_PID=""
}

# ---- no_socket_leaves_the_box (part 1: the box, and that the count works)
rig_assert_eq "$(interfaces)" lo "the container has its loopback only"
before="$(no_routes)"
tried="$(try_outside)" || fail "a socket reached outside this computer: $tried"
echo "trying outside: $(printf '%s' "$tried" | paste -sd';')"
[ "$(no_routes)" -gt "$before" ] || fail "a send with no route didn't move the kernel's count ($before), so the count proves nothing"

# ---------------------------------------------------------------- the rig

export GTK_A11Y=atspi
rig_up --trusted --outputs 1
shell_start
pap_admin_up
pap_grant org.pikkoos.Notes 7
export XDG_SESSION_TYPE=wayland HOME="$RIG_RUNTIME/home"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$HOME" "$OUT"
echo '[]' >"$TMP/pw-dump.json"
export PIKKO_PW_DUMP="$TMP/pw-dump.json"
NOTES="$XDG_DATA_HOME/pikko/notes"
CONFIG="$XDG_RUNTIME_DIR/pikko/config.toml"
mkdir -p "$(dirname "$CONFIG")"
rings() { pap_hook "pap count" | jq '.live - .shell'; }

notes_up() { # a fresh Notes with no notes
  if [ -n "${APP_PID:-}" ]; then
    kill "$APP_PID" 2>/dev/null || true
    wait "$APP_PID" 2>/dev/null || true
    rig_wait '[ "$(rings)" = 0 ]' 20 || fail "Notes's scene stayed after it ended"
  fi
  rm -rf "$NOTES"
  APP_PAGE="" app_start notes
  rig_wait '[ "$(rings)" = 1 ]' 30 || fail "Notes has no scene: $(pap_hook "pap count")"
  sleep 1
}

set_pap() { # TASK RUN: agentd's [pap] for one session
  cat >"$CONFIG" <<TOML
[pap]
text_loop = true
bench_log = "$STEPS"
bench_task = "$1"
bench_run = $2
TOML
}

start_agentd() { # [ENV=VALUE…] -- ARG…: a fresh agentd on the default socket, "This device only" on
  local envs=()
  while [ "$#" -gt 0 ] && [ "$1" != -- ]; do envs+=("$1"); shift; done
  [ "$#" -eq 0 ] || shift
  if [ -n "$AGENTD_PID" ]; then
    kill "$AGENTD_PID" 2>/dev/null || true
    wait "$AGENTD_PID" 2>/dev/null || true
  fi
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  rig_spawn env ${envs[@]+"${envs[@]}"} "$AGENTD_BIN" --fake-system --fake-cloud "$@" >>"$TMP/agentd.log" 2>&1
  AGENTD_PID="$RIG_LAST_PID"
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || fail "agentd did not start"
  "$PIKKO" device-only on >/dev/null
}

phase() { cc_phase "$EVENTS"; }
ended() { case " $END_PHASES " in *" $(phase) "*) true ;; *) false ;; esac; }

# begin: a watcher, `pikko do`, and the start yes.
begin() {
  local rc=0
  [ -z "$CC_WATCH_PID" ] || { kill "$CC_WATCH_PID" 2>/dev/null || true; wait "$CC_WATCH_PID" 2>/dev/null || true; }
  cc_watch "$EVENTS"
  CC_DO_OUT="$("$PIKKO" "do" "$GOAL" 2>&1)" || rc=$?
  rig_assert_eq "$rc" 3 "pikko do asks first (exit 3): $CC_DO_OUT"
  cc_answer_start >/dev/null
}

"$PIKKO" screen-access on >/dev/null
notes_up

# ---------------------------------------------------------------- the scripted model

net_watch_start
before="$(no_routes)"
set_pap notes-groceries 1
start_agentd -- --fake-local-script "$SCRIPT" --fake-vision-dump "$DUMP"
begin
rig_wait ended 120 || fail "the session never ended; phase: $(phase)"
after="$(no_routes)"
sleep 0.5
net_watch_stop

# ---- offline_notes_task_finishes
rig_assert_eq "$(phase)" Done "the task ends Done ($(cc_text "$EVENTS"))"
rig_wait '[ -n "$(find "$NOTES" -maxdepth 1 -name "*.json" 2>/dev/null)" ]' 10 || fail "no note was saved"
bodies="$(jq -r '.body' "$NOTES"/*.json)"
rig_assert_eq "$bodies" "$(printf 'Groceries\nmilk\neggs')" "one note: Groceries, then milk and eggs"
rig_assert_eq "$(jq -r 'select(.type == "question") | .data.id' "$EVENTS" | sort -u | wc -l | tr -d ' ')" 1 \
  "the start was the only question ($(jq -c 'select(.type == "question") | .data.summary' "$EVENTS" | paste -sd' '))"
echo "ok: offline_notes_task_finishes"

# ---- no_socket_leaves_the_box
rig_assert_eq "$after" "$before" "no process tried to reach an address off this computer"
rig_assert_eq "$(cat "$NET_BAD")" "" "no socket had a remote end off this computer"
echo "ok: no_socket_leaves_the_box"

# ---- no_picture_taken
rig_assert_eq "$(jq -r 'select(.type == "question") | .data.where' "$EVENTS")" device "the start question says this device"
rig_assert_eq "$(jq -r 'select(.type == "session") | .data.where // empty' "$EVENTS" | sort -u)" device "every view of the session says this device"
if grep -qi '"where":"cloud"' "$EVENTS"; then fail "something went to the cloud: $(grep -i '"where":"cloud"' "$EVENTS" | head -n 2)"; fi
[ -s "$DUMP/outline.txt" ] || fail "the on-device model was never asked"
echo "--- what the on-device model was shown last (the practice rig's Notes)"
head -c 3000 "$DUMP/outline.txt"
echo
grep -q 'notes.new\|New note' "$DUMP/outline.txt" || fail "the model never read Notes's tree: $(head -c 2000 "$DUMP/outline.txt")"
[ ! -e "$DUMP/last.png" ] || fail "the on-device model was given a picture"
n="$(jq -c 'select(.step > 0)' "$STEPS" | wc -l | tr -d ' ')"
[ "$n" -ge 3 ] || fail "agentd logged $n steps"
rig_assert_eq "$(jq -r 'select(.step > 0) | .picture' "$STEPS" | sort -u)" false "no step sent a picture"
rig_assert_eq "$(jq -r 'select(.step > 0) | .path' "$STEPS" | sort -u)" pap "every step was the text loop's"
echo "ok: no_picture_taken"

[ -n "${PAP_OFFLINE_MODEL:-}" ] || { echo "pap_offline OK"; exit 0; }

# ---------------------------------------------------------------- a real on-device model

# shellcheck source=../rig/offline/model.lock
. desktop/docker/rig/offline/model.lock
LLAMA="$PAP_OFFLINE_MODEL/$LLAMA_DIR"
MODEL="$PAP_OFFLINE_MODEL/$MODEL_FILE"
[ -x "$LLAMA/llama-server" ] && [ -f "$MODEL" ] ||
  fail "no model in $PAP_OFFLINE_MODEL: run desktop/docker/rig/offline/fetch_model.sh $PAP_OFFLINE_MODEL with the network first"
RUNS="${PAP_OFFLINE_RUNS:-5}"
TOOLSETS="${PAP_OFFLINE_TOOLSETS:-device all}"
THREADS="$(nproc)"
[ "$THREADS" -le 8 ] || THREADS=8
mkdir -p "$OUT"
rm -f "$OUT"/runs.jsonl "$OUT"/steps.jsonl "$OUT"/calls*.jsonl "$OUT"/steps-*.txt
STEPS="$OUT/steps.jsonl"
RUN_LIMIT="${PAP_OFFLINE_RUN_S:-660}"

net_watch_start
before="$(no_routes)"
# The model's server, on this computer's loopback only. agentd reaches it
# at DEFAULT_LOCAL_URL (port 11434) through record_proxy.py, also on the
# loopback, which writes down each call (calls-<tools>-<run>.jsonl).
rig_spawn python3 -I desktop/docker/rig/offline/record_proxy.py 11434 11435 "$OUT/calls.jsonl"
rig_spawn env LD_LIBRARY_PATH="$LLAMA" "$LLAMA/llama-server" -m "$MODEL" --alias "$MODEL_ID" \
  --host 127.0.0.1 --port 11435 --jinja --reasoning off -c "${PAP_OFFLINE_CTX:-12288}" -np 1 \
  -t "$THREADS" --no-ui --offline >"$TMP/llama-server.log" 2>&1
rig_wait 'python3 -I -c "import urllib.request,sys; sys.exit(0 if urllib.request.urlopen(\"http://127.0.0.1:11434/health\", timeout=2).status == 200 else 1)" 2>/dev/null' 300 ||
  fail "the model's server did not come up: $(tail -n 20 "$TMP/llama-server.log")"
"$PIKKO" models set local_agent_model "$MODEL_ID" >/dev/null

# note_ok: a note whose first line is Groceries and which has milk and eggs.
note_ok() {
  python3 -I - "$NOTES" <<'PY'
import glob, json, os, sys
for f in glob.glob(os.path.join(sys.argv[1], "*.json")):
    try:
        body = json.load(open(f)).get("body", "")
    except (OSError, ValueError):
        continue
    lines = [l.strip().lstrip("#").strip() for l in body.splitlines() if l.strip()]
    low = body.lower()
    if lines and lines[0].lower() == "groceries" and "milk" in low and "eggs" in low:
        sys.exit(0)
sys.exit(1)
PY
}

# own_tree: the helper reads Notes's own tree (its ring), not the
# accessibility bridge's: its New button is there by its key.
echo '{}' >"$TMP/guard.json"
own_tree() {
  "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 2>/dev/null |
    jq -e -s 'map(.nodes[]?) | any(.key == "notes.new")' >/dev/null
}

for tools in $TOOLSETS; do
  case "$tools" in
    device) envs=() ;;
    all) envs=(PIKKO_TEST_DEVICE_TOOLS=all) ;;
    *) fail "PAP_OFFLINE_TOOLSETS: no tool set called $tools (device, all)" ;;
  esac
  for ((run = 1; run <= RUNS; run++)); do
    notes_up
    pap_grant org.pikkoos.Notes 7
    if ! rig_wait own_tree 30; then
      # Then the model would measure the bridge, not PAP: not a run.
      echo "real model, $tools tools, run $run: Notes's own tree never came after its start; not run"
      jq -nc --arg set "$tools" --argjson run "$run" '{tools: $set, run: $run, phase: "NoTree", success: false, secs: 0, questions: 0, asked_user: false, said: ""}' >>"$OUT/runs.jsonl"
      continue
    fi
    set_pap "notes-groceries-$tools" "$run"
    start_agentd ${envs[@]+"${envs[@]}"} --
    t0="$(rig_uptime)"
    begin
    asked=0
    deadline=$(($(date +%s) + RUN_LIMIT))
    until ended; do
      # The model asked the person something (computer__session__ask_user):
      # nobody answers here, so the run ends there.
      if [ "$(phase)" = Paused ]; then
        "$PIKKO" stop >/dev/null 2>&1 || true
        rig_wait ended 20 || true
        break
      fi
      if [ "$(date +%s)" -ge "$deadline" ]; then
        "$PIKKO" stop >/dev/null 2>&1 || true
        rig_wait ended 20 || true
        break
      fi
      id="$("$PIKKO" pending --ids 2>/dev/null | head -n 1 || true)"
      if [ -n "$id" ]; then
        # Nothing in this task needs a yes: every other question is declined.
        asked=$((asked + 1))
        "$PIKKO" decline "$id" >/dev/null 2>&1 || true
      fi
      sleep 1
    done
    secs=$(($(rig_uptime) - t0))
    # What each step said, and what the model was shown and answered.
    jq -r 'select(.type == "session") | "\(.data.step) \(.data.phase): \(.data.text)"' "$EVENTS" | uniq >"$OUT/steps-$tools-$run.txt"
    mv "$OUT/calls.jsonl" "$OUT/calls-$tools-$run.jsonl" 2>/dev/null || true
    asked_user=false
    grep -q '^[0-9]* paused: ' "$OUT/steps-$tools-$run.txt" && asked_user=true
    ok=false
    rig_wait note_ok 5 && ok=true
    jq -nc --arg set "$tools" --argjson run "$run" --arg phase "$(phase)" --argjson ok "$ok" \
      --argjson secs "$secs" --argjson asked "$asked" --argjson asked_user "$asked_user" --arg said "$(cc_text "$EVENTS")" \
      '{tools: $set, run: $run, phase: $phase, success: $ok, secs: $secs, questions: $asked, asked_user: $asked_user, said: $said}' >>"$OUT/runs.jsonl"
    echo "real model, $tools tools, run $run: $(tail -n 1 "$OUT/runs.jsonl")"
    sed 's/^/    /' "$OUT/steps-$tools-$run.txt" | cut -c1-300
  done
done
after="$(no_routes)"
sleep 0.5
net_watch_stop
cp "$TMP/llama-server.log" "$OUT/llama-server.log" 2>/dev/null || true

# The numbers, per tool set.
python3 -I - "$OUT/runs.jsonl" "$OUT/steps.jsonl" "$MODEL_ID" "$THREADS" >"$OUT/summary.md" <<'PY'
import json, statistics as st, sys
runs = [json.loads(l) for l in open(sys.argv[1])]
steps = [json.loads(l) for l in open(sys.argv[2])]
model, threads = sys.argv[3], sys.argv[4]
cpu = next((l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name")), "?")
print(f"Model {model}, llama.cpp on {threads} threads of {cpu}; no network.\n")
print("| Tools | Finished | Ended | Asked the person | Steps per run | Steps per minute | Model ms per step | Prompt tokens per step | Fixed part (calibration) | Questions |")
print("|---|---|---|---|---|---|---|---|---|---|")
for s in dict.fromkeys(r["tools"] for r in runs):
    rs = [r for r in runs if r["tools"] == s]
    st_ = [x for x in steps if x["task"] == f"notes-groceries-{s}" and x["step"] > 0]
    cal = [x["prompt_tokens"] for x in steps if x["task"] == f"notes-groceries-{s}" and x["step"] == 0 and x.get("prompt_tokens")]
    ms = [x["read_ms"] + x["redact_ms"] + x["model_ms"] + x["act_ms"] + x["settle_ms"] for x in st_]
    toks = [x["prompt_tokens"] for x in st_ if x.get("prompt_tokens")]
    ends = {}
    for r in rs:
        ends[r["phase"]] = ends.get(r["phase"], 0) + 1
    print("| {} | {}/{} | {} | {} | {:.1f} | {} | {} | {} | {} | {} |".format(
        s, sum(r["success"] for r in rs), len(rs),
        ", ".join(f"{k} {v}" for k, v in sorted(ends.items())),
        sum(r.get("asked_user", False) for r in rs),
        len(st_) / max(sum(r["phase"] != "NoTree" for r in rs), 1),
        f"{60000 / st.mean(ms):.1f}" if ms else "no data",
        f"{st.mean(x['model_ms'] for x in st_):.0f}" if st_ else "no data",
        f"{st.mean(toks):.0f}" if toks else "no data",
        f"{st.mean(cal):.0f}" if cal else "no data",
        sum(r["questions"] for r in rs)))
PY
cat "$OUT/summary.md"

rig_assert_eq "$after" "$before" "with the real model, no process tried to reach an address off this computer"
rig_assert_eq "$(cat "$NET_BAD")" "" "with the real model, no socket had a remote end off this computer"
grep -q '127.0.0.1\|0100007F' "$NET_LOOP" || grep -q . "$NET_LOOP" ||
  fail "the watch never saw agentd's connection to the model, so it proves nothing"
echo "loopback connections seen: $(wc -l <"$NET_LOOP")"
rig_assert_eq "$(jq -r 'select(.step > 0) | .picture' "$STEPS" | sort -u)" false "the real model was sent no picture"
echo "ok: real_model_offline ($(jq -s 'map(select(.success)) | length' "$OUT/runs.jsonl") finished of $(wc -l <"$OUT/runs.jsonl"))"
echo "pap_offline OK"
