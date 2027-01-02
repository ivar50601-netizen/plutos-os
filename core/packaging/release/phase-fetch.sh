#!/bin/sh
# Puts released debs in the pool and writes their percentages (R9), for phase.yml.
#   phase-fetch.sh POOL_DIR TABLE_FILE TAG...            (newest first)
#   phase-fetch.sh --debs TABLE_FILE PERCENT DEB...      (debs already on disk)
# For each TAG: skips drafts and pre-releases and a release whose debs are not
# all attached yet (an amd64 and an arm64 deb), downloads the debs, takes the age
# from the release's publishedAt and "Phasing: immediate" from the first line
# of its notes, and appends "<package> <version> <percent>" for every deb.
# A release's debs must be exactly those its build signed (debs-list.sh check):
# with no signed list it is left out, and any other difference stops the script.
# $PIKKO_NOW (epoch seconds) replaces the clock, for tests.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
usage() { echo "usage: phase-fetch.sh POOL_DIR TABLE_FILE TAG... | --debs TABLE_FILE PERCENT DEB..." >&2; exit 2; }
add_debs() { # table percent deb...
    table=$1 pct=$2
    shift 2
    for deb in "$@"; do
        pkg=$(dpkg-deb -f "$deb" Package)
        ver=$(dpkg-deb -f "$deb" Version)
        if [ -z "$pkg" ] || [ -z "$ver" ]; then echo "phase-fetch: cannot read $deb" >&2; exit 1; fi
        echo "$pkg $ver $pct" >> "$table"
    done
}
[ "$#" -ge 3 ] || usage
if [ "$1" = --debs ]; then
    shift
    [ "$#" -ge 3 ] || usage
    table=$1 pct=$2
    shift 2
    add_debs "$table" "$pct" "$@"
    exit 0
fi
pool=$1 table=$2
shift 2
repo=${GITHUB_REPOSITORY:-}
[ -n "$repo" ] || { echo "phase-fetch: GITHUB_REPOSITORY is not set" >&2; exit 1; }
now=${PIKKO_NOW:-$(date -u +%s)}
mkdir -p "$pool"
: >> "$table"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for tag in "$@"; do
    info=$(gh release view "$tag" --repo "$repo" --json isDraft,isPrerelease,publishedAt,body,assets) \
        || { echo "::warning::Can't read release $tag, so it is left out."; continue; }
    if [ "$(printf '%s' "$info" | jq -r '.isDraft or .isPrerelease')" != false ]; then
        echo "phase-fetch: $tag is a draft or pre-release, skipped"
        continue
    fi
    names=$(printf '%s' "$info" | jq -r '.assets[].name')
    ready=yes
    printf '%s\n' "$names" | grep -q '_amd64\.deb$' || ready=no
    printf '%s\n' "$names" | grep -q '_arm64\.deb$' || ready=no
    [ "$ready" = yes ] || { echo "::warning::$tag does not have all its packages attached yet, so it is left out."; continue; }
    published=$(printf '%s' "$info" | jq -r '.publishedAt')
    at=$(date -u -d "$published" +%s) || { echo "phase-fetch: bad publishedAt for $tag" >&2; continue; }
    [ "$now" -ge "$at" ] || at=$now
    age=$(( (now - at) / 3600 ))
    first=$(printf '%s' "$info" | jq -r '.body' | head -n 1 | tr -d '\r')
    if [ "$first" = "Phasing: immediate" ]; then
        pct=$(sh "$here/phase-percent.sh" "$age" immediate)
    else
        pct=$(sh "$here/phase-percent.sh" "$age")
    fi
    mkdir "$work/$tag"
    gh release download "$tag" --repo "$repo" --pattern '*.deb' --pattern SHA256SUMS-debs.asc --dir "$work/$tag" \
        || { echo "::warning::Couldn't fetch the packages of $tag, so it is left out."; continue; }
    set -- "$work/$tag"/*.deb
    [ -e "$1" ] || { echo "::warning::$tag has no .deb files, so it is left out."; continue; }
    # Only the debs its own build made: a release without its signed list is left out,
    # and one whose debs differ from the list stops the job before anything is signed.
    rc=0
    sh "$here/debs-list.sh" check "$tag" "$work/$tag" || rc=$?
    if [ "$rc" = 3 ]; then echo "::warning::$tag has no signed list of its packages, so it is left out."; continue; fi
    [ "$rc" = 0 ] || { echo "phase-fetch: $tag's packages are not the ones its build made; stopping" >&2; exit 1; }
    cp "$@" "$pool/"
    add_debs "$table" "$pct" "$@"
    echo "phase-fetch: $tag age ${age}h -> $pct%"
done
