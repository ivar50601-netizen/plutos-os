#!/bin/sh
# shellcheck disable=SC2016 # $ in single quotes is script text the tests write
# Tests tools/shellcheck.sh on scripts made here. Run: sh tools/shellcheck.test.sh
# Needs shellcheck.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }
check() { sh "$here/shellcheck.sh" "$@" >"$work/out" 2>&1; }

# Clean sh and bash scripts, one of them in a folder below, pass.
mkdir -p "$work/ok/sub"
printf '#!/bin/sh\necho "$1"\n' >"$work/ok/a.sh"
printf '#!/usr/bin/env bash\nx=(1 2)\necho "${x[@]}"\n' >"$work/ok/sub/b.sh"
check "$work/ok" || fail "clean scripts failed: $(cat "$work/out")"

# A finding fails, and names the file.
mkdir -p "$work/bad"
printf '#!/bin/sh\necho $1\n' >"$work/bad/c.sh"
if check "$work/bad"; then fail "an unquoted \$1 passed"; fi
grep -q 'c.sh' "$work/out" || fail "the finding does not name c.sh: $(cat "$work/out")"

# The dialect comes from the first line: bash arrays in a #!/bin/sh script fail.
mkdir -p "$work/dialect"
printf '#!/bin/sh\nx=(1 2)\necho "${x[@]}"\n' >"$work/dialect/d.sh"
if check "$work/dialect"; then fail "a bash array in a #!/bin/sh script passed"; fi

# A script with no #! line, which shellcheck can't place, fails and is named.
mkdir -p "$work/nohash"
printf 'echo "$1"\n' >"$work/nohash/e.sh"
if check "$work/nohash"; then fail "a script with no #! line passed"; fi
grep -q 'e.sh' "$work/out" || fail "the script with no #! line is not named: $(cat "$work/out")"

# A folder with no scripts at all is a mistake, not a pass.
mkdir -p "$work/empty"
if check "$work/empty"; then fail "a folder with no scripts passed"; fi
echo "SHELLCHECK TEST OK"
