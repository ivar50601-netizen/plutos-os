#!/usr/bin/env bash
# Checks that run.sh refuses a test name it doesn't have before building anything.
# Needs only bash, no Docker:
#   bash os/docker/image-tests/names-test.sh
# Not a t_*.sh file, so run.sh never runs it as an image test.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fails=0
fail() { echo "FAIL: $*"; fails=$((fails + 1)); }

# Run run.sh outside the build role, so a name that passes the check stops at the role
# check (exit 1) and nothing is ever built.
run() { env -u OS_ROLE bash "$HERE/run.sh" "$@" 2>&1; }

for bad in t_nope t_sizes t_size.sh ../lib lib "" "t_packages t_identity"; do
  out="$(run "$bad")"
  rc=$?
  [ "$rc" = 2 ] || fail "'$bad': exit $rc, expected 2"
  case "$out" in *"t_packages"*"t_size"*) ;; *) fail "'$bad': the valid names are not listed: $out" ;; esac
  case "$out" in *"build role"*) fail "'$bad': got past the name check: $out" ;; esac
done

# A test that runs in two halves (its usage line says --both) can't be run from here: refused
# before the build, with the command that does run it, and not offered in the list of names.
halves=0
for both in "$HERE"/t_*.sh; do
  grep -q -- '--both' "$both" || continue
  halves=$((halves + 1))
  t="$(basename "$both" .sh)"
  out="$(run "$t")"
  rc=$?
  [ "$rc" = 2 ] || fail "'$t' (two halves): exit $rc, expected 2"
  case "$out" in *"--both os/docker/image-tests/$t.sh"*) ;; *) fail "'$t': the --both command is not given: $out" ;; esac
  case "$out" in *"build role"*) fail "'$t': got past the name check: $out" ;; esac
  out="$(run t_nope)"
  case "$out" in *"  $t"*) fail "'$t' is offered as a name to pass here: $out" ;; esac
done
[ "$halves" -gt 0 ] || fail "no two-half test found, so the check above checked nothing"

# One bad name among good ones is still refused.
out="$(run t_packages t_nope t_size)"
rc=$?
[ "$rc" = 2 ] || fail "good + bad: exit $rc, expected 2"
case "$out" in *t_nope*) ;; *) fail "good + bad: the unknown name is not named: $out" ;; esac

# Good names, and no names (the default list), go on to the next check as before.
for good in "t_size" "t_packages t_identity t_size t_trim t_live_medium" ""; do
  # shellcheck disable=SC2086 # split the list into names on purpose
  out="$(if [ -z "$good" ]; then run; else run $good; fi)"
  rc=$?
  [ "$rc" = 1 ] || fail "'$good': exit $rc, expected 1 (the build-role check)"
  case "$out" in *"build role"*) ;; *) fail "'$good': did not reach the build-role check: $out" ;; esac
done

if [ "$fails" = 0 ]; then echo "IMAGE TEST NAMES OK"; else echo "IMAGE TEST NAMES RED: $fails failed"; exit 1; fi
