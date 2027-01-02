#!/bin/sh
# The test builds of the "testing" channel live as GitHub pre-releases tagged testing-<UTC stamp>.
# Only the newest few are kept.
#   testing-fetch.sh OUT_DIR [KEEP]     downloads the debs of the newest KEEP builds (default 5)
#   testing-fetch.sh --prune [KEEP]     deletes the older builds and their tags
# Only pre-releases whose tag is exactly testing-<12 digits> are ever listed or deleted, and a
# build whose amd64 and arm64 debs are not both attached yet is left out (it is still being
# published). With no builds, OUT_DIR stays empty and the script succeeds.
# A build's debs must be exactly those it signed (debs-list.sh check): with no signed
# list it is left out, and any other difference stops the script.
set -eu
usage() { echo "usage: testing-fetch.sh OUT_DIR [KEEP] | --prune [KEEP]" >&2; exit 2; }
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then usage; fi
mode=fetch
if [ "$1" = --prune ]; then mode=prune; else out=$1; fi
keep=${2:-5}
case "$keep" in '' | *[!0-9]* | 0) echo "testing-fetch: KEEP must be a positive number" >&2; exit 2 ;; esac
repo=${GITHUB_REPOSITORY:-}
[ -n "$repo" ] || { echo "testing-fetch: GITHUB_REPOSITORY is not set" >&2; exit 1; }
tags=$(gh release list --repo "$repo" --exclude-drafts --limit 100 --json tagName,isPrerelease \
    --jq '.[] | select(.isPrerelease) | .tagName' | grep -E '^testing-[0-9]{12}$' | sort -r || true)
if [ "$mode" = prune ]; then
    old=$(printf '%s\n' "$tags" | sed -n "$((keep + 1)),\$p" | grep . || true)
    for tag in $old; do
        echo "testing-fetch: removing $tag"
        gh release delete "$tag" --repo "$repo" --cleanup-tag --yes
    done
    exit 0
fi
mkdir -p "$out"
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
n=0
for tag in $tags; do
    [ "$n" -lt "$keep" ] || break
    names=$(gh release view "$tag" --repo "$repo" --json assets --jq '.assets[].name') || continue
    if ! printf '%s\n' "$names" | grep -q '_amd64\.deb$' || ! printf '%s\n' "$names" | grep -q '_arm64\.deb$'; then
        echo "::warning::$tag does not have all its packages attached yet, so it is left out."
        continue
    fi
    # Only the debs its own build made: a build without its signed list is left out,
    # and one whose debs differ from the list stops the job before anything is signed.
    mkdir "$work/$tag"
    gh release download "$tag" --repo "$repo" --dir "$work/$tag" --pattern '*.deb' --pattern SHA256SUMS-debs.asc
    rc=0
    sh "$here/debs-list.sh" check "$tag" "$work/$tag" || rc=$?
    if [ "$rc" = 3 ]; then echo "::warning::$tag has no signed list of its packages, so it is left out."; continue; fi
    [ "$rc" = 0 ] || { echo "testing-fetch: $tag's packages are not the ones its build made; stopping" >&2; exit 1; }
    cp "$work/$tag"/*.deb "$out/"
    n=$((n + 1))
done
echo "testing-fetch: $n test build(s) in $out"
