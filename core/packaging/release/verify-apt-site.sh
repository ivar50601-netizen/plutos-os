#!/bin/sh
# Fail-closed check of a built apt site, run before anything is deployed.
#   verify-apt-site.sh SITE_DIR KEYRING [--require-version V] [--suite NAME]
# Passes only if: InRelease and Release.gpg verify against KEYRING, InRelease
# says the same as Release, Release's hashes match the Packages files, every
# Packages stanza has a Phased-Update-Percentage from 0 to 100 (as apt reads it:
# a whole number, no leading zero) and names a pool file with
# the right sha256 and size, the site is not empty, and (with
# --require-version) every Packages file lists a package at version V or V-<revision>.
# --suite (default stable) names the suite to check, for example testing.
set -eu
usage() { echo "usage: verify-apt-site.sh SITE_DIR KEYRING [--require-version V] [--suite NAME]" >&2; exit 2; }
[ "$#" -ge 2 ] || usage
site=$1
keyring=$2
shift 2
want=
suite=stable
while [ "$#" -gt 0 ]; do
    [ "$#" -ge 2 ] || usage
    case "$1" in
        --require-version) want=$2 ;;
        --suite) suite=$2 ;;
        *) usage ;;
    esac
    shift 2
done
case "$suite" in stable | testing) ;; *) usage ;; esac
fail() { echo "verify-apt-site: $*" >&2; exit 1; }
[ -d "$site" ] || fail "no such site: $site"
[ -f "$keyring" ] || fail "no such keyring: $keyring"
site=$(cd "$site" && pwd)
keyring=$(cd "$(dirname "$keyring")" && pwd)/$(basename "$keyring")
dist="$site/dists/$suite"
for f in InRelease Release Release.gpg; do [ -s "$dist/$f" ] || fail "missing or empty dists/$suite/$f"; done
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export GNUPGHOME="$work/gnupg"
mkdir -m 700 "$GNUPGHOME"

gpgv --keyring "$keyring" "$dist/InRelease" >/dev/null 2>&1 || fail "InRelease does not verify against the public key"
gpgv --keyring "$keyring" "$dist/Release.gpg" "$dist/Release" >/dev/null 2>&1 || fail "Release.gpg does not verify against the public key"
# The clear-signed text must be the Release the hashes below are checked against.
awk '/^-----BEGIN PGP SIGNED MESSAGE-----/ { h = 1; next } h == 1 && /^$/ { h = 2; next } h == 2 && /^-----BEGIN PGP SIGNATURE-----/ { exit } h == 2 { sub(/^- /, ""); print }' "$dist/InRelease" > "$work/inrelease.txt"
cmp -s "$work/inrelease.txt" "$dist/Release" || fail "InRelease and Release differ"

# Release's SHA256 section against the files it lists.
awk '/^SHA256:/ { s = 1; next } /^[^ ]/ { s = 0 } s { print $1, $3 }' "$dist/Release" > "$work/release.sums"
[ -s "$work/release.sums" ] || fail "Release lists no SHA256 hashes"
while read -r sum path; do
    [ -f "$dist/$path" ] || fail "Release lists $path but it is missing"
    [ "$(sha256sum "$dist/$path" | cut -d' ' -f1)" = "$sum" ] || fail "hash of $path does not match Release"
done < "$work/release.sums"

found=0
for packages in "$dist"/main/binary-*/Packages; do
    [ -f "$packages" ] || fail "no Packages files"
    awk -v f="$packages" '
    function flush() {
        if (fn == "" && n == 0) return
        if (n > 0) {
            if (fn == "" || sum == "" || size == "" || ver == "") { printf "stanza without Filename, SHA256, Size or Version in %s\n", f > "/dev/stderr"; bad = 1 }
            else if (!havepct) { printf "stanza %s has no Phased-Update-Percentage\n", fn > "/dev/stderr"; bad = 1 }
            # apt only understands a whole number from 0 to 100, written without a leading zero.
            else if (pct !~ /^(0|[1-9][0-9]?|100)$/) { printf "%s in %s: Phased-Update-Percentage %s is not a whole number from 0 to 100\n", fn, f, pct > "/dev/stderr"; bad = 1 }
            else print fn, sum, size, ver
        }
        fn = sum = size = ver = pct = ""; havepct = 0; n = 0
    }
    $0 == "" { flush(); next }
    { n++ }
    /^Filename: / { fn = substr($0, 11) }
    /^SHA256: / { sum = substr($0, 9) }
    /^Size: / { size = substr($0, 7) }
    /^Version: / { ver = substr($0, 10) }
    /^Phased-Update-Percentage:/ { pct = $0; sub(/^Phased-Update-Percentage:[ \t]*/, "", pct); havepct = 1 }
    END { flush(); exit bad }
    ' "$packages" > "$work/stanzas" || fail "bad Packages file $packages"
    have_want=0
    while read -r fn sum size ver; do
        found=$((found + 1))
        case "$fn" in /* | *..* ) fail "unsafe Filename $fn" ;; esac
        [ -f "$site/$fn" ] || fail "$fn is not in the pool"
        [ "$(sha256sum "$site/$fn" | cut -d' ' -f1)" = "$sum" ] || fail "sha256 of $fn does not match Packages"
        [ "$(wc -c < "$site/$fn" | tr -d ' ')" = "$size" ] || fail "size of $fn does not match Packages"
        if [ -n "$want" ]; then
            case "$ver" in "$want" | "$want"-*) have_want=1 ;; esac
        fi
    done < "$work/stanzas"
    [ -z "$want" ] || [ "$have_want" = 1 ] || fail "version $want is not in ${packages#"$site"/}"
done
[ "$found" -gt 0 ] || fail "the site lists no packages"
echo "verify-apt-site: OK ($found package entries)"
