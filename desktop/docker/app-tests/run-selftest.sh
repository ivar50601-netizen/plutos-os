#!/usr/bin/env bash
# Native self-test of run.sh (no Docker, no display): the runner must not hang
# on a test that leaves a background process holding its output, must kill
# a test that overruns its deadline, finds an app's own tests in its folder
# by name, runs them with no names given (the form CI uses), and refuses
# two tests of one name.
#   desktop/docker/app-tests/run-selftest.sh
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
dir="$(mktemp -d "${TMPDIR:-/tmp}/run-selftest.XXXXXX")"
trap 'kill "$(cat "$dir/stray.pid" 2>/dev/null)" 2>/dev/null || true; rm -rf "$dir"' EXIT

cat >"$dir/t_ok.sh" <<'T'
echo fine
T
cat >"$dir/t_bad.sh" <<'T'
echo boom
exit 3
T
cat >"$dir/t_skip.sh" <<'T'
echo "SKIP: no display"
T
# Leaves a daemon holding stdout and stderr, as a rig test's dbus services do.
cat >"$dir/t_stray.sh" <<T
sleep 600 &
echo \$! >"$dir/stray.pid"
echo done
T
cat >"$dir/t_hang.sh" <<'T'
echo started
sleep 600
T
# An app's own test, in its folder (desktop/apps/<dir>/tests).
mkdir -p "$dir/apps/demo/tests"
cat >"$dir/apps/demo/tests/t_demo.sh" <<'T'
echo "demo ok"
T

run() { PIKKO_APP_TESTS_DIR="$dir" PIKKO_APP_TESTS_APPS="$dir/apps" "$HERE/run.sh" "$@" 2>&1; }
assert_has() { grep -q -- "$2" <<<"$1" || { echo "FAIL: expected '$2' in:" >&2; echo "$1" >&2; exit 1; }; }

start=$SECONDS
out="$(run ok skip)" || { echo "$out" >&2; exit 1; }
assert_has "$out" "PASS ok"
assert_has "$out" "SKIP skip no display"
assert_has "$out" "ALL APP TESTS PASSED"

rc=0
out="$(run bad)" || rc=$?
[ "$rc" -ne 0 ] || { echo "FAIL: a failing test passed" >&2; exit 1; }
assert_has "$out" "FAIL bad"
assert_has "$out" "boom"

# A stray background process must neither hang the runner nor survive it.
out="$(run stray)"
assert_has "$out" "PASS stray"
sleep 0.5
if kill -0 "$(cat "$dir/stray.pid")" 2>/dev/null; then
  echo "FAIL: the test's stray process was left running" >&2
  exit 1
fi

# A test that never ends is killed at the deadline.
rc=0
out="$(PIKKO_APP_TEST_TIMEOUT=2 run hang)" || rc=$?
[ "$rc" -ne 0 ] || { echo "FAIL: a hung test passed" >&2; exit 1; }
assert_has "$out" "FAIL hang"
assert_has "$out" "TIMED OUT after 2s"

# An app's own test runs by its name.
out="$(run demo ok)" || { echo "$out" >&2; exit 1; }
assert_has "$out" "PASS demo"
assert_has "$out" "PASS ok"

# No names, the form CI uses: every test runs, the apps' own ones too.
mkdir -p "$dir/only/apps/demo/tests"
cp "$dir/t_ok.sh" "$dir/only/t_ok.sh"
cp "$dir/apps/demo/tests/t_demo.sh" "$dir/only/apps/demo/tests/t_demo.sh"
out="$(PIKKO_APP_TESTS_DIR="$dir/only" PIKKO_APP_TESTS_APPS="$dir/only/apps" "$HERE/run.sh" 2>&1)" || { echo "$out" >&2; exit 1; }
assert_has "$out" "PASS ok"
assert_has "$out" "PASS demo"
assert_has "$out" "ALL APP TESTS PASSED"

# Two tests of one name: the runner refuses to pick one.
mkdir -p "$dir/apps/other/tests"
cp "$dir/t_ok.sh" "$dir/apps/other/tests/t_ok.sh"
rc=0
out="$(run demo)" || rc=$?
[ "$rc" -ne 0 ] || { echo "FAIL: two tests named ok were let through" >&2; exit 1; }
assert_has "$out" "two tests are named ok"

[ $((SECONDS - start)) -lt 60 ] || { echo "FAIL: the self-test was slow" >&2; exit 1; }
echo "run.sh self-test ok"
