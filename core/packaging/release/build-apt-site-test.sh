#!/bin/sh
# Tests build-apt-site.sh and verify-apt-site.sh with a throwaway key made here
# (never the real PIKKO_APT_SIGNING_KEY). Needs apt-ftparchive, gpg, gpgv, dpkg-deb.
# Run: sh core/packaging/release/build-apt-site-test.sh   (in the OS rig, build role)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
build="$here/build-apt-site.sh"
verify="$here/verify-apt-site.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

# A throwaway key in its own GNUPGHOME.
mkkey() { # dir
    mkdir -m 700 "$1"
    GNUPGHOME=$1 gpg --batch --quiet --pinentry-mode loopback --passphrase '' \
        --quick-generate-key 'Pikko test key <test@example.invalid>' ed25519 sign never
    GNUPGHOME=$1 gpg --batch --armor --export-secret-keys
}
make_deb() { # outdir pkg version arch
    d=$(mktemp -d "$work/deb.XXXXXX")
    mkdir -p "$d/DEBIAN" "$1"
    printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: Test <test@example.invalid>\nDescription: test package\n' "$2" "$3" "$4" > "$d/DEBIAN/control"
    dpkg-deb -Zgzip --build "$d" "$1/$2_$3_$4.deb" >/dev/null
}
newsite() { # name -> builds $work/<name>/site from a pool of two releases
    mkdir -p "$work/$1/pool/main/p/pikko"
    p="$work/$1/pool/main/p/pikko"
    make_deb "$p" pikko 0.3.0-1 amd64
    make_deb "$p" pikko 0.3.0-1 arm64
    make_deb "$p" pikko-docs 0.3.0-1 all
    make_deb "$p" pikko 0.2.9-1 amd64
    make_deb "$p" pikko 0.2.9-1 arm64
    printf 'pikko 0.3.0-1 10\npikko-docs 0.3.0-1 10\npikko 0.2.9-1 100\n' > "$work/$1/table"
    PIKKO_APT_SIGNING_KEY=$(cat "$work/key.asc") sh "$build" "$work/$1/site" "$work/$1/pool" "$work/$1/table" >/dev/null 2>"$work/$1/err" \
        || { cat "$work/$1/err"; fail "build failed for $1"; }
}

mkkey "$work/gnupg" > "$work/key.asc"
[ -s "$work/key.asc" ] || fail "no throwaway key"
newsite a
site="$work/a/site"

# site_has_phased_field_and_signed_release
for arch in amd64 arm64; do
    pk="$site/dists/stable/main/binary-$arch/Packages"
    [ -s "$pk" ] || fail "no Packages for $arch"
    [ -s "$pk.gz" ] || fail "no Packages.gz for $arch"
    [ "$(grep -c '^Package:' "$pk")" = "$(grep -c '^Phased-Update-Percentage:' "$pk")" ] || fail "$arch: a stanza has no phased field"
done
grep -q '^Phased-Update-Percentage: 10$' "$site/dists/stable/main/binary-amd64/Packages" || fail "no 10 in amd64 Packages"
grep -q '^Phased-Update-Percentage: 100$' "$site/dists/stable/main/binary-amd64/Packages" || fail "no 100 in amd64 Packages"
zcat "$site/dists/stable/main/binary-arm64/Packages.gz" | grep -q '^Phased-Update-Percentage: 10$' || fail "gz not phased"
grep -q '^Origin: Pikko$' "$site/dists/stable/Release" || fail "Release Origin"
grep -q '^Codename: stable$' "$site/dists/stable/Release" || fail "Release Codename"
for arch in amd64 arm64; do grep -q "binary-$arch/Packages" "$site/dists/stable/Release" || fail "Release lacks the $arch Packages file"; done
for f in dists/stable/InRelease dists/stable/Release.gpg pikko-archive-keyring.gpg; do [ -s "$site/$f" ] || fail "$f missing"; done
! grep -q "Release$" "$site/dists/stable/Release" || fail "Release lists itself"
mkdir -m 700 "$work/vh"
GNUPGHOME="$work/vh" gpgv --keyring "$site/pikko-archive-keyring.gpg" "$site/dists/stable/InRelease" >/dev/null 2>&1 || fail "InRelease does not verify"
grep -q 'BEGIN PGP SIGNED MESSAGE' "$site/dists/stable/InRelease" || fail "InRelease is not clear-signed"
sh "$verify" "$site" "$site/pikko-archive-keyring.gpg" --require-version 0.3.0 >/dev/null || fail "a good site did not verify"
sh "$verify" "$site" "$site/pikko-archive-keyring.gpg" >/dev/null || fail "a good site did not verify without a required version"
# builds_are_reproducible: the same pool and table, built again a second or more
# later, give the same bytes. Only the Release's Date line (when it was made) and
# the signatures over it may differ. Every file the Release lists is compared.
sleep 1
mkdir -p "$work/b"
cp -R "$work/a/pool" "$work/b/pool"
PIKKO_APT_SIGNING_KEY=$(cat "$work/key.asc") sh "$build" "$work/b/site" "$work/b/pool" "$work/a/table" >/dev/null 2>"$work/b/err" \
    || { cat "$work/b/err"; fail "build failed for b"; }
for f in $(cd "$site" && find dists -type f ! -name Release ! -name InRelease ! -name Release.gpg | sort); do
    cmp -s "$site/$f" "$work/b/site/$f" || fail "$f differs between two builds of the same pool: $(cmp "$site/$f" "$work/b/site/$f" 2>&1)"
done
[ "$(cd "$site" && find dists -type f | sort)" = "$(cd "$work/b/site" && find dists -type f | sort)" ] || fail "two builds made different files"
grep -v '^Date:' "$site/dists/stable/Release" > "$work/a.release"
grep -v '^Date:' "$work/b/site/dists/stable/Release" > "$work/b.release"
cmp -s "$work/a.release" "$work/b.release" || fail "the Release of two builds of the same pool differs beyond its Date"
# the site is rebuilt in place (phase.yml runs daily) with new numbers
printf 'pikko 0.3.0-1 50\npikko-docs 0.3.0-1 50\npikko 0.2.9-1 100\n' > "$work/a/table2"
PIKKO_APT_SIGNING_KEY=$(cat "$work/key.asc") sh "$build" "$site" "$site/pool" "$work/a/table2" >/dev/null 2>&1 || fail "rebuild in place failed"
grep -q '^Phased-Update-Percentage: 50$' "$site/dists/stable/main/binary-amd64/Packages" || fail "rebuild did not renumber"
sh "$verify" "$site" "$site/pikko-archive-keyring.gpg" --require-version 0.3.0 >/dev/null || fail "rebuilt site did not verify"

# build refuses without a key or a table row
if PIKKO_APT_SIGNING_KEY='' sh "$build" "$work/nokey" "$work/a/pool" "$work/a/table" >/dev/null 2>&1; then fail "built without a key"; fi
printf 'pikko 0.3.0-1 10\n' > "$work/a/short"
if PIKKO_APT_SIGNING_KEY=$(cat "$work/key.asc") sh "$build" "$work/short-site" "$work/a/pool" "$work/a/short" >/dev/null 2>&1; then fail "built with a package missing from the table"; fi

# phase_refuses_unsigned_site_or_missing_latest_release
kr="$site/pikko-archive-keyring.gpg"
if sh "$verify" "$site" "$kr" --require-version 0.4.0 >/dev/null 2>&1; then fail "a missing latest release passed"; fi
if sh "$verify" "$site" "$kr" --require-version 0.3 >/dev/null 2>&1; then fail "a prefix of the version passed"; fi
copy() { rm -rf "$work/c"; cp -R "$site" "$work/c"; }
copy; rm "$work/c/dists/stable/InRelease"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a site without InRelease passed"; fi
copy; rm "$work/c/dists/stable/Release.gpg"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a site without Release.gpg passed"; fi
copy; rm "$work/c/dists/stable/InRelease" "$work/c/dists/stable/Release.gpg"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "an unsigned site passed"; fi
copy; printf 'Suite: evil\n' >> "$work/c/dists/stable/Release"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a tampered Release passed"; fi
copy; sed 's/^Origin: Pikko/Origin: Evil/' "$site/dists/stable/InRelease" > "$work/c/dists/stable/InRelease"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a tampered InRelease passed"; fi
mkkey "$work/gnupg2" > /dev/null
GNUPGHOME="$work/gnupg2" gpg --batch --export > "$work/other.gpg"
if sh "$verify" "$site" "$work/other.gpg" >/dev/null 2>&1; then fail "a site signed by another key passed"; fi
copy; rm "$work/c/pool/main/p/pikko/pikko_0.3.0-1_arm64.deb"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a missing pool file passed"; fi
copy; printf 'x' >> "$work/c/pool/main/p/pikko/pikko_0.3.0-1_amd64.deb"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a changed pool file passed"; fi
# an unphased stanza, even in a correctly re-signed site, is refused
copy
grep -v '^Phased-Update-Percentage: 50$' "$site/dists/stable/main/binary-amd64/Packages" > "$work/c/dists/stable/main/binary-amd64/Packages"
if sh "$verify" "$work/c" "$kr" >/dev/null 2>&1; then fail "a changed Packages passed"; fi
rm -rf "$work/e"; mkdir -p "$work/e/dists/stable"
if sh "$verify" "$work/e" "$kr" >/dev/null 2>&1; then fail "an empty site passed"; fi

# phase_refuses_a_percentage_apt_does_not_understand
# Each copy has one amd64 percentage changed, then its Release rebuilt and
# re-signed with the test key, so only the value itself can make it fail.
resigned() { # percent: $work/c with pikko 0.3.0-1 amd64's percentage changed to it
    copy
    pk="$work/c/dists/stable/main/binary-amd64/Packages"
    awk -v p="$1" '/^Package: / { n = $2 } /^Version: / { v = $2 }
        /^Phased-Update-Percentage: / && n == "pikko" && v == "0.3.0-1" { $0 = "Phased-Update-Percentage: " p } { print }' \
        "$site/dists/stable/main/binary-amd64/Packages" > "$pk"
    grep -q "^Phased-Update-Percentage: $1\$" "$pk" || fail "could not set the percentage to $1"
    gzip -9nf -k "$pk"
    # The old Release files must go first, or the new Release lists them too.
    rm -f "$work/c/dists/stable/Release" "$work/c/dists/stable/InRelease" "$work/c/dists/stable/Release.gpg"
    (cd "$work/c" && apt-ftparchive \
        -o APT::FTPArchive::Release::Origin=Pikko -o APT::FTPArchive::Release::Label=Pikko \
        -o APT::FTPArchive::Release::Suite=stable -o APT::FTPArchive::Release::Codename=stable \
        -o "APT::FTPArchive::Release::Architectures=amd64 arm64" -o APT::FTPArchive::Release::Components=main \
        release dists/stable > "$work/Release.new") && mv "$work/Release.new" "$work/c/dists/stable/Release"
    GNUPGHOME="$work/gnupg" sh "$here/sign-local.sh" "$work/c" 'Pikko test key' >/dev/null 2>&1 || fail "could not re-sign the copy"
}
for good in 0 1 100; do
    resigned "$good"
    sh "$verify" "$work/c" "$kr" >"$work/out" 2>&1 || { cat "$work/out"; fail "a re-signed site at $good did not verify"; }
done
for bad in 150 101 0999 010 00; do
    resigned "$bad"
    if sh "$verify" "$work/c" "$kr" >"$work/out" 2>&1; then fail "a re-signed site at $bad passed"; fi
    grep -q "pikko_0.3.0-1_amd64.deb.*Phased-Update-Percentage $bad" "$work/out" || { cat "$work/out"; fail "the refusal of $bad does not name the package file"; }
done
echo "BUILD APT SITE TEST OK"
