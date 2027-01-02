#!/bin/sh
# Tests run-tests.sh with stand-in tests and a stand-in shellcheck.
# Run: sh core/packaging/run-tests-test.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

# The tests it runs are the ones ci.yml's packaging-scripts job runs, in the
# same order (until that job calls run-tests.sh itself).
ci="$root/.github/workflows/ci.yml"
sed -n '/^  packaging-scripts:/,/^  [a-z-]*:$/p' "$ci" >"$work/job"
if ! grep -q 'core/packaging/run-tests\.sh' "$work/job"; then
  sed -n 's/^ *- run: sh \(core\/packaging\/[a-z]*\/[a-z-]*-test\.sh\)$/\1/p' "$work/job" >"$work/ci"
  sh "$here/run-tests.sh" --list | grep -- '-test\.sh$' >"$work/here"
  [ -s "$work/ci" ] || fail "found no tests in ci.yml's packaging-scripts job"
  cmp -s "$work/ci" "$work/here" || fail "run-tests.sh and ci.yml run different tests: $(diff "$work/ci" "$work/here" | tr '\n' ' ')"
fi

# A copy in an empty tree, where every listed test is a stand-in.
tree="$work/tree"
mkdir -p "$tree/core/packaging/brew" "$tree/core/packaging/release" "$tree/core/packaging/debian" "$tree/bin"
cp "$here/run-tests.sh" "$tree/core/packaging/run-tests.sh"
: >"$tree/core/packaging/run-tests-test.sh"
for f in postinst prerm postrm; do : >"$tree/core/packaging/debian/$f"; done
printf '#!/bin/sh\necho shellcheck >>"%s/ran"\necho "$*" >"%s/shellchecked"\n' "$work" "$work" >"$tree/bin/shellcheck"
chmod +x "$tree/bin/shellcheck"
sh "$tree/core/packaging/run-tests.sh" --list | grep -- '-test\.sh$' >"$work/list"
while read -r t; do
  printf '#!/bin/sh\necho %s >>"%s/ran"\n' "$t" "$work" >"$tree/$t"
done <"$work/list"
first=$(sed -n 1p "$work/list")
second=$(sed -n 2p "$work/list")
last=$(sed -n '$p' "$work/list")

# All pass: shellcheck and every test run, in order.
out=$(PATH="$tree/bin:$PATH" sh "$tree/core/packaging/run-tests.sh" 2>&1) || fail "stand-ins that pass failed: $out"
[ "$(sed -n 1p "$work/ran")" = shellcheck ] || fail "shellcheck did not run first"
[ "$(sed 1d "$work/ran")" = "$(cat "$work/list")" ] || fail "the tests did not all run in order: $(tr '\n' ' ' <"$work/ran")"
printf '%s\n' "$out" | grep -qx 'PACKAGING TESTS OK' || fail "no OK line: $out"
# The shellcheck pass also covers run-tests.sh and this test, in core/packaging itself.
for f in core/packaging/run-tests.sh core/packaging/run-tests-test.sh core/packaging/debian/postinst; do
  grep -qw -- "$f" "$work/shellchecked" || fail "shellcheck is not given $f: $(cat "$work/shellchecked")"
done

# The first failure stops the run and is named.
: >"$work/ran"
printf '#!/bin/sh\nexit 1\n' >"$tree/$second"
if out=$(PATH="$tree/bin:$PATH" sh "$tree/core/packaging/run-tests.sh" 2>&1); then fail "a failing test passed"; fi
printf '%s\n' "$out" | grep -qx "FAILED: $second" || fail "the failing test is not named: $out"
grep -qx "$first" "$work/ran" || fail "the test before the failure did not run"
if grep -qx "$last" "$work/ran"; then fail "tests after the failure still ran"; fi

# A test in brew/ or release/ that neither list names is refused.
printf '#!/bin/sh\nexit 0\n' >"$tree/$second"
: >"$tree/core/packaging/release/new-thing-test.sh"
if out=$(PATH="$tree/bin:$PATH" sh "$tree/core/packaging/run-tests.sh" 2>&1); then fail "an unlisted test was accepted"; fi
printf '%s\n' "$out" | grep -q 'core/packaging/release/new-thing-test.sh is not listed' || fail "the unlisted test is not named: $out"
echo "RUN TESTS TEST OK"
