#!/bin/sh
# The signed list of the packages one build made. release.yml and testing.yml write it
# from the debs their own build jobs uploaded and attach it to the GitHub release as
# SHA256SUMS-debs.asc; phase-fetch.sh and testing-fetch.sh take a release's debs into
# the apt site only when they are exactly the ones its list names.
#   debs-list.sh sign OUT TAG DEB...
#       Writes OUT: "Tag: TAG", the workflow and run that built the debs, then
#       "<sha256>  <file>" for every DEB, clearsigned with the armored key in
#       $PIKKO_APT_SIGNING_KEY (CI), or with the key named by $PIKKO_APT_GPG_KEY_ID in
#       the local GPG keyring. Fails unless the keyring below verifies OUT.
#   debs-list.sh check TAG DIR
#       DIR holds the debs downloaded from TAG's release and, if it was attached, its
#       SHA256SUMS-debs.asc. Exit 0: the list is signed by a key in the keyring, is for
#       TAG, and DIR's debs are exactly the ones it names (same contents, same count).
#       Exit 3: there is no list, and TAG is not one of the earlier builds below.
#       Exit 1: anything else, with the reason on stderr.
# The keyring is $PIKKO_APT_KEYRING, else pikko-archive-keyring.gpg next to this script.
# Builds published before lists were signed are named in earlier-debs.sha256 next to
# this script ($PIKKO_EARLIER_DEBS for tests): "<sha256>  <tag>  <asset name>".
# Needs gpg, gpgv and sha256sum.
set -eu
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
usage() { echo "usage: debs-list.sh sign OUT TAG DEB... | check TAG DIR" >&2; exit 2; }
keyring=${PIKKO_APT_KEYRING:-$here/pikko-archive-keyring.gpg}
earlier=${PIKKO_EARLIER_DEBS:-$here/earlier-debs.sha256}
name=SHA256SUMS-debs.asc
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/gnupg" "$work/verify"

# Prints the signed text of a clearsigned file, or fails if no key in the keyring
# verifies it. gpgv runs in an empty home of its own, so only the keyring counts.
verified() { # file
    case "$keyring" in /*) kr=$keyring ;; *) kr=$(pwd)/$keyring ;; esac
    [ -s "$kr" ] || { echo "debs-list: no keyring at $kr" >&2; return 1; }
    GNUPGHOME="$work/verify" gpgv --keyring "$kr" --output - "$1" 2>"$work/gpgv.err"
}

[ "$#" -ge 1 ] || usage
cmd=$1
shift
case "$cmd" in
sign)
    [ "$#" -ge 3 ] || usage
    out=$1 tag=$2
    shift 2
    {
        echo "Tag: $tag"
        echo "Workflow: ${GITHUB_WORKFLOW_REF:-local}"
        echo "Run: ${GITHUB_RUN_ID:-local}"
        echo
        for deb in "$@"; do
            [ -f "$deb" ] || { echo "debs-list: no such deb: $deb" >&2; exit 1; }
            printf '%s  %s\n' "$(sha256sum "$deb" | cut -d' ' -f1)" "$(basename "$deb")"
        done
    } > "$work/list"
    if [ -n "${PIKKO_APT_SIGNING_KEY:-}" ]; then
        printf '%s\n' "$PIKKO_APT_SIGNING_KEY" | GNUPGHOME="$work/gnupg" gpg --batch --quiet --import
        GNUPGHOME="$work/gnupg" gpg --batch --yes --clearsign -o "$out" "$work/list"
    elif [ -n "${PIKKO_APT_GPG_KEY_ID:-}" ]; then
        gpg --batch --yes --local-user "$PIKKO_APT_GPG_KEY_ID" --clearsign -o "$out" "$work/list"
    else
        echo "debs-list: set PIKKO_APT_SIGNING_KEY (CI) or PIKKO_APT_GPG_KEY_ID (a key in the local keyring)" >&2
        exit 1
    fi
    verified "$out" > /dev/null || { echo "debs-list: $keyring does not verify the list just signed" >&2; exit 1; }
    echo "debs-list: signed the list of $# package(s) for $tag"
    ;;
check)
    [ "$#" -eq 2 ] || usage
    tag=$1 dir=$2
    [ -d "$dir" ] || { echo "debs-list: no directory $dir" >&2; exit 1; }
    if [ -f "$dir/$name" ]; then
        verified "$dir/$name" > "$work/plain" || {
            echo "debs-list: the package list of $tag is not signed by a key in $keyring" >&2
            exit 1
        }
        [ "$(head -n 1 "$work/plain")" = "Tag: $tag" ] || {
            echo "debs-list: the package list attached to $tag is for $(head -n 1 "$work/plain")" >&2
            exit 1
        }
        awk 'NR > 1 && /^[0-9a-f]{64}  [^ \/]+$/ { print $1 }' "$work/plain" | sort > "$work/want"
        from="its signed list"
    elif [ -f "$earlier" ] && awk -v t="$tag" '$2 == t { f = 1 } END { exit !f }' "$earlier"; then
        awk -v t="$tag" '$1 ~ /^[0-9a-f]{64}$/ && $2 == t { print $1 }' "$earlier" | sort > "$work/want"
        from=$(basename "$earlier")
    else
        exit 3
    fi
    [ -s "$work/want" ] || { echo "debs-list: $from names no packages for $tag" >&2; exit 1; }
    : > "$work/got"
    for deb in "$dir"/*.deb; do
        [ -f "$deb" ] || continue
        sha256sum "$deb" | cut -d' ' -f1 >> "$work/got"
    done
    sort -o "$work/got" "$work/got"
    if ! cmp -s "$work/want" "$work/got"; then
        extra=$(comm -13 "$work/want" "$work/got" | wc -l | tr -d ' ')
        missing=$(comm -23 "$work/want" "$work/got" | wc -l | tr -d ' ')
        echo "debs-list: the packages of $tag are not the ones $from names ($extra not in it, $missing of it missing)" >&2
        exit 1
    fi
    echo "debs-list: $tag: $(wc -l < "$work/got" | tr -d ' ') package(s) match $from"
    ;;
*) usage ;;
esac
