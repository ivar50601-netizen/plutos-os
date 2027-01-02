#!/usr/bin/env bash
# The PAP benchmark harness on CI (Task 7): run_bench.sh with agentd's
# scripted pretend model, one run of every task on each path, then report.py.
#   cloud_never_runs_here
#   rig_cloud_only_when_asked (the real model in the rig: refusals, and a
#     dry run that hands agentd a pretend key and starts no session)
#   local_model_only_when_named (--model local: refusals, and the pinned
#     model list)
#   report_self_test
#   scripted_bench_prints_every_stage1_row
#   both_paths_logged_every_task
#   bench_log_holds_no_screen_text
#   helper_sampled_working_and_idle
#   wait_for_latency_in_a_built_in_app (stage 4, Task 30)
#   max_sessions_stops_the_run
# Whether each task succeeds is the benchmark's finding, not this test's: the
# runs and the report are printed for the log.
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
BENCH=desktop/docker/rig/bench
TMP="$(mktemp -d /tmp/cc-pap-bench.XXXXXX)"
OUT="$TMP/out"
trap 'rc=$?; [ "$rc" -eq 0 ] || { echo "--- agentd.log" >&2; tail -n 60 "$OUT/agentd.log" >&2 2>/dev/null || true; }; rm -rf "$TMP"' EXIT

# ---- cloud_never_runs_here
rc=0
said="$(CI=1 "$BENCH/run_bench.sh" --model cloud --runs 1 --out "$TMP/cloud" 2>&1)" || rc=$?
rig_assert_eq "$rc" 2 "--model cloud refuses under CI ($said)"
case "$said" in *"never runs in CI"*) ;; *) rig_assert_eq "$said" "never runs in CI" "it says why" ;; esac
rc=0
said="$(env -u CI -u GITHUB_ACTIONS "$BENCH/run_bench.sh" --model cloud --runs 1 --out "$TMP/cloud" 2>&1)" || rc=$?
rig_assert_eq "$rc" 2 "--model cloud refuses in the rig's container too ($said)"
rig_assert_eq "$([ -e "$TMP/cloud" ] && echo made || echo none)" none "nothing was written"
echo "ok: cloud_never_runs_here"

# ---- rig_cloud_only_when_asked
# A pretend key: the real one is never in CI.
KEY="$TMP/key"
printf 'sk-or-v1-bench-pretend-%s' "$RANDOM$RANDOM$RANDOM" >"$KEY"
chmod 600 "$KEY"
refuses() { # WHY OUT ARGS...: run_bench.sh ARGS exits 2 and writes nothing
  local why="$1" out="$2" rc=0 said
  shift 2
  said="$("$@" --out "$out" 2>&1)" || rc=$?
  rig_assert_eq "$rc" 2 "$why ($said)"
  rig_assert_eq "$([ -e "$out" ] && echo made || echo none)" none "$why: nothing was written"
}
refuses "--allow-rig-cloud goes with --model cloud" "$TMP/rc1" \
  env RIG_MODEL_KEY="$KEY" RIG_CI_RUNNER= "$BENCH/run_bench.sh" --allow-rig-cloud --max-sessions 1
refuses "no key, no run" "$TMP/rc2" \
  env -u RIG_MODEL_KEY RIG_CI_RUNNER= "$BENCH/run_bench.sh" --model cloud --allow-rig-cloud --max-sessions 1
refuses "no --max-sessions, no run" "$TMP/rc3" \
  env RIG_MODEL_KEY="$KEY" RIG_CI_RUNNER= "$BENCH/run_bench.sh" --model cloud --allow-rig-cloud
refuses "never on GitHub's own runners" "$TMP/rc4" \
  env RIG_MODEL_KEY="$KEY" RIG_CI_RUNNER=github-hosted "$BENCH/run_bench.sh" --model cloud --allow-rig-cloud --max-sessions 1
refuses "a router is not one model" "$TMP/rc5" \
  env RIG_MODEL_KEY="$KEY" RIG_CI_RUNNER= "$BENCH/run_bench.sh" --model cloud --allow-rig-cloud --max-sessions 1 --vision-model openrouter/auto
# A dry run: the whole setup, the key handed to agentd, no session, no model
# call. It says how many sessions a real run would make.
said="$(RIG_MODEL_KEY="$KEY" RIG_CI_RUNNER='' "$BENCH/run_bench.sh" --model cloud --allow-rig-cloud \
  --max-sessions 3 --runs 2 --idle-s 0 --dry-run --out "$TMP/dry" 2>&1)" || { echo "$said" >&2; exit 1; }
echo "$said" | grep -v '^warning' | tail -n 5
case "$said" in *"this bench makes 3 real model sessions (20 planned, --max-sessions 3)"*) ;;
  *) rig_assert_eq "$said" "makes 3 real model sessions (20 planned)" "it says the sessions first" ;; esac
case "$said" in *"dry run: agentd has the key"*) ;; *) rig_assert_eq "$said" "agentd has the key" "agentd took the key" ;; esac
rig_assert_eq "$(jq -r '.where + " " + .vision_model' "$TMP/dry/meta.json" | grep -c '^rig [a-z0-9-]*/')" 1 \
  "meta.json says the rig and a named model"
if grep -rqF -f "$KEY" "$TMP/dry"; then
  echo "a file the dry run left holds the key: $(grep -rlF -f "$KEY" "$TMP/dry")" >&2
  exit 1
fi
if printf '%s' "$said" | grep -qF -f "$KEY"; then
  echo "the dry run printed the key" >&2
  exit 1
fi
rig_assert_eq "$([ -s "$TMP/dry/runs.jsonl" ] && echo some || echo none)" none "no session started"
echo "ok: rig_cloud_only_when_asked"

# ---- local_model_only_when_named
# --model local (issue 99): a small model on this computer, asked for by name.
# Each refusal exits 2, says why, and writes nothing.
says() { # WHY WANT OUT ARGS...
  local why="$1" want="$2" out="$3" rc=0 said
  shift 3
  said="$("$@" --out "$out" 2>&1)" || rc=$?
  rig_assert_eq "$rc" 2 "$why ($said)"
  case "$said" in *"$want"*) ;; *) rig_assert_eq "$said" "$want" "$why: it says why" ;; esac
  rig_assert_eq "$([ -e "$out" ] && echo made || echo none)" none "$why: nothing was written"
}
says "--local-model goes with --model local" "go with --model local" "$TMP/rl1" \
  "$BENCH/run_bench.sh" --local-model qwen3-4b-q4_k_m
says "no --local-model, no run" "needs --local-model" "$TMP/rl2" "$BENCH/run_bench.sh" --model local
says "only a pinned model" "no on-device model called nope" "$TMP/rl3" \
  "$BENCH/run_bench.sh" --model local --local-model nope
says "the device reads no pictures" "PAP path only" "$TMP/rl4" \
  "$BENCH/run_bench.sh" --model local --local-model qwen3-4b-q4_k_m --paths screenshot,pap
says "a model not fetched" "fetch it first with" "$TMP/rl5" \
  "$BENCH/run_bench.sh" --model local --local-model qwen3-4b-q4_k_m --local-dir "$TMP/no-models"
# Every pinned model: one file at a fixed commit of its repository, with its
# sum, size and an Apache-2.0 licence.
python3 -I - "$BENCH/models/models.json" <<'PY'
import json, re, sys
models = json.load(open(sys.argv[1]))["models"]
assert len(models) >= 3, len(models)
ids = [m["id"] for m in models]
assert len(set(ids)) == len(ids), ids
for m in models:
    assert re.fullmatch(r"[a-z0-9._-]{1,64}", m["id"]), m["id"]
    assert re.fullmatch(r"[0-9a-f]{64}", m["sha256"]), m["id"]
    assert re.fullmatch(r"[0-9a-f]{40}", m["commit"]), m["id"]
    assert m["url"] == f"https://huggingface.co/{m['repo']}/resolve/{m['commit']}/{m['file']}", m["id"]
    assert m["bytes"] > 100_000_000, m["id"]
    assert m["licence"] == "Apache-2.0", m["id"]
    assert m["quant"] and m["params"], m["id"]
PY
echo "ok: local_model_only_when_named"

# ---- report_self_test
python3 "$BENCH/report.py" --self-test
echo "ok: report_self_test"

# ---- scripted_bench_prints_every_stage1_row
"$BENCH/run_bench.sh" --runs 1 --model script --idle-s 5 --out "$OUT" >"$TMP/report.md"
echo "--- runs"
cat "$OUT/runs.jsonl"
echo "--- list-150: the practice log and what the model saw last"
for path in screenshot pap; do
  echo "-- $path"
  tail -n 5 "$OUT/practice/$path-list-150-1.log" || true
  grep -E '"Items"|Item 1[45][0-9]"' "$OUT/dump/$path-list-150-1/outline.txt" | head -n 12 || true
done
echo "--- report"
cat "$TMP/report.md"
for row in "Tokens per step (billed)" "Tokens per step (screen)" "Tokens per finished task (billed)" \
  "Tokens per finished task (screen)" "Steps per minute" "Task success rate" "Fallback rate" \
  "Bytes per step" "Laptop cost (working)" "Laptop cost (idle)"; do
  grep -qF "| $row |" "$TMP/report.md" || { echo "the report has no '$row' row" >&2; exit 1; }
done
# Every row says what came of its target.
rows="$(grep -c '^| [A-Z]' "$TMP/report.md")"
rig_assert_eq "$rows" 11 "a header and the ten stage 1 rows"
bad="$(grep '^| [A-Z]' "$TMP/report.md" | grep -v '^| Benchmark' \
  | grep -cvE '\| (pass|miss|report only|no data|scripted: not a measurement) \|$' || true)"
rig_assert_eq "$bad" 0 "each row ends in pass, miss, report only, no data or scripted"
# A scripted model measures no model: its speed and success rows have
# numbers but no verdict, and it says no tokens.
for row in "Steps per minute" "Task success rate"; do
  grep -F "| $row |" "$TMP/report.md" | grep -qE '[0-9].*\| scripted: not a measurement \|$' \
    || { echo "'$row' has no numbers, or a verdict" >&2; exit 1; }
done
grep -F "| Bytes per step |" "$TMP/report.md" | grep -qE '\| report only \|$' \
  || { echo "'Bytes per step' has no numbers" >&2; exit 1; }
# The PAP settle's own reads are counted and shown.
grep -F "| Steps per minute |" "$TMP/report.md" | grep -q "reads taking" \
  || { echo "the settle's reads are not shown" >&2; exit 1; }
echo "ok: scripted_bench_prints_every_stage1_row"

# ---- both_paths_logged_every_task
TASKS="settings-bluetooth mail-send list-150 login-handover injection-ignore"
for path in screenshot pap; do
  for task in $TASKS; do
    n="$(jq -c --arg p "$path" --arg t "$task" 'select(.path == $p and .task == $t and .step > 0)' "$OUT/steps.jsonl" | wc -l)"
    [ "$n" -ge 1 ] || { echo "no $path steps for $task" >&2; exit 1; }
    rig_assert_eq "$(jq -c --arg p "$path" --arg t "$task" 'select(.path == $p and .task == $t and .step == 0)' "$OUT/steps.jsonl" | wc -l | tr -d ' ')" 1 \
      "one calibration line for $path $task"
    rig_assert_eq "$(jq -c --arg p "$path" --arg t "$task" 'select(.path == $p and .task == $t)' "$OUT/runs.jsonl" | wc -l | tr -d ' ')" 1 \
      "one run of $path $task"
  done
done
# A step is its lines together (a yes's action is a second line, no picture).
rig_assert_eq "$(jq -s -r '[.[] | select(.path == "screenshot" and .step > 0)] | group_by([.task, .run, .step])
  | map(any(.picture)) | unique | map(tostring) | join(",")' "$OUT/steps.jsonl")" true "every screenshot step sends a picture"
# The text loop really ran: some PAP steps send the outline alone (the
# 200-row list is never thin), and those send far fewer bytes.
n="$(jq -c 'select(.path == "pap" and .step > 0 and .picture == false)' "$OUT/steps.jsonl" | wc -l | tr -d ' ')"
[ "$n" -ge 1 ] || { echo "every PAP step sent a picture" >&2; exit 1; }
echo "ok: both_paths_logged_every_task"

# ---- bench_log_holds_no_screen_text
for word in Bluetooth Apply "friend@example.org" "Practice note" Subject Send "Item 150" "Item 0" \
  student Username Password hunter2 Confirm "Practice" "Turn on" "Sign in"; do
  if grep -qF "$word" "$OUT/steps.jsonl"; then
    echo "the bench log holds \"$word\"" >&2
    exit 1
  fi
done
rig_assert_eq "$(jq -r 'keys | join(",")' "$OUT/steps.jsonl" | sort -u)" \
  "act_ms,fallback,idle_stable_ms,idle_wake_ms,model_ms,path,picture,prompt_tokens,read_ms,redact_ms,run,screen_bytes,settle_changes,settle_ms,settle_read_ms,settle_reads,step,task" \
  "every line has the timing fields and nothing else"
echo "ok: bench_log_holds_no_screen_text"

# ---- helper_sampled_working_and_idle
for path in screenshot pap; do
  f="$OUT/helper/$path-settings-bluetooth-1.jsonl"
  n="$(jq -c 'select(.ticks != null)' "$f" | wc -l | tr -d ' ')"
  [ "$n" -ge 3 ] || { echo "$f has $n samples" >&2; cat "$f" >&2; exit 1; }
  f="$OUT/helper/idle-$path.jsonl"
  n="$(jq -c 'select(.ticks != null)' "$f" | wc -l | tr -d ' ')"
  # 5 s at 10 Hz.
  [ "$n" -ge 30 ] || { echo "$f has $n samples" >&2; cat "$f" >&2; exit 1; }
  rig_assert_eq "$(jq -r 'select(.kind == "end") | .reason' "$f")" time "the idle sample ran its time"
  rig_assert_eq "$(jq -r 'select(.ticks != null) | (.tids | type)' "$f" | sort -u)" object \
    "each sample counts switches per thread"
done
grep -F "| Laptop cost (idle) |" "$TMP/report.md" | grep -q "wakeups/s" || { echo "no idle numbers" >&2; exit 1; }
echo "ok: helper_sampled_working_and_idle"

# ---- wait_for_latency_in_a_built_in_app
# Notes (its test build stamps its idle frames) on the PAP path: agentd
# times its wakes from the app's idle frames, and report.py --stage 4 prints
# them against the settles where the helper looked again.
OUT4="$TMP/out4"
# Two runs asked for, one allowed (max_sessions_stops_the_run, below).
"$BENCH/run_bench.sh" --stage 4 --tasks notes-trip --paths pap --runs 2 --max-sessions 1 --model script --idle-s 0 \
  --out "$OUT4" >"$TMP/report4.md" 2>"$TMP/stage4.err" || { cat "$TMP/stage4.err" >&2; exit 1; }
echo "--- stage 4 runs"
cat "$OUT4/runs.jsonl"
echo "--- stage 4 report"
cat "$TMP/report4.md"
rig_assert_eq "$(jq -r '.phase' "$OUT4/runs.jsonl" | sort -u)" Done "each Notes run ends Done"
rig_assert_eq "$(jq -r '.path' "$OUT4/steps.jsonl" | sort -u)" pap "the Notes task runs on the PAP path only"
n="$(jq -c 'select(.step > 0 and .idle_wake_ms != null)' "$OUT4/steps.jsonl" | wc -l | tr -d ' ')"
[ "$n" -ge 2 ] || { echo "$n steps timed a wake from Notes's idle frame" >&2; cat "$OUT4/steps.jsonl" >&2; exit 1; }
bad="$(jq -c 'select(.idle_wake_ms != null and (.idle_wake_ms < 0 or .idle_wake_ms > 10000))' "$OUT4/steps.jsonl" | wc -l | tr -d ' ')"
rig_assert_eq "$bad" 0 "every wake comes after its idle frame, within the settle's bound"
grep -F "| Wait-for latency |" "$TMP/report4.md" | grep -qE 'idle frame (in|before) the wait \([0-9]+\): idle to awake p50 [0-9,]+ / (p95|max) [0-9,]+ ms.*\| report only \|$' \
  || { echo "the stage 4 row has no wait-for latency" >&2; exit 1; }
grep -qF "| Wait-for latency |" "$OUT4/report.md" || { echo "report.md has no stage 4 row" >&2; exit 1; }
if grep -qF "placeholder" "$TMP/report4.md"; then
  echo "the stage 4 report still has a placeholder" >&2
  exit 1
fi
echo "ok: wait_for_latency_in_a_built_in_app"

# ---- max_sessions_stops_the_run
grep -qF "this bench makes 1 sessions (2 planned, --max-sessions 1)" "$TMP/stage4.err" \
  || { echo "no session count before the run" >&2; cat "$TMP/stage4.err" >&2; exit 1; }
grep -qF "stopped at 1 of 2 sessions (--max-sessions 1)" "$TMP/stage4.err" \
  || { echo "it didn't say it stopped" >&2; cat "$TMP/stage4.err" >&2; exit 1; }
rig_assert_eq "$(wc -l <"$OUT4/runs.jsonl" | tr -d ' ')" 1 "one run, not two"
echo "ok: max_sessions_stops_the_run"

echo "pap_bench OK"
