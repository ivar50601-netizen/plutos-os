#!/bin/sh
# Tests phase-fetch.sh with a fake `gh`. Run: sh core/packaging/release/phase-fetch-test.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
pf="$here/phase-fetch.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }
make_deb() { # outdir pkg version arch
    d=$(mktemp -d "$work/deb.XXXXXX")
    mkdir -p "$d/DEBIAN" "$1"
    printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: Test <test@example.invalid>\nDescription: test package\n' "$2" "$3" "$4" > "$d/DEBIAN/control"
    dpkg-deb -Zgzip --build "$d" "$1/$2_$3_$4.deb" >/dev/null
}
# Each fixture release carries the signed list of its debs, made with a throwaway key.
mkdir -m 700 "$work/gnupg"
GNUPGHOME="$work/gnupg" gpg --batch --quiet --pinentry-mode loopback --passphrase '' --quick-generate-key 'Pikko test key <test@example.invalid>' ed25519 sign never
GNUPGHOME="$work/gnupg" gpg --batch --export > "$work/keyring.gpg"
KEY=$(GNUPGHOME="$work/gnupg" gpg --batch --armor --export-secret-keys)
export PIKKO_APT_KEYRING="$work/keyring.gpg" PIKKO_EARLIER_DEBS="$work/no-earlier-builds"
# fixtures: $fix/<tag>.json (as `gh release view --json` prints), $fix/<tag>/*.deb and
# $fix/<tag>/SHA256SUMS-debs.asc
fix="$work/fix"
mkdir -p "$fix" "$work/bin"
release() { # tag published draft prerelease body archs...
    tag=$1 pub=$2 draft=$3 pre=$4 body=$5
    shift 5
    assets=""
    for a in "$@"; do
        make_deb "$fix/$tag" pikko "${tag#v}-1" "$a"
        assets="$assets{\"name\":\"pikko_${tag#v}-1_$a.deb\"},"
    done
    PIKKO_APT_SIGNING_KEY=$KEY sh "$here/debs-list.sh" sign "$fix/$tag/SHA256SUMS-debs.asc" "$tag" "$fix/$tag"/*.deb >/dev/null
    printf '{"isDraft":%s,"isPrerelease":%s,"publishedAt":"%s","body":%s,"assets":[%s{"name":"notes.txt"}]}\n' \
        "$draft" "$pre" "$pub" "$(printf '%s' "$body" | jq -Rs .)" "$assets" > "$fix/$tag.json"
}
cat > "$work/bin/gh" <<'G'
#!/bin/sh
# fake gh: release view TAG ... / release download TAG --pattern P --dir D
[ "$1" = release ] || exit 2
cmd=$2 tag=$3
shift 3
case "$cmd" in
view) [ -f "$FIX/$tag.json" ] && cat "$FIX/$tag.json" ;;
download)
    while [ "$#" -gt 0 ]; do [ "$1" = --dir ] && dir=$2; shift; done
    [ -d "$FIX/$tag" ] && cp "$FIX/$tag"/* "$dir/" ;;
*) exit 2 ;;
esac
G
chmod +x "$work/bin/gh"
export FIX="$fix" PATH="$work/bin:$PATH" GITHUB_REPOSITORY=example/repo
now=$(date -u -d 2026-12-10T12:00:00Z +%s)
export PIKKO_NOW="$now"

release v0.5.0 2026-12-10T05:00:00Z false false "Notes" amd64 arm64      # 7 h  -> 10
release v0.4.0 2026-12-09T08:00:00Z false false "Notes" amd64 arm64      # 28 h -> 25
release v0.3.0 2026-12-01T00:00:00Z false false "Notes" amd64 arm64      # old  -> 100
release v0.4.1 2026-12-10T10:00:00Z false false "Phasing: immediate
more" amd64 arm64                                                          # immediate -> 100
release v0.4.2 2026-12-10T10:00:00Z false false "Intro
Phasing: immediate" amd64 arm64                                            # not the first line -> 10
release v0.6.0 2026-12-10T11:00:00Z false true "Notes" amd64 arm64        # pre-release
release v0.6.1 2026-12-10T11:00:00Z true false "Notes" amd64 arm64        # draft
release v0.7.0 2026-12-10T11:00:00Z false false "Notes" amd64             # arm64 not attached yet

# age_and_immediate_notes_line_set_the_percentage
pool="$work/pool"; table="$work/table"
sh "$pf" "$pool" "$table" v0.5.0 v0.4.0 v0.3.0 v0.4.1 v0.4.2 >/dev/null 2>&1 || fail "fetch failed"
for want in "pikko 0.5.0-1 10" "pikko 0.4.0-1 25" "pikko 0.3.0-1 100" "pikko 0.4.1-1 100" "pikko 0.4.2-1 10"; do
    [ "$(grep -cxF "$want" "$table")" = 2 ] || fail "table lacks '$want' for both architectures: $(cat "$table")"
done
[ "$(wc -l < "$table" | tr -d ' ')" = 10 ] || fail "unexpected table size"
[ -f "$pool/pikko_0.5.0-1_arm64.deb" ] || fail "arm64 deb not in the pool"
[ -f "$pool/pikko_0.3.0-1_amd64.deb" ] || fail "amd64 deb not in the pool"

# phase_skips_drafts_prereleases_unfinished_and_unknown_releases
rm -rf "$pool" "$table"
sh "$pf" "$pool" "$table" v0.6.0 v0.6.1 v0.7.0 v9.9.9 >/dev/null 2>&1 || fail "fetch refused on skippable releases"
[ ! -s "$table" ] || fail "a skipped release got a row: $(cat "$table")"
ls "$pool"/*.deb >/dev/null 2>&1 && fail "a skipped release is in the pool"

# a_release_whose_debs_its_build_did_not_make_stops_the_job
release v0.8.0 2026-12-09T08:00:00Z false false "Notes" amd64 arm64
d=$(mktemp -d "$work/deb.XXXXXX"); mkdir -p "$d/DEBIAN"
printf 'Package: pikko\nVersion: 0.8.0-1\nArchitecture: amd64\nMaintainer: Test <test@example.invalid>\nDescription: built somewhere else\n' > "$d/DEBIAN/control"
dpkg-deb -Zgzip --build "$d" "$fix/v0.8.0/pikko_0.8.0-1_amd64.deb" >/dev/null
rm -rf "$pool" "$table"
if sh "$pf" "$pool" "$table" v0.5.0 v0.8.0 >"$work/out" 2>&1; then fail "a deb from somewhere else was taken: $(cat "$work/out")"; fi
grep -q "v0.8.0's packages are not the ones its build made" "$work/out" || fail "no reason given: $(cat "$work/out")"
grep -q 'pikko 0.8.0-1' "$table" && fail "the refused release got a row"
ls "$pool"/pikko_0.8.0* >/dev/null 2>&1 && fail "the refused release is in the pool"
# an_extra_deb_stops_it_too
release v0.8.1 2026-12-09T08:00:00Z false false "Notes" amd64 arm64
cp "$fix/v0.8.0/pikko_0.8.0-1_amd64.deb" "$fix/v0.8.1/"
rm -rf "$pool" "$table"
if sh "$pf" "$pool" "$table" v0.8.1 >/dev/null 2>&1; then fail "an extra deb was taken"; fi
# a_release_without_its_signed_list_is_left_out
release v0.8.2 2026-12-09T08:00:00Z false false "Notes" amd64 arm64
rm "$fix/v0.8.2/SHA256SUMS-debs.asc"
rm -rf "$pool" "$table"
sh "$pf" "$pool" "$table" v0.5.0 v0.8.2 >"$work/out" 2>&1 || fail "a release without a list stopped the job: $(cat "$work/out")"
grep -q 'v0.8.2 has no signed list' "$work/out" || fail "no warning for the missing list: $(cat "$work/out")"
grep -q 'pikko 0.8.2-1' "$table" && fail "a release without a list got a row"
[ "$(grep -c 'pikko 0.5.0-1' "$table")" = 2 ] || fail "the release with a list lost its rows"
# --debs mode writes rows for debs already on disk
rm -f "$table"
sh "$pf" --debs "$table" 10 "$fix/v0.5.0/pikko_0.5.0-1_amd64.deb" || fail "--debs failed"
[ "$(cat "$table")" = "pikko 0.5.0-1 10" ] || fail "--debs row: $(cat "$table")"
if sh "$pf" --debs "$table" 10 "$work/missing.deb" >/dev/null 2>&1; then fail "--debs accepted a missing deb"; fi
echo "PHASE FETCH TEST OK"
