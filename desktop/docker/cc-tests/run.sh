#!/usr/bin/env bash
# Runs computer-control tests inside the rig:
#   desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh [--shard K/N] [NAME…]
#   desktop/docker/cc-tests/run.sh --list
# NAME runs t_NAME.sh; with no NAME every t_*.sh runs. --shard K/N runs only
# the part of those that shard.py gives shard K. A test that exits 77
# was skipped: it can't run in this container and says why. Every test runs on the
# trusted-socket layout with the test-hook labwc build; a test that needs
# stock behaviour unsets RIG_LABWC and RIG_TRUSTED itself.
# Each PASS, FAIL or SKIP line ends with the seconds the test took, and a run
# with failures ends with one FAILED: line naming them. --list prints one test
# name per line, with the seconds times.txt expects (? when it has none); it
# only reads file names, so it works on the host, outside the rig.
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE/../../.." || exit 1

if [ "${1:-}" = --list ]; then
  for f in "$HERE"/t_*.sh; do
    [ -e "$f" ] || continue
    f="${f##*/t_}"
    f="${f%.sh}"
    secs="$(sed -n "s/^cc $f \([0-9][0-9]*\)\$/\1/p" "$HERE/times.txt")"
    printf '%s %s\n' "$f" "${secs:-?}"
  done
  exit 0
fi

export RIG_LABWC=/src/os/pikko-labwc/out/test/usr/bin/labwc
export RIG_TRUSTED=1
# The rig has no npm: what embeds the UI (the shell, Plutos Browser) takes the
# prebuilt desktop/ui/dist (desktop/docker/ui-run.sh npm run build:test). Set
# for every test, so a crate built by one test with it is not rebuilt without
# it by the next.
if ! command -v npm >/dev/null 2>&1 && [ -d desktop/ui/dist ]; then
  export PIKKO_UI_DIST="${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}"
fi

shard=""
if [ "${1:-}" = --shard ]; then
  shard="${2:?--shard needs K/N}"
  shift 2
fi

names=("$@")
if [ "${#names[@]}" -eq 0 ]; then
  for f in "$HERE"/t_*.sh; do
    [ -e "$f" ] || continue
    f="${f##*/t_}"
    names+=("${f%.sh}")
  done
fi

if [ -n "$shard" ]; then
  picked="$(python3 "$HERE/shard.py" "${shard%%/*}" "${shard#*/}")" || exit 1
  keep=()
  for name in "${names[@]}"; do
    if [ "$name" = sp1_on_pikko_labwc ]; then
      grep -q '^session ' <<<"$picked" && keep+=("$name")
    elif grep -qx "cc $name" <<<"$picked"; then
      keep+=("$name")
    fi
  done
  names=(${keep[@]+"${keep[@]}"})
  CC_SESSION_TESTS="$(sed -n 's/^session //p' <<<"$picked" | tr '\n' ' ')"
  export CC_SESSION_TESTS
  if [ "${#names[@]}" -eq 0 ]; then
    echo "shard $shard: none of these tests"
    exit 0
  fi
  echo "shard $shard: ${names[*]} (SP1: $CC_SESSION_TESTS)"
fi

# Without the test-hook labwc every test fails with compositor errors that say
# nothing about the cause; say what to run instead.
if [ ! -f "$RIG_LABWC" ] || [ ! -x "$RIG_LABWC" ]; then
  echo "run.sh: $RIG_LABWC is not built: run os/pikko-labwc/build-run.sh --test-hooks on the host" >&2
  exit 2
fi

# A test that hangs fails after this many seconds instead of holding the job
# until CI cancels it. timeout signals the test's whole process group, so the
# rig it started (labwc, buses, windows) goes with it.
limit="${CC_TEST_TIMEOUT:-600}"

failed=0
failed_names=()
for name in "${names[@]}"; do
  if [ ! -f "$HERE/t_$name.sh" ]; then
    echo "FAIL $name (no such test) (0 s)"
    failed=1
    failed_names+=("$name")
    continue
  fi
  # sp1_on_pikko_labwc runs SP1's whole session suite (about 12 minutes on CI).
  this="$limit"
  [ "$name" = sp1_on_pikko_labwc ] && this="${CC_SP1_TIMEOUT:-2400}"
  # pap_bench runs the scripted bench twice (stage 1, then Notes for stage 4,
  # which builds pikko-app first): about 12 minutes on CI.
  [ "$name" = pap_bench ] && this="${CC_PAP_BENCH_TIMEOUT:-1500}"
  # pap_bench_stages builds the PAP programs, then runs stage 3's and 6's
  # quick benches: about 10 minutes on GitHub's own runners.
  [ "$name" = pap_bench_stages ] && this="${CC_PAP_BENCH_STAGES_TIMEOUT:-1500}"
  # browser_mem makes the browser's release build, then opens heavy tabs one
  # by one, ten of them for its budget: 10 to 17 minutes on CI.
  [ "$name" = browser_mem ] && this="${CC_BROWSER_MEM_TIMEOUT:-1800}"
  # Traced into a file (through BASH_ENV, so stderr stays the test's own and only
  # this one shell is traced, on fd 99: the tests use the low ones): a test cut off by the limit has nothing else to say
  # where it was stuck, so the last lines of its trace are printed below.
  trace="${RIG_OUT:-/tmp}/trace-$name.log"
  mkdir -p "$(dirname "$trace")"
  : >"$trace"
  printf '%s\n' 'exec 99>>"$CC_TRACE_FILE"; BASH_XTRACEFD=99; PS4="+ \${BASH_SOURCE##*/}:\$LINENO "; set -x; unset BASH_ENV' >"$trace.env"
  started=$SECONDS
  CC_TRACE_FILE="$trace" BASH_ENV="$trace.env" timeout -k 15 "$this" bash "$HERE/t_$name.sh"
  rc=$?
  took="($((SECONDS - started)) s)"
  if [ "$rc" -eq 0 ]; then
    echo "PASS $name $took"
  elif [ "$rc" -eq 77 ]; then
    # The test can't run in this container (it says why); not a failure.
    echo "SKIP $name $took"
  elif [ "$rc" -eq 124 ] || [ "$rc" -eq 137 ]; then
    echo "FAIL $name (timed out after ${this}s) $took"
    echo "--- last 40 lines of the trace of $name"
    tail -n 40 "$trace" | cut -c1-300
    failed=1
    failed_names+=("$name")
  else
    echo "FAIL $name $took"
    failed=1
    failed_names+=("$name")
  fi
done

if [ "$failed" -ne 0 ]; then
  echo "FAILED: ${failed_names[*]}"
  exit 1
fi
echo "ALL CC TESTS PASSED"
