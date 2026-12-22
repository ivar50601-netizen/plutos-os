#!/bin/sh
# Builds the signed apt repository. release.yml and phase.yml share it.
#   build-apt-site.sh SITE_DIR POOL_DIR PERCENT_TABLE [TESTING_DEBS_DIR]
# Packages for amd64 and arm64, phase injection, Release (Origin: Pikko,
# Codename: stable), signed with the armored key in $PIKKO_APT_SIGNING_KEY (CI),
# or, on the founder's Mac, with a key already in the local GPG keyring named by
# $PIKKO_APT_GPG_KEY_ID (a fingerprint or key id; the secret key is never exported,
# printed or copied). With PIKKO_APT_STAGE=index the script stops before signing
# (for a machine that has apt-ftparchive but not the key); sign-local.sh then signs.
# POOL_DIR is SITE_DIR/pool or a directory that is copied there.
# TESTING_DEBS_DIR
# holds the debs of the last few test builds. They are copied to SITE_DIR/pool-testing and
# published as a second suite, "testing" (Origin Pikko, Codename testing, every package at
# Phased-Update-Percentage 100), signed with the same key. "stable" is built exactly as
# without it, from POOL_DIR alone. An empty or missing directory means no testing suite.
# Needs apt-ftparchive (apt-utils), gpg (gnupg), gzip.
set -eu
{ [ "$#" -eq 3 ] || [ "$#" -eq 4 ]; } || { echo "usage: build-apt-site.sh SITE_DIR POOL_DIR PERCENT_TABLE [TESTING_DEBS_DIR]" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
site=$(cd "$1" && pwd)
[ -d "$2" ] || { echo "build-apt-site: no pool directory: $2" >&2; exit 1; }
pool=$(cd "$2" && pwd)
[ -f "$3" ] || { echo "build-apt-site: no percent table: $3" >&2; exit 1; }
table=$(cd "$(dirname "$3")" && pwd)/$(basename "$3")
testing=
if [ "$#" -eq 4 ] && [ -d "$4" ] && ls "$4"/*.deb > /dev/null 2>&1; then testing=$(cd "$4" && pwd); fi
stage=${PIKKO_APT_STAGE:-all}
case "$stage" in all | index) ;; *) echo "build-apt-site: PIKKO_APT_STAGE must be all or index" >&2; exit 2 ;; esac
if [ "$stage" = all ]; then
    [ -n "${PIKKO_APT_SIGNING_KEY:-}" ] || [ -n "${PIKKO_APT_GPG_KEY_ID:-}" ] ||
        { echo "build-apt-site: set PIKKO_APT_SIGNING_KEY (CI) or PIKKO_APT_GPG_KEY_ID (a key in the local keyring)" >&2; exit 1; }
fi

if [ "$pool" != "$site/pool" ]; then
    mkdir -p "$site/pool"
    cp -R "$pool/." "$site/pool/"
fi

cd "$site"
rm -rf dists pool-testing
suites=stable
# One suite: Packages (+ .gz) per architecture from a pool directory, then its Release.
make_suite() { # suite pool_dir percent_table
    for arch in amd64 arm64; do
        d="dists/$1/main/binary-$arch"
        mkdir -p "$d"
        apt-ftparchive --arch "$arch" packages "$2" > "$d/Packages"
        sh "$here/phase-packages.sh" "$d/Packages" "$3"
        gzip -9knf "$d/Packages"
    done
    apt-ftparchive \
        -o APT::FTPArchive::Release::Origin=Pikko \
        -o APT::FTPArchive::Release::Label=Pikko \
        -o "APT::FTPArchive::Release::Suite=$1" \
        -o "APT::FTPArchive::Release::Codename=$1" \
        -o "APT::FTPArchive::Release::Architectures=amd64 arm64" \
        -o APT::FTPArchive::Release::Components=main \
        release "dists/$1" > Release.tmp
    # Written outside dists/<suite>, so the Release file does not list itself.
    mv Release.tmp "dists/$1/Release"
}
make_suite stable pool "$table"
if [ -n "$testing" ]; then
    mkdir -p pool-testing
    cp "$testing"/*.deb pool-testing/
    # Test builds are not phased in: every package at 100.
    tt=$(mktemp)
    for deb in pool-testing/*.deb; do
        echo "$(dpkg-deb -f "$deb" Package) $(dpkg-deb -f "$deb" Version) 100"
    done | sort -u > "$tt"
    make_suite testing pool-testing "$tt"
    rm -f "$tt"
    suites="stable testing"
fi
[ "$stage" = index ] && exit 0
if [ -n "${PIKKO_APT_SIGNING_KEY:-}" ]; then
    GNUPGHOME=$(mktemp -d)
    export GNUPGHOME
    trap 'rm -rf "$GNUPGHOME"' EXIT
    printf '%s\n' "$PIKKO_APT_SIGNING_KEY" | gpg --batch --quiet --import
    for suite in $suites; do
        gpg --batch --yes --armor --detach-sign -o "dists/$suite/Release.gpg" "dists/$suite/Release"
        gpg --batch --yes --clearsign -o "dists/$suite/InRelease" "dists/$suite/Release"
    done
    gpg --batch --export > pikko-archive-keyring.gpg
else
    sh "$here/sign-local.sh" "$site" "$PIKKO_APT_GPG_KEY_ID"
fi
