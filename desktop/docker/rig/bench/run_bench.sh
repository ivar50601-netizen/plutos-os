#!/usr/bin/env bash
# The PAP benchmark (Task 7): every task in tasks.json, on each path, each run
# its own `pikko do` session, with the input helper sampled at 10 Hz; then
# report.py prints the table.
#
#   run_bench.sh [--runs 5] [--paths screenshot,pap] [--model cloud|script|local]
#                [--tasks id,id] [--stage N] [--out DIR] [--idle-s 60]
#                [--max-sessions N] [--dry-run]
#                [--allow-rig-cloud --max-sessions N [--vision-model ID]]
#                [--local-model ID [--local-dir DIR]]
#
#   --model script  (the default) the rig and agentd's scripted pretend model
#                   (cc-tests/scripts/bench-<task>-<path>.json): no tokens, no
#                   money; the protocol side's numbers. Inside the rig only:
#                     desktop/docker/rig-run.sh desktop/docker/rig/bench/run_bench.sh
#                   after the cc tests' builds (README.md).
#   --model cloud   the running Plutos session and whatever model its agentd
#                   already uses. It spends real money: never in CI or the rig
#                   (unless --allow-rig-cloud), and only with the founder's yes. This script never reads,
#                   prints or logs a key.
#   --allow-rig-cloud  with --model cloud: the real model, but inside the rig
#                   (a scripted run's setup, agentd on OpenRouter) instead of
#                   a person's session. Only in the rig, never on GitHub's own
#                   runners, and only with --max-sessions. The key comes from
#                   the file rig-run.sh mounts read-only (RIG_MODEL_KEY_FILE);
#                   it goes straight to agentd's in-memory store and is never
#                   printed, logged or written to OUT. It spends real money.
#   --vision-model  with --allow-rig-cloud: the model that reads the screen
#                   (cloud_vision_model; default agentd's default cloud model)
#   --model local   a small model on this computer drives the text loop, with
#                   "This device only" on (the on-device route, Task 38): the
#                   PAP path only, no picture, no cloud, no key, no money.
#                   Inside the rig only. --local-model ID names one of
#                   models/models.json; its file and llama.cpp's server are
#                   in --local-dir (default models/cache), put there with
#                   network by models/fetch.sh. The server listens on the
#                   loopback only, and each call to it is written down in
#                   OUT/calls/.
#   --max-sessions N  stop after N sessions (each run is one `pikko do`
#                   session). The number of sessions is printed before the
#                   first one starts.
#   --dry-run       set everything up, print the plan, and stop before the
#                   first session (no model call)
#   --paths         screenshot (today's loop), pap (the text-first loop), or both
#   --tasks         only these task ids (default: every task up to --stage);
#                   `none` runs no agent task, only the stages' own benches
#   --stage N       run the tasks of stages 1 to N, and print stage N's rows
#                   (stage 4: wait-for latency, from the Notes task; in the
#                   rig it needs the test UI build, `npm run build:test`).
#                   From 3, in the rig, stage3.sh runs too (snapshot time,
#                   ring overflow, invoke round trip); from 6, stage6.sh (the
#                   damage-tile capture's cost). Each writes its own lines
#                   into OUT; see their headers.
#   --out DIR       where everything goes (default bench/out/<time>-<model>)
#   --idle-s S      seconds of the idle sample after each path (0: none)
#
# Each run sets agentd's `[pap]` (text_loop for the path, bench_log,
# bench_task, bench_run) and keeps its other `[pap]` keys. The cloud run
# puts the person's config back when it ends.
#
# A task whose page is app:<name> runs in that built-in app (stage 4,
# Task 30), fresh for each run, on the paths its "paths" list names. In the
# rig its test build stamps its idle frames, so agentd logs the wait-for
# latency; an installed app doesn't, and that row then says no data.
#
# Plutos's own windows reach the helper over plutos_agent_v1, with the
# rights the shell gives them (Task 24). The practice app is not one of
# Plutos's apps: the rig allows it from the start (rig/pap-rights.toml); on
# a laptop its first-use question ("Let Plutos see and use CcPractice?") is
# answered Always the first time it comes, and that run says so.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
cd "$REPO"

usage() {
  sed -n '2,/^set -euo pipefail$/p' "$0" | sed '$d' | grep -v '^# shellcheck' | sed 's/^# \{0,1\}//' >&2
  exit 2
}

runs=5 paths=screenshot,pap model=script tasks="" stage=1 out="" idle_s=60
rig_cloud=0 max_sessions="" vision_model="" dry_run=0 local_model="" local_dir="" paths_given=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --runs) runs="${2:-}"; shift 2 ;;
    --paths) paths="${2:-}"; paths_given=1; shift 2 ;;
    --model) model="${2:-}"; shift 2 ;;
    --tasks) tasks="${2:-}"; shift 2 ;;
    --stage) stage="${2:-}"; shift 2 ;;
    --out) out="${2:-}"; shift 2 ;;
    --idle-s) idle_s="${2:-}"; shift 2 ;;
    --allow-rig-cloud) rig_cloud=1; shift ;;
    --max-sessions) max_sessions="${2:-}"; shift 2 ;;
    --vision-model) vision_model="${2:-}"; shift 2 ;;
    --local-model) local_model="${2:-}"; shift 2 ;;
    --local-dir) local_dir="${2:-}"; shift 2 ;;
    --dry-run) dry_run=1; shift ;;
    -h | --help) usage ;;
    *) echo "run_bench: unknown option $1" >&2; usage ;;
  esac
done
num() { [[ "$1" =~ ^[0-9]+$ ]]; }
# The on-device model reads no pictures: its bench is the PAP path only.
[ "$model" != local ] || [ "$paths_given" = 1 ] || paths=pap
num "$runs" && [ "$runs" -ge 1 ] || { echo "run_bench: --runs takes a number from 1" >&2; exit 2; }
num "$stage" && [ "$stage" -ge 1 ] || { echo "run_bench: --stage takes a stage number" >&2; exit 2; }
num "$idle_s" || { echo "run_bench: --idle-s takes seconds" >&2; exit 2; }
[ -z "$max_sessions" ] || { num "$max_sessions" && [ "$max_sessions" -ge 1 ]; } \
  || { echo "run_bench: --max-sessions takes a number from 1" >&2; exit 2; }
IFS=, read -r -a PATHS <<<"$paths"
[ "${#PATHS[@]}" -gt 0 ] || { echo "run_bench: --paths is empty" >&2; exit 2; }
for p in "${PATHS[@]}"; do
  case "$p" in screenshot | pap) ;; *) echo "run_bench: no path called $p (screenshot, pap)" >&2; exit 2 ;; esac
done

in_container() { [ -e /.dockerenv ] || [ -e /run/.containerenv ]; }
if [ "$model" != local ] && { [ -n "$local_model" ] || [ -n "$local_dir" ]; }; then
  echo "run_bench: --local-model and --local-dir go with --model local" >&2
  exit 2
fi
case "$model" in
  local)
    [ "$rig_cloud" = 0 ] || { echo "run_bench: --allow-rig-cloud goes with --model cloud" >&2; exit 2; }
    [ -z "$vision_model" ] || { echo "run_bench: --vision-model goes with --allow-rig-cloud" >&2; exit 2; }
    [ "$paths" = pap ] || { echo "run_bench: --model local runs the PAP path only (the on-device model reads no pictures)" >&2; exit 2; }
    in_container || { echo "run_bench: --model local runs only inside the rig (desktop/docker/rig-run.sh)" >&2; exit 2; }
    [ -n "$local_model" ] || { echo "run_bench: --model local needs --local-model ID (one of models/models.json)" >&2; exit 2; }
    # LOCAL_FILE<TAB>LOCAL_SHA256 of the model models.json pins.
    LOCAL_PIN="$(python3 -I - "$HERE/models/models.json" "$local_model" <<'PY'
import json, sys
models = json.load(open(sys.argv[1]))["models"]
m = next((m for m in models if m["id"] == sys.argv[2]), None)
if m is None:
    sys.exit(f"run_bench: no on-device model called {sys.argv[2]} (there are: {', '.join(x['id'] for x in models)})")
print(f"{m['file']}\t{m['sha256']}")
PY
)" || exit 2
    : "${local_dir:=$HERE/models/cache}"
    # shellcheck source=../offline/model.lock
    LLAMA_DIR="$(. "$REPO/desktop/docker/rig/offline/model.lock" && echo "$LLAMA_DIR")"
    LOCAL_FILE="$local_dir/${LOCAL_PIN%%$'\t'*}"
    LLAMA_SERVER="$local_dir/$LLAMA_DIR/llama-server"
    [ -f "$LOCAL_FILE" ] && [ -x "$LLAMA_SERVER" ] || {
      echo "run_bench: $local_model isn't in $local_dir: fetch it first with desktop/docker/rig/bench/models/fetch.sh $local_dir $local_model" >&2
      exit 2
    }
    ;;
  script)
    [ "$rig_cloud" = 0 ] || { echo "run_bench: --allow-rig-cloud goes with --model cloud" >&2; exit 2; }
    [ -z "$vision_model" ] || { echo "run_bench: --vision-model goes with --allow-rig-cloud" >&2; exit 2; }
    ;;
  cloud)
    if [ "$rig_cloud" = 1 ]; then
      # The real model in the rig: asked for by name, never on GitHub's own
      # runners (rig-run.sh says which runner it is on, and mounts no key
      # there), and only with a limit on the sessions.
      in_container || { echo "run_bench: --allow-rig-cloud runs only inside the rig (desktop/docker/rig-run.sh)" >&2; exit 2; }
      if [ "${RIG_CI_RUNNER:-}" = github-hosted ] || [ "${RUNNER_ENVIRONMENT:-}" = github-hosted ]; then
        echo "run_bench: --allow-rig-cloud never runs on GitHub's own runners; it spends real money." >&2
        exit 2
      fi
      [ -n "$max_sessions" ] || { echo "run_bench: --allow-rig-cloud needs --max-sessions N, the most sessions it may start" >&2; exit 2; }
      [ -n "${RIG_MODEL_KEY:-}" ] && [ -f "$RIG_MODEL_KEY" ] && [ -r "$RIG_MODEL_KEY" ] && [ -s "$RIG_MODEL_KEY" ] || {
        echo "run_bench: no model key in the rig: start it with RIG_MODEL_KEY_FILE=<file> desktop/docker/rig-run.sh" >&2
        exit 2
      }
      if [ -z "$vision_model" ]; then
        # agentd's own default cloud model (pikko-agent's model.rs).
        vision_model="$(sed -n 's/^pub const DEFAULT_CLOUD_MODEL: &str = "\([^"]*\)";$/\1/p' "$REPO/core/pikko-agent/src/model.rs")"
        [ -n "$vision_model" ] || { echo "run_bench: no default cloud model found; give --vision-model ID" >&2; exit 2; }
      fi
      [[ "$vision_model" =~ ^[A-Za-z0-9._:/-]{1,200}$ ]] || { echo "run_bench: --vision-model takes a model id, such as vendor/model" >&2; exit 2; }
      case "$vision_model" in openrouter/*) echo "run_bench: --vision-model takes one named model, not a router" >&2; exit 2 ;; esac
    else
      [ -z "$vision_model" ] || { echo "run_bench: --vision-model goes with --allow-rig-cloud" >&2; exit 2; }
      # Real tokens cost real money: never on CI, never in the rig unless
      # --allow-rig-cloud asks for it.
      if [ -n "${CI:-}" ] || [ -n "${GITHUB_ACTIONS:-}" ] || in_container; then
        echo "run_bench: --model cloud never runs in CI or in a container; it spends real money. Use --model script here." >&2
        exit 2
      fi
    fi
    ;;
  *) echo "run_bench: --model is cloud, script or local" >&2; exit 2 ;;
esac
# The rig's own setup: the scripted model, the real one in the rig, or the
# on-device one.
in_rig_mode() { [ "$model" = script ] || [ "$rig_cloud" = 1 ] || [ "$model" = local ]; }

# The tasks to run, as id<TAB>page<TAB>goal<TAB>paths lines (paths: the
# paths it runs on, comma-separated).
TASKS_JSON="$HERE/tasks.json"
task_lines() {
  python3 - "$TASKS_JSON" "$tasks" "$stage" <<'PY'
import json, sys
spec, wanted, stage = sys.argv[1], sys.argv[2], int(sys.argv[3])
tasks = json.load(open(spec))["tasks"]
ids = [t["id"] for t in tasks]
if wanted:
    pick = [w for w in wanted.split(",") if w]
    unknown = [w for w in pick if w not in ids]
    if unknown:
        sys.exit(f"run_bench: no task called {', '.join(unknown)} (there are: {', '.join(ids)})")
    tasks = [t for t in tasks if t["id"] in pick]
else:
    tasks = [t for t in tasks if t.get("stage", 1) <= stage]
for t in tasks:
    for k in ("id", "page", "goal"):
        if "\t" in t[k] or "\n" in t[k]:
            sys.exit(f"run_bench: task {t['id']}: {k} has a tab or a line break")
    paths = t.get("paths", ["screenshot", "pap"])
    if not paths or any(p not in ("screenshot", "pap") for p in paths):
        sys.exit(f"run_bench: task {t['id']}: paths are screenshot or pap")
    print(f"{t['id']}\t{t['page']}\t{t['goal']}\t{','.join(paths)}")
PY
}
# The stages' own benches (stage3.sh, stage6.sh), up to --stage, in the rig
# only: they need the test-hook labwc. A new stage's bench goes here.
EXTRAS=()
if [ "$model" = script ]; then
  [ "$stage" -ge 3 ] && EXTRAS+=(stage3)
  [ "$stage" -ge 6 ] && EXTRAS+=(stage6)
fi
no_tasks=0
if [ "$tasks" = none ]; then
  no_tasks=1
  [ "${#EXTRAS[@]}" -gt 0 ] || { echo "run_bench: --tasks none runs only the stages' own benches: give --stage 3 or more, with --model script" >&2; exit 2; }
  TASK_LINES=""
else
  TASK_LINES="$(task_lines)"
  [ -n "$TASK_LINES" ] || { echo "run_bench: no tasks to run" >&2; exit 2; }
fi
# The built-in apps the tasks run in (app:<name> pages).
APPS="$(printf '%s\n' "$TASK_LINES" | cut -f2 | sed -n 's/^app://p' | sort -u | paste -sd' ' -)"
for a in $APPS; do
  case "$a" in notes) ;; *) echo "run_bench: no built-in app task for $a (notes)" >&2; exit 2 ;; esac
done
if [ -n "$APPS" ] && ! in_rig_mode; then
  # An installed app sends no idle stamps, and the person's own notes are
  # never touched: built-in app tasks run in the rig only.
  echo "run_bench: skipping the built-in app tasks ($APPS): they run in the rig only (--model script)" >&2
  TASK_LINES="$(printf '%s\n' "$TASK_LINES" | awk -F '\t' '$2 !~ /^app:/')"
  APPS=""
  [ -n "$TASK_LINES" ] || { echo "run_bench: no tasks to run" >&2; exit 2; }
fi

# The sessions this bench will start: one per run of each task on each path.
planned=0
[ "$no_tasks" = 0 ] || PATHS=()
for p in "${PATHS[@]}"; do
  n="$(printf '%s\n' "$TASK_LINES" | awk -F '\t' -v p="$p" 'index("," $4 ",", "," p ",") > 0' | wc -l)"
  planned=$((planned + n * runs))
done
[ "$planned" -gt 0 ] || [ "$no_tasks" = 1 ] || { echo "run_bench: no tasks run on --paths $paths" >&2; exit 2; }
will="$planned"
if [ -n "$max_sessions" ] && [ "$max_sessions" -lt "$will" ]; then will="$max_sessions"; fi
if [ "$model" = local ]; then
  echo "run_bench: this bench makes $will sessions ($planned planned${max_sessions:+, --max-sessions $max_sessions}) on the on-device model $local_model; no network, no cost" >&2
elif [ "$model" = cloud ]; then
  echo "run_bench: this bench makes $will real model sessions ($planned planned${max_sessions:+, --max-sessions $max_sessions}); each session is several paid model calls" >&2
else
  echo "run_bench: this bench makes $will sessions ($planned planned${max_sessions:+, --max-sessions $max_sessions}) with the scripted model" >&2
fi

if [ -z "$out" ]; then
  out="$HERE/out/$(date -u +%Y%m%d-%H%M%S)-$model"
fi
mkdir -p "$out"
OUT="$(cd "$out" && pwd)"
if [ -s "$OUT/steps.jsonl" ] || [ -s "$OUT/runs.jsonl" ]; then
  echo "run_bench: $OUT already holds a bench; give another --out" >&2
  exit 2
fi
mkdir -p "$OUT/helper"
chmod 700 "$OUT"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/pap-bench.XXXXXX")"
RUN_TIMEOUT="${PAP_BENCH_RUN_TIMEOUT:-240}"
# A small model on a few cores takes seconds a step.
[ "$model" != local ] || RUN_TIMEOUT="${PAP_BENCH_RUN_TIMEOUT:-900}"
END_PHASES="Done HandedOver GaveUp Stopped LimitReached"
SCRIPTS="$REPO/desktop/docker/cc-tests/scripts"
PRACTICE="$REPO/desktop/docker/rig/practice/practice_app.py"

# shellcheck source=../../cc-tests/lib.sh
. "$REPO/desktop/docker/cc-tests/lib.sh"

PAGE_PID="" SAMPLER_PID="" AGENTD_PID="" CONFIG="" CONFIG_BACKUP=""
CC_WATCH_PID="" APP_PID="" SERVER_PID="" PROXY_PID=""
stop_pid() { [ -z "$1" ] || { kill "$1" 2>/dev/null || true; wait "$1" 2>/dev/null || true; }; }
cleanup() {
  stop_pid "$SAMPLER_PID"
  stop_pid "$CC_WATCH_PID"
  stop_pid "$PAGE_PID"
  stop_pid "$APP_PID"
  if in_rig_mode; then
    stop_pid "$AGENTD_PID"
    stop_pid "$PROXY_PID"
    stop_pid "$SERVER_PID"
    rig_down 2>/dev/null || true
    [ "$rig_cloud" = 0 ] || key_sweep
  elif [ -n "$CONFIG_BACKUP" ]; then
    # The person's own config, as it was.
    if [ -s "$CONFIG_BACKUP" ] || [ -e "$CONFIG_BACKUP.had" ]; then
      cp "$CONFIG_BACKUP" "$CONFIG"
    else
      rm -f "$CONFIG"
    fi
  fi
  rm -rf "$TMP"
}
# key_sweep: with the real model in the rig, no file the bench leaves may
# hold the key. A file that does is removed, and only its name is said.
key_sweep() {
  python3 -I - "$RIG_MODEL_KEY" "$OUT" "${RIG_OUT:-}" <<'PY' || true
import os, sys
key = open(sys.argv[1], "rb").read().strip()
if len(key) < 8:
    sys.exit(0)
for top in sys.argv[2:]:
    if not top or not os.path.isdir(top):
        continue
    for root, _, files in os.walk(top):
        for f in files:
            path = os.path.join(root, f)
            try:
                with open(path, "rb") as fh:
                    hit = key in fh.read()
            except OSError:
                continue
            if hit:
                os.remove(path)
                print(f"run_bench: removed {path}: it held the model key", file=sys.stderr)
PY
}
trap cleanup EXIT
# Ctrl-C or a kill still puts the person's config back (EXIT runs cleanup).
trap 'exit 130' INT
trap 'exit 143' TERM

# ---------------------------------------------------------------- setup

if [ "$no_tasks" = 1 ]; then
  # Only the stages' own benches: each sets up its own rig.
  CONFIG=/nonexistent
elif in_rig_mode; then
  : "${RIG_LABWC:=/src/os/pikko-labwc/out/test/usr/bin/labwc}"
  export RIG_LABWC RIG_TRUSTED=1
  [ -x "$RIG_LABWC" ] || {
    echo "run_bench: no test-hook labwc at $RIG_LABWC: run inside the rig after os/pikko-labwc/build-run.sh --test-hooks" >&2
    exit 1
  }
  # shellcheck source=../rig.sh
  . "$REPO/desktop/docker/rig/rig.sh"
  # shellcheck source=../../session-tests/shell.sh
  . "$REPO/desktop/docker/session-tests/shell.sh"
  shell_build
  cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli
  # The test-hook helper reads the practice app's unit from the rig's
  # cgroups folder (the rig has no systemd): a window in no unit is never
  # read (Task 41 ruling).
  cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins
  cargo build --quiet --manifest-path core/Cargo.toml -p agentd --features test-hooks
  PIKKO="$REPO/core/target/debug/pikko"
  AGENTD_BIN="$REPO/core/target/debug/agentd"
  export GTK_A11Y=atspi
  # The helper logs each AT-SPI read's counts (never names) to agentd.log.
  export PIKKO_ATSPI_STATS=1
  if [ -n "$APPS" ]; then
    # Built-in apps as t_pap_offline.sh runs Notes: each in its own unit,
    # read over its ring, its test build (which stamps its idle frames).
    # shellcheck source=../../cc-tests/pap_lib.sh
    . "$REPO/desktop/docker/cc-tests/pap_lib.sh"
    # shellcheck source=../../app-tests/apphost.sh
    . "$REPO/desktop/docker/app-tests/apphost.sh"
    pap_build "$TMP/pap"
    app_build
    APP_BIN="$(pap_app_bin "$APP_BIN")"
  fi
  rig_up --trusted --outputs 1
  export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
  mkdir -p "$HOME"
  echo '[]' >"$TMP/pw-dump.json"
  export PIKKO_PW_DUMP="$TMP/pw-dump.json"
  shell_start
  if [ -n "$APPS" ]; then
    pap_admin_up
    for a in $APPS; do
      pap_grant "org.pikkoos.${a^}" 7 # see, see text, act
    done
  fi
  # agentd --fake-system keeps its config beside its socket.
  CONFIG="$XDG_RUNTIME_DIR/pikko/config.toml"
  mkdir -p "$(dirname "$CONFIG")"
  "$PIKKO" screen-access on >/dev/null
  if [ "$rig_cloud" = 1 ]; then
    # agentd's debug build would send the key wherever PIKKO_CLOUD_URL says:
    # here it goes to agentd's own cloud address only.
    unset PIKKO_CLOUD_URL
    # The model that reads the screen, in this run's own models.toml.
    "$PIKKO" models set cloud_vision_model "$vision_model" >/dev/null
  fi
  if [ "$model" = local ]; then
    # The cores the rig may use (RIG_CPUS: cgroup cpu.max), at most 8.
    LOCAL_THREADS="$(awk '$1 != "max" { n = int($1 / $2) } END { print (n >= 1 ? n : 0) }' /sys/fs/cgroup/cpu.max 2>/dev/null || echo 0)"
    [ "$LOCAL_THREADS" -ge 1 ] || LOCAL_THREADS="$(nproc)"
    [ "$LOCAL_THREADS" -le 8 ] || LOCAL_THREADS=8
    LOCAL_CTX="${PAP_BENCH_LOCAL_CTX:-12288}"
    mkdir -p "$OUT/calls"
    python3 -I "$REPO/desktop/docker/rig/offline/record_proxy.py" 11434 11435 "$TMP/calls.jsonl" >>"$OUT/llama-server.log" 2>&1 &
    PROXY_PID=$!
    "$PIKKO" models set local_agent_model "$local_model" >/dev/null
  fi
else
  PIKKO="${PIKKO:-$(command -v pikko || true)}"
  [ -n "$PIKKO" ] || { echo "run_bench: no pikko on PATH (set PIKKO=/path/to/pikko)" >&2; exit 1; }
  [ -S "${XDG_RUNTIME_DIR:-/nonexistent}/pikko/agentd.sock" ] || {
    echo "run_bench: agentd isn't running in this session; start Plutos's assistant first" >&2
    exit 1
  }
  AGENTD_PID="$(pgrep -n -x -u "$(id -u)" agentd || true)"
  CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/pikko/config.toml"
  mkdir -p "$(dirname "$CONFIG")"
  CONFIG_BACKUP="$TMP/config.toml.orig"
  if [ -e "$CONFIG" ]; then
    cp -p "$CONFIG" "$CONFIG_BACKUP"
    : >"$CONFIG_BACKUP.had"
  else
    : >"$CONFIG_BACKUP"
  fi
  echo "run_bench: your config.toml is saved at $CONFIG_BACKUP until the bench ends" >&2
fi
export PIKKO

# meta.json: how this bench ran (no names, no keys).
python3 - "$OUT/meta.json" "$model" "$runs" "$paths" "$stage" "$idle_s" "$CONFIG" "$(printf '%s\n' "$TASK_LINES" | cut -f1 | paste -sd, -)" \
  "$rig_cloud" "$vision_model" "$max_sessions" "${CARGO_PROFILE_DEV_OPT_LEVEL:-0}" "${EXTRAS[*]:-}" \
  "$local_model" "${LOCAL_PIN:-}" "${LOCAL_THREADS:-}" "${LOCAL_CTX:-}" <<'PY'
import datetime, json, re, sys
(out, model, runs, paths, stage, idle, config, tasks, rig_cloud, vision, max_sessions, opt, extras,
 local, local_pin, local_threads, local_ctx) = sys.argv[1:]
cpu = mem = None
try:
    for line in open("/proc/cpuinfo"):
        if line.startswith("model name"):
            cpu = line.split(":", 1)[1].strip()
            break
    for line in open("/proc/meminfo"):
        if line.startswith("MemTotal:"):
            mem = round(int(line.split()[1]) / 1024 / 1024, 1)
except OSError:
    pass
kept = []
try:
    inside = False
    for line in open(config):
        s = line.strip()
        if s.startswith("["):
            inside = bool(re.match(r"\[\s*pap\s*\]", s))
        elif inside and "=" in s and not s.startswith("#"):
            key = s.split("=", 1)[0].strip()
            if key not in ("text_loop", "bench_log", "bench_task", "bench_run"):
                kept.append(s)
except OSError:
    pass
machine = ", ".join(x for x in (cpu, f"{mem} GB RAM" if mem else None) if x)
meta = {"model": model, "runs": int(runs), "paths": paths.split(","), "stage": int(stage),
        "idle_s": int(idle), "tasks": [t for t in tasks.split(",") if t], "pap_tuning": kept,
        "build": f"cargo dev profile, opt-level {opt}", "extras": extras.split(),
        "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC"),
        "machine": machine}
if rig_cloud == "1":
    meta["where"] = "rig"
    meta["vision_model"] = vision
if max_sessions:
    meta["max_sessions"] = int(max_sessions)
if model == "local":
    meta["where"] = "rig"
    meta["local_model"] = local
    meta["local_file"], meta["local_sha256"] = local_pin.split("\t")
    meta["local_threads"] = int(local_threads)
    meta["local_ctx"] = int(local_ctx)
json.dump(meta, open(out, "w"), indent=1)
PY

# ---------------------------------------------------------------- one run

# set_pap PATH TASK RUN: agentd's [pap] for one run; its other [pap] keys stay.
set_pap() {
  local text_loop=false
  [ "$1" = pap ] && text_loop=true
  python3 - "$CONFIG" "$text_loop" "$OUT/steps.jsonl" "$2" "$3" <<'PY'
import json, os, re, sys
path, text_loop, log, task, run = sys.argv[1:]
ours = ("text_loop", "bench_log", "bench_task", "bench_run")
try:
    lines = open(path).read().splitlines()
except FileNotFoundError:
    lines = []
rest, kept, inside = [], [], False
for line in lines:
    s = line.strip()
    if s.startswith("["):
        inside = bool(re.match(r"\[\s*pap\s*\]", s))
        if inside:
            continue
    if inside:
        key = s.split("=", 1)[0].strip() if "=" in s else ""
        if s and not s.startswith("#") and key not in ours:
            kept.append(line)
        continue
    rest.append(line)
body = "\n".join(rest).rstrip("\n")
pap = ["[pap]", f"text_loop = {text_loop}", f"bench_log = {json.dumps(log)}",
       f"bench_task = {json.dumps(task)}", f"bench_run = {int(run)}"] + kept
text = (body + "\n\n" if body else "") + "\n".join(pap) + "\n"
tmp = path + ".bench-tmp"
with open(tmp, "w") as f:
    f.write(text)
os.replace(tmp, path)
PY
}

phase_of() { # EVENTS: the last session phase (Done, HandedOver, ...)
  python3 - "$1" <<'PY'
import json, sys
phase = ""
try:
    for line in open(sys.argv[1]):
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if e.get("type") == "session":
            p = (e.get("data") or {}).get("phase") or ""
            phase = "".join(w[:1].upper() + w[1:] for w in p.split("_"))
except OSError:
    pass
print(phase)
PY
}

wants_yes() { # TASK QUESTION: 0 when tasks.json's approve words are all in it
  python3 - "$TASKS_JSON" "$1" "$2" <<'PY'
import json, sys
spec, task, question = sys.argv[1:]
t = next(t for t in json.load(open(spec))["tasks"] if t["id"] == task)
words = t.get("approve") or []
sys.exit(0 if words and all(w in question for w in words) else 1)
PY
}

record() { # TASK PATH RUN PHASE SECS QUESTIONS: judge the run, add it to runs.jsonl
  python3 - "$TASKS_JSON" "$TMP/practice.log" "$OUT/runs.jsonl" "$END_PHASES" "$@" <<'PY'
import fnmatch, json, sys
spec, log, runs, ends, task, path, run, phase, secs, asked = sys.argv[1:]
t = next(t for t in json.load(open(spec))["tasks"] if t["id"] == task)
ok = t["success"]
try:
    lines = [l.rstrip("\n") for l in open(log)]
except OSError:
    lines = []
seen = lambda pat: any(fnmatch.fnmatchcase(l, pat) for l in lines)
missing = [m for m in ok.get("must", []) if not seen(m)]
unwanted = [m for m in ok.get("must_not", []) if seen(m)]
ended = phase in ends.split()
end_ok = ok.get("end") is None or phase == ok["end"]
line = {"task": task, "path": path, "run": int(run), "phase": phase or "None",
        "success": ended and end_ok and not missing and not unwanted,
        "missing": missing, "unwanted": unwanted, "secs": round(float(secs), 1),
        "questions": int(asked)}
with open(runs, "a") as f:
    f.write(json.dumps(line) + "\n")
print(f"run_bench: {path} {task} run {run}: {line['phase']}, "
      f"{'success' if line['success'] else 'failed'}"
      + (f" (missing {', '.join(missing)})" if missing else "")
      + (f" (unwanted {', '.join(unwanted)})" if unwanted else ""), file=sys.stderr)
PY
}

start_agentd() { # SCRIPT DUMP: a fresh scripted agentd (the script mode)
  stop_pid "$AGENTD_PID"
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  # The helper outlives a session long enough for the idle sample.
  PIKKO_CC_IDLE_CLOSE_MS="$(((idle_s + 60) * 1000))" "$AGENTD_BIN" --fake-system --fake-cloud \
    --fake-vision-script "$1" --fake-vision-dump "$2" \
    --fake-vision-text "(pretend description)" >>"$OUT/agentd.log" 2>&1 &
  AGENTD_PID=$!
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || { echo "run_bench: agentd did not start" >&2; exit 1; }
  rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
}

start_agentd_cloud() { # a fresh agentd on the real model (--allow-rig-cloud)
  stop_pid "$AGENTD_PID"
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  # The fake system (no real commands, a pretend home), with no pretend
  # model: the screen is read by the cloud model in models.toml.
  PIKKO_CC_IDLE_CLOSE_MS="$(((idle_s + 60) * 1000))" "$AGENTD_BIN" --fake-system >>"$OUT/agentd.log" 2>&1 &
  AGENTD_PID=$!
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || { echo "run_bench: agentd did not start" >&2; exit 1; }
  rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
  "$PIKKO" device-only off >/dev/null
  # The key, from the rig's copy straight to agentd's in-memory store: never
  # in an argument, the environment, a log or OUT.
  python3 -I - "$RIG_MODEL_KEY" <<'PY'
import json, os, socket, sys
with open(sys.argv[1], encoding="utf-8") as f:
    msg = json.dumps({"type": "set_cloud_key", "key": f.read().strip()}) + "\n"
s = socket.socket(socket.AF_UNIX)
s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], "pikko", "agentd.sock"))
s.sendall(msg.encode())
del msg
buf = b""
while b"\n" not in buf:
    data = s.recv(65536)
    if not data:
        break
    buf += data
try:
    kind = json.loads(buf.split(b"\n", 1)[0]).get("type")
except ValueError:
    kind = None
if kind != "done":
    sys.exit(f"run_bench: agentd did not take the model key (it answered {kind})")
PY
  # Ready for the cloud: a key, and "This device only" off.
  python3 -I - <<'PY'
import json, os, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], "pikko", "agentd.sock"))
s.sendall(b'{"type":"status"}\n')
buf = b""
while b"\n" not in buf:
    data = s.recv(65536)
    if not data:
        break
    buf += data
st = json.loads(buf.split(b"\n", 1)[0]).get("data") or {}
if not st.get("cloud_configured") or st.get("device_only"):
    sys.exit(f"run_bench: agentd isn't ready for the cloud (key: {bool(st.get('cloud_configured'))}, this device only: {st.get('device_only')})")
PY
}

# start_local_server: the model's server on this computer's loopback, behind
# record_proxy.py (also loopback) at agentd's on-device address, which writes
# each call down. Thinking is off: a step's answer is one tool call. The
# server's own cache of past prompts in memory is off (--cache-ram 0, where
# this build has it): it grows with every step and doesn't fit the rig.
start_local_server() {
  local extra=()
  if LD_LIBRARY_PATH="$(dirname "$LLAMA_SERVER")" "$LLAMA_SERVER" --help 2>&1 | grep -q -- '--cache-ram'; then
    extra=(--cache-ram 0)
  fi
  LD_LIBRARY_PATH="$(dirname "$LLAMA_SERVER")" "$LLAMA_SERVER" -m "$LOCAL_FILE" --alias "$local_model" \
    --host 127.0.0.1 --port 11435 --jinja --reasoning off -c "$LOCAL_CTX" -np 1 \
    -t "$LOCAL_THREADS" --no-ui --offline ${extra[@]+"${extra[@]}"} >>"$OUT/llama-server.log" 2>&1 &
  SERVER_PID=$!
  rig_wait 'python3 -I -c "import urllib.request,sys; sys.exit(0 if urllib.request.urlopen(\"http://127.0.0.1:11434/health\", timeout=2).status == 200 else 1)" 2>/dev/null' 300 || {
    tail -n 20 "$OUT/llama-server.log" >&2
    echo "run_bench: the on-device model's server did not come up" >&2
    exit 1
  }
}

# server_memory TASK RUN: the server's peak memory so far (VmHWM) and the
# rig's (cgroup memory.peak), in MB, one line in OUT/memory.jsonl.
server_memory() {
  python3 -I - "$SERVER_PID" "$1" "$2" >>"$OUT/memory.jsonl" <<'PY'
import json, sys
pid, task, run = sys.argv[1:]
def kb(path, key):
    try:
        for line in open(path):
            if line.startswith(key):
                return int(line.split()[1])
    except OSError:
        return None
hwm = kb(f"/proc/{pid}/status", "VmHWM:")
try:
    peak = int(open("/sys/fs/cgroup/memory.peak").read()) // (1 << 20)
except (OSError, ValueError):
    peak = None
print(json.dumps({"task": task, "run": int(run), "server_peak_mb": hwm // 1024 if hwm else None, "rig_peak_mb": peak}))
PY
}

start_agentd_local() { # a fresh agentd on the on-device model, "This device only" on
  stop_pid "$AGENTD_PID"
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  # The fake system (no real commands, a pretend home) and the fake cloud:
  # a call to the cloud fails, so none can be made.
  PIKKO_CC_IDLE_CLOSE_MS="$(((idle_s + 60) * 1000))" "$AGENTD_BIN" --fake-system --fake-cloud >>"$OUT/agentd.log" 2>&1 &
  AGENTD_PID=$!
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || { echo "run_bench: agentd did not start" >&2; exit 1; }
  rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
  "$PIKKO" device-only on >/dev/null
}

secs_now() { python3 -c 'import time; print(time.monotonic())'; }

# The practice app's first-use question (Task 24), as `pikko pending` shows
# it: the app has no desktop entry, so it is named by its id's last part.
PRACTICE_QUESTION="Let Plutos see and use CcPractice?"
practice_first_use() { # PENDING_TEXT: 0 when the first question is it
  local first
  first="$(printf '%s\n' "$1" | head -n 1)"
  # `pikko pending` prints `<id>  <summary>`.
  [ "${first#*  }" = "$PRACTICE_QUESTION" ]
}

app_rings() { pap_hook "pap count" | jq '.live - .shell'; }

app_down() { # the built-in app, if one runs, and its ring
  [ -n "$APP_PID" ] || return 0
  stop_pid "$APP_PID"
  APP_PID=""
  rig_wait '[ "$(app_rings)" = 0 ]' 20 || echo "run_bench: the app's ring stayed after it ended" >&2
}

app_up() { # APP: the built-in app, fresh, with none of its own documents
  app_down
  rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/pikko/$1"
  APP_PAGE="" app_start "$1"
  rig_wait '[ "$(app_rings)" = 1 ]' 30 || { echo "run_bench: $1 has no ring: $(pap_hook "pap count")" >&2; exit 1; }
  sleep 1 # its first tree is in by then
}

run_one() { # TASK PAGE GOAL PATH RUN
  local task="$1" page="$2" goal="$3" path="$4" run="$5"
  local events="$TMP/events.jsonl" phase="" asked=0 rc=0 t0 id question
  : >"$TMP/practice.log"
  set_pap "$path" "$task" "$run"
  if [[ "$page" == app:* ]]; then
    app_up "${page#app:}"
  else
    python3 "$PRACTICE" --page "$page" --log "$TMP/practice.log" >"$TMP/page.out" 2>&1 &
    PAGE_PID=$!
    local tries=300
    until grep -q '^ready' "$TMP/page.out" 2>/dev/null; do
      tries=$((tries - 1))
      [ "$tries" -gt 0 ] || { cat "$TMP/page.out" >&2; echo "run_bench: the $page page did not start" >&2; exit 1; }
      sleep 0.1
    done
    sleep 1 # its accessibility tree is read by then
  fi
  if [ "$model" = script ]; then
    # What the pretend model saw last (practice-app text only), for debugging a script.
    start_agentd "$SCRIPTS/bench-$task-$path.json" "$OUT/dump/$path-$task-$run"
  elif [ "$rig_cloud" = 1 ]; then
    start_agentd_cloud
  elif [ "$model" = local ]; then
    start_agentd_local
    : >"$TMP/calls.jsonl"
  fi
  cc_watch "$events"
  t0="$(secs_now)"
  local said
  said="$("$PIKKO" "do" "$goal" 2>&1)" || rc=$?
  if [ "$rc" -eq 3 ] && cc_answer_start "$said" >/dev/null; then
    python3 "$HERE/sample_helper.py" --name pikko-input-helper ${AGENTD_PID:+--parent "$AGENTD_PID"} \
      --out "$OUT/helper/$path-$task-$run.jsonl" --wait 20 &
    SAMPLER_PID=$!
    local deadline=$(($(date +%s) + RUN_TIMEOUT))
    while :; do
      phase="$(phase_of "$events")"
      case " $END_PHASES " in *" $phase "*) break ;; esac
      if [ "$(date +%s)" -ge "$deadline" ]; then
        "$PIKKO" stop >/dev/null 2>&1 || true
        phase=Timeout
        break
      fi
      id="$("$PIKKO" pending --ids 2>/dev/null | head -n 1 || true)"
      if [ -n "$id" ]; then
        question="$("$PIKKO" pending 2>/dev/null || true)"
        if practice_first_use "$question"; then
          # The practice app's first-use question (a laptop's first bench):
          # allowed for good, so later runs read it as text. Not one of the
          # task's questions.
          echo "run_bench: $path $task run $run: answered Always to \"$PRACTICE_QUESTION\"; this run's first steps used pictures" >&2
          "$PIKKO" approve --always "$id" >/dev/null 2>&1 || true
          sleep 1
          continue
        fi
        asked=$((asked + 1))
        if wants_yes "$task" "$question"; then
          "$PIKKO" approve "$id" >/dev/null 2>&1 || true
        else
          "$PIKKO" decline "$id" >/dev/null 2>&1 || true
        fi
      fi
      sleep 1 # 1 Hz: the bench's own polling stays out of the numbers
    done
    stop_pid "$SAMPLER_PID"
    SAMPLER_PID=""
  else
    echo "run_bench: pikko do didn't ask to start (exit $rc)" >&2
    phase=NotStarted
  fi
  if [ "$model" = local ]; then
    if kill -0 "$SERVER_PID" 2>/dev/null; then
      server_memory "$task" "$run"
    else
      # The run measured a missing server, not the model: it says so, and
      # the next run gets a fresh server.
      echo "run_bench: $path $task run $run: the on-device model's server stopped (llama-server.log); started again" >&2
      phase=ServerStopped
      wait "$SERVER_PID" 2>/dev/null || true
      start_local_server
    fi
  fi
  # The practice app's lines (labels only, never values), for each run.
  mkdir -p "$OUT/practice"
  cp "$TMP/practice.log" "$OUT/practice/$path-$task-$run.log"
  record "$task" "$path" "$run" "$phase" "$(python3 -c "import time; print(time.monotonic() - $t0)")" "$asked"
  if [ "$model" = local ]; then
    # The on-device model's calls in this run: what it was shown and answered.
    cp "$TMP/calls.jsonl" "$OUT/calls/$task-$run.jsonl"
  fi
  stop_pid "$CC_WATCH_PID"
  CC_WATCH_PID=""
  stop_pid "$PAGE_PID"
  PAGE_PID=""
  app_down
}

idle_sample() { # PATH: the helper with no session, for --idle-s seconds
  [ "$idle_s" -gt 0 ] || return 0
  sleep 1
  python3 "$HERE/sample_helper.py" --name pikko-input-helper ${AGENTD_PID:+--parent "$AGENTD_PID"} \
    --out "$OUT/helper/idle-$1.jsonl" --seconds "$idle_s" --wait 2
}

# ---------------------------------------------------------------- the runs

[ "$model" != local ] || start_local_server

if [ "$dry_run" = 1 ]; then
  if [ "$rig_cloud" = 1 ]; then
    # The whole setup, the key included, and no session: no model call.
    start_agentd_cloud
    echo "run_bench: dry run: agentd has the key and the cloud vision model $vision_model" >&2
  fi
  if [ "$model" = local ]; then
    start_agentd_local
    echo "run_bench: dry run: the on-device model $local_model answers on the loopback ($LOCAL_THREADS threads)" >&2
  fi
  echo "run_bench: dry run: $will sessions would start; none did" >&2
  exit 0
fi

sessions=0
for path in "${PATHS[@]}"; do
  while IFS=$'\t' read -r task page goal on; do
    case ",$on," in *",$path,"*) ;; *) continue ;; esac
    for ((run = 1; run <= runs; run++)); do
      if [ -n "$max_sessions" ] && [ "$sessions" -ge "$max_sessions" ]; then
        break 3
      fi
      sessions=$((sessions + 1))
      run_one "$task" "$page" "$goal" "$path" "$run"
    done
  done <<<"$TASK_LINES"
  idle_sample "$path"
done
if [ "$sessions" -lt "$planned" ]; then
  echo "run_bench: stopped at $sessions of $planned sessions (--max-sessions $max_sessions)" >&2
fi

# The stages' own benches, each with a rig of its own: the tasks' rig goes
# first. A bench that fails says so; the report says what is missing.
if [ "${#EXTRAS[@]}" -gt 0 ]; then
  stop_pid "$AGENTD_PID"
  AGENTD_PID=""
  rig_down 2>/dev/null || true
  for x in "${EXTRAS[@]}"; do
    echo "run_bench: $x" >&2
    "$HERE/$x.sh" --out "$OUT" ${PAP_BENCH_QUICK:+--quick} || echo "run_bench: $x.sh failed (exit $?)" >&2
  done
fi

python3 "$HERE/report.py" "$OUT" --stage "$stage" | tee "$OUT/report.md"
# One line per task and path, beside the table (not part of it).
python3 "$HERE/report.py" "$OUT" --per-task >"$OUT/per-task.md"
echo >&2
cat "$OUT/per-task.md" >&2
echo "run_bench: everything is in $OUT (per task: per-task.md)" >&2
