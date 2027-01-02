#!/usr/bin/env bash
# Runs the session tests in this directory.
#   desktop/docker/session-tests/run.sh [NAME…]
#   desktop/docker/session-tests/run.sh --list
# Each test is t_NAME.sh (run with bash from the repository root). With no
# argument every t_*.sh runs. NAME may also be written t_NAME or t_NAME.sh.
# Prints one line per test, ending with the seconds it took:
#   PASS NAME (12 s)
#   FAIL NAME (12 s)           (the test's output follows, indented)
#   SKIP NAME reason (12 s)    (the test printed a line "SKIP: reason" and exited 0)
# and ends with ALL SESSION TESTS PASSED, or, after a failure, a line
# "FAILED: NAME…" and a non-zero exit. --list prints one test name per line,
# runs nothing and needs no rig.
# PIKKO_SESSION_TESTS_DIR points the runner at another directory (self-tests).
set -uo pipefail

DIR="${PIKKO_SESSION_TESTS_DIR:-$(cd "$(dirname "$0")" && pwd)}"
cd "$(dirname "${BASH_SOURCE[0]}")/../../.." || exit 2

if [ "${1:-}" = --list ]; then
  shopt -s nullglob
  for f in "$DIR"/t_*.sh; do
    n="${f##*/t_}"
    echo "${n%.sh}"
  done
  exit 0
fi

names=()
if [ "$#" -eq 0 ]; then
  shopt -s nullglob
  for f in "$DIR"/t_*.sh; do
    n="${f##*/t_}"
    names+=("${n%.sh}")
  done
  shopt -u nullglob
  if [ "${#names[@]}" -eq 0 ]; then
    echo "run.sh: no tests found in $DIR" >&2
    exit 1
  fi
else
  for n in "$@"; do
    n="${n%.sh}"
    names+=("${n#t_}")
  done
fi

failed=0
failed_names=()
for name in "${names[@]}"; do
  file="$DIR/t_$name.sh"
  if [ ! -f "$file" ]; then
    echo "FAIL $name (0 s)"
    echo "    no such test: $file"
    failed=1
    failed_names+=("$name")
    continue
  fi
  # A test that hangs fails after this many seconds (its whole process group is
  # signalled, so the rig it started goes too) instead of holding the job.
  started=$SECONDS
  out="$(timeout -k 15 "${SESSION_TEST_TIMEOUT:-1200}" bash "$file" 2>&1)"
  rc=$?
  took="($((SECONDS - started)) s)"
  if [ "$rc" -eq 124 ] || [ "$rc" -eq 137 ]; then
    out="$out"$'\n'"timed out after ${SESSION_TEST_TIMEOUT:-1200}s"
  fi
  skip="$(grep -m 1 '^SKIP:' <<<"$out" || true)"
  if [ "$rc" -ne 0 ]; then
    echo "FAIL $name $took"
    printf '    %s\n' "${out//$'\n'/$'\n'    }"
    # The compositor's own words (an abort, a wlroots error) are in its log.
    if [ -s "${RIG_OUT:-/nonexistent}/labwc.log" ]; then
      echo "    --- $RIG_OUT/labwc.log (last 40 lines)"
      tail -n 40 "$RIG_OUT/labwc.log" | sed 's/^/    /'
    fi
    failed=1
    failed_names+=("$name")
  elif [ -n "$skip" ]; then
    reason="${skip#SKIP:}"
    echo "SKIP $name${reason:+ ${reason# }} $took"
  else
    echo "PASS $name $took"
  fi
done

if [ "$failed" -ne 0 ]; then
  echo "FAILED: ${failed_names[*]}"
  exit 1
fi
echo "ALL SESSION TESTS PASSED"
