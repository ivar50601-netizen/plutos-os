#!/bin/sh
# The version and the release tag of a test build (the "testing" channel):
#   testing-version.sh CARGO_TOML [YYYYMMDDHHMM] >> "$GITHUB_OUTPUT"
# The workspace version must be a plain X.Y.Z. The build is X.Y.Z~test<UTC stamp>: under dpkg's
# ordering "~" sorts before anything, so every test build is older than X.Y.Z itself (the
# release replaces the last test build) and a later stamp is newer than an earlier one.
# Prints version=X.Y.Z~testSTAMP and tag=testing-STAMP. The stamp is the current UTC time
# unless given (for tests).
set -eu
[ $# -eq 1 ] || [ $# -eq 2 ] || { echo "usage: $0 CARGO_TOML [STAMP]" >&2; exit 2; }
toml=$1
stamp=${2:-$(date -u +%Y%m%d%H%M)}
case "$stamp" in
    [0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]) ;;
    *) echo "testing-version: the stamp must be 12 digits (YYYYMMDDHHMM): $stamp" >&2; exit 1 ;;
esac
version=$(awk '
    /^\[/ { in_pkg = ($0 == "[workspace.package]") }
    in_pkg && /^version[ \t]*=/ { v = $0; sub(/^[^"]*"/, "", v); sub(/".*$/, "", v); print v; exit }
' "$toml")
[ -n "$version" ] || { echo "no [workspace.package] version in $toml" >&2; exit 1; }
echo "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' ||
    { echo "testing-version: a test build needs a plain X.Y.Z workspace version, not $version" >&2; exit 1; }
echo "version=$version~test$stamp"
echo "tag=testing-$stamp"
