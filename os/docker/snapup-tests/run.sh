#!/usr/bin/env bash
# Snapshot-update tests (plan Tasks 40, 44). t_prepare needs --privileged. Build role:
#   os/docker/os-run.sh os/docker/snapup-tests/run.sh [t_note ...]
# Unit tests of the crate first, then each script. Prints SNAPUP TESTS OK only when all passed.
set -uo pipefail
[ "${OS_ROLE:-}" = build ] || { echo "FAIL: run through os/docker/os-run.sh (build role)" >&2; exit 1; }
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TESTS=("$@")
[ "${#TESTS[@]}" -gt 0 ] || TESTS=(t_note)
fails=0
cd /src/os || exit 1
echo "[snapup-tests] unit tests"
if cargo test -p pikko-snapup >/tmp/su-unit.log 2>&1; then grep -E "test result" /tmp/su-unit.log; else tail -30 /tmp/su-unit.log; fails=$((fails + 1)); fi
cargo build -p pikko-snapup 2>&1 | tail -2
for t in "${TESTS[@]}"; do
  echo "[snapup-tests] $t"
  bash "$HERE/${t%.sh}.sh" || fails=$((fails + 1))
done
if [ "$fails" = 0 ]; then echo "SNAPUP TESTS OK"; else echo "SNAPUP TESTS RED: $fails failed"; exit 1; fi
