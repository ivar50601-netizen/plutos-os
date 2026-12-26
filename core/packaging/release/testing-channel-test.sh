#!/bin/sh
# Tests the "testing" channel's release scripts: testing-version.sh (dpkg ordering),
# build-apt-site.sh with a testing suite (throwaway key made here, never the real one),
# verify-apt-site.sh --suite testing, and testing-fetch.sh with a fake `gh`.
# Needs apt-ftparchive, gpg, gpgv, dpkg, dpkg-deb, jq. Run: sh core/packaging/release/testing-channel-test.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

# ---- testing-version.sh: the version sorts below the release and rises per build
out=$(sh "$here/testing-version.sh" "$root/core/Cargo.toml" 202612131200)
base=$(awk -F'"' '/^\[workspace.package\]/ { p = 1 } p && /^version/ { print $2; exit }' "$root/core/Cargo.toml")
[ "$(printf '%s\n' "$out" | sed -n 1p)" = "version=$base~test202612131200" ] || fail "version line: $out"
[ "$(printf '%s\n' "$out" | sed -n 2p)" = "tag=testing-202612131200" ] || fail "tag line: $out"
v1="$base~test202612131200" v2="$base~test202612131201" v3="$base~test202701010000"
dpkg --compare-versions "$v1" lt "$base" || fail "a test build is not older than $base"
dpkg --compare-versions "$v1" lt "$v2" || fail "a later test build is not newer"
dpkg --compare-versions "$v2" lt "$v3" || fail "a later day is not newer"
dpkg --compare-versions "$v3" lt "$base" || fail "a far later test build passed the release"
dpkg --compare-versions "$v1" gt "0.0.1" || fail "a test build is older than an older release"
dpkg --compare-versions "$base-1" gt "$v3" || fail "a revision of the release does not beat a test build"
printf '[workspace.package]\nversion = "1.2.3"\n' > "$work/ok.toml"
printf '[workspace.package]\nversion = "1.2.3-rc.1"\n' > "$work/rc.toml"
printf '[workspace.package]\nname = "x"\n' > "$work/none.toml"
[ "$(sh "$here/testing-version.sh" "$work/ok.toml" 202601010101 | head -n 1)" = "version=1.2.3~test202601010101" ] || fail "1.2.3"
if sh "$here/testing-version.sh" "$work/rc.toml" 202601010101 >/dev/null 2>&1; then fail "a pre-release version was accepted"; fi
if sh "$here/testing-version.sh" "$work/none.toml" 202601010101 >/dev/null 2>&1; then fail "no version was accepted"; fi
if sh "$here/testing-version.sh" "$work/ok.toml" 2026 >/dev/null 2>&1; then fail "a short stamp was accepted"; fi
if sh "$here/testing-version.sh" "$work/ok.toml" "20261213120a" >/dev/null 2>&1; then fail "a stamp with a letter was accepted"; fi
sh "$here/testing-version.sh" "$work/ok.toml" | head -n 1 | grep -Eq '^version=1\.2\.3~test[0-9]{12}$' || fail "the default stamp is not the UTC time"

# ---- build-apt-site.sh with a testing suite
make_deb() { # outdir pkg version arch
    d=$(mktemp -d "$work/deb.XXXXXX")
    mkdir -p "$d/DEBIAN" "$1"
    printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: Test <test@example.invalid>\nDescription: test package\n' "$2" "$3" "$4" > "$d/DEBIAN/control"
    dpkg-deb -Zgzip --build "$d" "$1/$2_$3_$4.deb" >/dev/null
}
mkdir -m 700 "$work/gnupg"
GNUPGHOME="$work/gnupg" gpg --batch --quiet --pinentry-mode loopback --passphrase '' --quick-generate-key 'Pikko test key <test@example.invalid>' ed25519 sign never
KEY=$(GNUPGHOME="$work/gnupg" gpg --batch --armor --export-secret-keys)
mkdir -p "$work/pool"
for a in amd64 arm64; do make_deb "$work/pool" pikko 0.3.0-1 $a; done
printf 'pikko 0.3.0-1 10\n' > "$work/table"
for stamp in 202612131200 202612131300; do
    for a in amd64 arm64; do make_deb "$work/tdebs" pikko "0.4.0~test$stamp" $a; done
done
make_deb "$work/tdebs" pikko-docs "0.4.0~test202612131300" all

build() { # site [testing dir]
    PIKKO_APT_SIGNING_KEY=$KEY sh "$here/build-apt-site.sh" "$1" "$work/pool" "$work/table" ${2:+"$2"} >/dev/null 2>"$work/err" || { cat "$work/err"; fail "build failed for $1"; }
}
build "$work/plain"
build "$work/both" "$work/tdebs"
build "$work/none" "$work/does-not-exist"
[ ! -e "$work/plain/dists/testing" ] || fail "a testing suite appeared without test builds"
[ ! -e "$work/none/dists/testing" ] || fail "a testing suite appeared for a missing directory"
# stable is the same with and without the testing suite
for f in dists/stable/main/binary-amd64/Packages dists/stable/main/binary-arm64/Packages; do
    cmp -s "$work/plain/$f" "$work/both/$f" || fail "stable's $f changed when a testing suite was added"
done
# Release carries the time it was made, which differs when the two builds
# straddle a second; everything else in it must match.
f=dists/stable/Release
grep -v '^Date:' "$work/plain/$f" > "$work/plain.release"
grep -v '^Date:' "$work/both/$f" > "$work/both.release"
cmp -s "$work/plain.release" "$work/both.release" || fail "stable's $f changed when a testing suite was added"
[ -n "$(find "$work/both/pool" -name '*.deb')" ] || fail "stable's pool is empty"
[ -z "$(find "$work/both/pool" -name '*test*')" ] || fail "a test build leaked into stable's pool"
site="$work/both"
R="$site/dists/testing/Release"
grep -q '^Origin: Pikko$' "$R" || fail "testing Origin"
grep -q '^Codename: testing$' "$R" || fail "testing Codename"
grep -q '^Suite: testing$' "$R" || fail "testing Suite"
for arch in amd64 arm64; do
    pk="$site/dists/testing/main/binary-$arch/Packages"
    if [ ! -s "$pk" ] || [ ! -s "$pk.gz" ]; then fail "no testing Packages for $arch"; fi
    [ "$(grep -c '^Package:' "$pk")" = "$(grep -c '^Phased-Update-Percentage: 100$' "$pk")" ] || fail "$arch: a testing stanza is not at 100"
    grep -q '^Version: 0.4.0~test202612131300$' "$pk" || fail "$arch: the newest test build is missing"
    grep -q '^Filename: pool-testing/' "$pk" || fail "$arch: testing Filename is not under pool-testing"
    grep -q '^Version: 0.3.0-1$' "$pk" && fail "$arch: a stable package is in testing"
done
for f in InRelease Release.gpg; do [ -s "$site/dists/testing/$f" ] || fail "testing $f missing"; done
kr="$site/pikko-archive-keyring.gpg"
sh "$here/verify-apt-site.sh" "$site" "$kr" --require-version 0.3.0 >/dev/null || fail "stable of a two-suite site did not verify"
sh "$here/verify-apt-site.sh" "$site" "$kr" --suite testing --require-version "0.4.0~test202612131300" >/dev/null || fail "testing did not verify"
if sh "$here/verify-apt-site.sh" "$site" "$kr" --suite testing --require-version 0.4.0 >/dev/null 2>&1; then fail "a prefix of the test version passed"; fi
if sh "$here/verify-apt-site.sh" "$work/plain" "$kr" --suite testing >/dev/null 2>&1; then fail "a site without testing passed --suite testing"; fi
if sh "$here/verify-apt-site.sh" "$site" "$kr" --suite nightly >/dev/null 2>&1; then fail "an unknown suite was accepted"; fi
# the testing Release is signed by the same key and tamper-evident
mkdir -m 700 "$work/vh"
GNUPGHOME="$work/vh" gpgv --keyring "$kr" "$site/dists/testing/InRelease" >/dev/null 2>&1 || fail "testing InRelease does not verify"
rm -rf "$work/c"; cp -R "$site" "$work/c"; printf 'x' >> "$work/c/pool-testing/pikko_0.4.0~test202612131300_amd64.deb"
if sh "$here/verify-apt-site.sh" "$work/c" "$kr" --suite testing >/dev/null 2>&1; then fail "a changed testing pool file passed"; fi
rm -rf "$work/c"; cp -R "$site" "$work/c"; rm "$work/c/dists/testing/InRelease"
if sh "$here/verify-apt-site.sh" "$work/c" "$kr" --suite testing >/dev/null 2>&1; then fail "testing without InRelease passed"; fi
# a rebuild in place drops testing builds that are no longer given
build "$site" "$work/tdebs"
mkdir -p "$work/one"; cp "$work/tdebs"/*202612131300* "$work/one/"
build "$site" "$work/one"
find "$site/pool-testing" -name '*202612131200*' | grep -q . && fail "an old test build stayed in the pool"
grep -q '202612131200' "$site/dists/testing/main/binary-amd64/Packages" && fail "an old test build stayed in Packages"

# ---- testing-fetch.sh with a fake gh
fix="$work/fix"
mkdir -p "$fix" "$work/bin"
# every fixture build carries the signed list of its debs, signed with the throwaway key
export PIKKO_APT_KEYRING="$kr" PIKKO_EARLIER_DEBS="$work/no-earlier-builds"
mkrel() { # tag prerelease archs...
    tag=$1 pre=$2
    shift 2
    assets=""
    for a in "$@"; do
        make_deb "$fix/$tag" pikko "0.4.0~${tag#testing-}" "$a" 2>/dev/null || true
        assets="$assets{\"name\":\"pikko_x_$a.deb\"},"
    done
    mkdir -p "$fix/$tag"
    if ls "$fix/$tag"/*.deb >/dev/null 2>&1; then
        PIKKO_APT_SIGNING_KEY=$KEY sh "$here/debs-list.sh" sign "$fix/$tag/SHA256SUMS-debs.asc" "$tag" "$fix/$tag"/*.deb >/dev/null
    fi
    printf '{"assets":[%s{"name":"notes.txt"}]}\n' "$assets" > "$fix/$tag.json"
    echo "$tag $pre" >> "$fix/list"
}
: > "$fix/list"
mkrel testing-202612130900 true amd64 arm64
mkrel testing-202612131000 true amd64 arm64
mkrel testing-202612131100 true amd64 arm64
mkrel testing-202612131200 true amd64 arm64
mkrel testing-202612131300 true amd64          # still being published
mkrel testing-20261213 true amd64 arm64         # not a stamp: never touched
mkrel testing-202612130800 false amd64 arm64    # a full release by that name: never touched
mkrel v0.4.0 false amd64 arm64                  # a release: never touched
cat > "$work/bin/gh" <<'G'
#!/bin/sh
# fake gh: release list / view / download / delete
[ "$1" = release ] || exit 2
cmd=$2
shift 2
case "$cmd" in
list) awk '$2 == "true" { print $1 }' "$FIX/list" ;;
view) tag=$1; [ -f "$FIX/$tag.json" ] && jq -r '.assets[].name' "$FIX/$tag.json" ;;
download)
    tag=$1
    shift
    while [ "$#" -gt 0 ]; do [ "$1" = --dir ] && dir=$2; shift; done
    cp "$FIX/$tag"/* "$dir/" ;;
delete) echo "$1" >> "$FIX/deleted" ;;
*) exit 2 ;;
esac
G
chmod +x "$work/bin/gh"
export FIX="$fix" PATH="$work/bin:$PATH" GITHUB_REPOSITORY=example/repo
# the fake's `list` answers the --jq part itself, so the script's filters get plain tags
sh "$here/testing-fetch.sh" "$work/got" 3 >/dev/null || fail "testing-fetch failed"
n=$(find "$work/got" -name '*.deb' | wc -l | tr -d ' ')
[ "$n" = 6 ] || fail "wanted the 3 newest complete builds (6 debs), got $n: $(find "$work/got" -name '*.deb')"
[ -z "$(find "$work/got" -name '*202612131300*')" ] || fail "an incomplete build was fetched"
[ -z "$(find "$work/got" -name '*202612130900*')" ] || fail "a build beyond KEEP was fetched"
# a_build_whose_debs_it_did_not_make_stops_the_fetch
cp -R "$fix/testing-202612131200" "$work/keep"
make_deb "$work/elsewhere" pikko-other "0.4.0~202612131200" amd64
cp "$work/elsewhere/pikko-other_0.4.0~202612131200_amd64.deb" "$fix/testing-202612131200/pikko_0.4.0~202612131200_amd64.deb"
if sh "$here/testing-fetch.sh" "$work/got2" 3 >"$work/out" 2>&1; then fail "a test build with a deb from somewhere else was taken: $(cat "$work/out")"; fi
grep -q "testing-202612131200's packages are not the ones its build made" "$work/out" || fail "no reason given: $(cat "$work/out")"
# a_build_without_its_signed_list_is_left_out
rm -rf "$fix/testing-202612131200"; cp -R "$work/keep" "$fix/testing-202612131200"
rm "$fix/testing-202612131200/SHA256SUMS-debs.asc"
sh "$here/testing-fetch.sh" "$work/got3" 3 >"$work/out" 2>&1 || fail "a build without a list stopped the fetch: $(cat "$work/out")"
grep -q 'testing-202612131200 has no signed list' "$work/out" || fail "no warning for the missing list: $(cat "$work/out")"
[ -z "$(find "$work/got3" -name '*202612131200*')" ] || fail "a build without a list was fetched"
[ "$(find "$work/got3" -name '*.deb' | wc -l | tr -d ' ')" = 6 ] || fail "the next builds did not take its place: $(find "$work/got3" -name '*.deb')"
sh "$here/testing-fetch.sh" --prune 3 >/dev/null || fail "prune failed"
# the 3 newest tags (including the incomplete one, which is new) are kept; older ones go
[ "$(sort "$fix/deleted" | tr '\n' ' ')" = "testing-202612130900 testing-202612131000 " ] || fail "pruned: $(tr '\n' ' ' < "$fix/deleted")"
sh "$here/testing-fetch.sh" "$work/empty-none" 5 >/dev/null
if sh "$here/testing-fetch.sh" "$work/x" 0 >/dev/null 2>&1; then fail "KEEP 0 was accepted"; fi
echo "TESTING CHANNEL TEST OK"
