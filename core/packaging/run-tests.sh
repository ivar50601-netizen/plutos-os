#!/bin/sh
# Runs the checks of the packaging scripts: shellcheck on them, then every
# test that ci.yml's packaging-scripts job runs, in the same order. Stops at
# the first failure and names it.
#   sh core/packaging/run-tests.sh          runs them, from anywhere
#   sh core/packaging/run-tests.sh --list   prints what it would run
# Needs Ubuntu with shellcheck, apt-utils, dpkg-dev, gnupg, jq, curl and
# python3. tools/full-test.sh packaging-scripts runs it in an ubuntu:26.04
# container that has them.
set -eu
cd "$(dirname "$0")/../.."

# The tests, in the order ci.yml runs them.
TESTS="core/packaging/brew/bump-formula-test.sh
core/packaging/brew/verify-formula-test.sh
core/packaging/release/check-tag-test.sh
core/packaging/release/phase-percent-test.sh
core/packaging/release/phase-packages-test.sh
core/packaging/release/build-apt-site-test.sh
core/packaging/release/phase-fetch-test.sh
core/packaging/release/testing-channel-test.sh
core/packaging/release/workflow-test.sh"
# Tests that are not run here, each with where it does run.
# apt-phasing-test.sh needs the OS rig's apt: tools/full-test.sh packaging-scripts
# runs it with os/docker/os-run.sh core/packaging/release/apt-phasing-test.sh
NOT_HERE="core/packaging/release/apt-phasing-test.sh"

# A new test is either in one of the two lists or this fails, so a test can't
# be added without being run.
for t in core/packaging/brew/*-test.sh core/packaging/release/*-test.sh; do
  [ -e "$t" ] || continue
  case "
$TESTS
$NOT_HERE
" in
    *"
$t
"*) ;;
    *) echo "run-tests: $t is not listed in core/packaging/run-tests.sh (add it, and to ci.yml)" >&2; exit 1 ;;
  esac
done

if [ "${1:-}" = --list ]; then
  echo shellcheck
  echo "$TESTS"
  exit 0
fi

echo "==> shellcheck"
# The files ci.yml checks, and this script and its test (core/packaging/*.sh).
shellcheck -s sh core/packaging/*.sh core/packaging/brew/*.sh core/packaging/release/*.sh \
  core/packaging/debian/postinst core/packaging/debian/prerm core/packaging/debian/postrm ||
  { echo "FAILED: shellcheck" >&2; exit 1; }
for t in $TESTS; do
  echo "==> $t"
  sh "$t" || { echo "FAILED: $t" >&2; exit 1; }
done
echo "PACKAGING TESTS OK"
