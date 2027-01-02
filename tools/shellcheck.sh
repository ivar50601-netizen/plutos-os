#!/bin/sh
# Runs shellcheck on every shell script (*.sh) in tools/, folders below
# included, or in the folders given. Each script is checked as sh or bash,
# from its first line; a script whose first line names neither fails.
# Exits non-zero on any finding, notes included.
#   sh tools/shellcheck.sh [FOLDER...]      (needs shellcheck)
# A finding that is on purpose is disabled on its line, with the reason:
#   # shellcheck disable=SC2029 # the path is meant to expand on the box
set -eu
cd "$(dirname "$0")/.."
command -v shellcheck >/dev/null 2>&1 ||
  { echo "shellcheck.sh: shellcheck is not installed (on Ubuntu: sudo apt install shellcheck)" >&2; exit 2; }
[ "$#" -gt 0 ] || set -- tools

list=$(mktemp)
trap 'rm -f "$list"' EXIT
find "$@" -name '*.sh' -type f | LC_ALL=C sort >"$list"
[ -s "$list" ] || { echo "shellcheck.sh: no *.sh files in $*" >&2; exit 1; }

failed=0
n=0
while IFS= read -r f; do
  n=$((n + 1))
  case "$(head -n 1 "$f")" in
    '#!/bin/sh' | '#!/bin/sh '* | '#!/usr/bin/env sh' | '#!/usr/bin/env sh '*) dialect='sh' ;;
    '#!/bin/bash' | '#!/bin/bash '* | '#!/usr/bin/env bash' | '#!/usr/bin/env bash '*) dialect='bash' ;;
    *) echo "$f: its first line is not #!/bin/sh or #!/usr/bin/env bash, so it can't be checked" >&2; failed=1; continue ;;
  esac
  shellcheck -s "$dialect" "$f" || failed=1
done <"$list"
[ "$failed" = 0 ] || { echo "shellcheck.sh: findings above" >&2; exit 1; }
echo "shellcheck.sh: $n scripts, no findings"
