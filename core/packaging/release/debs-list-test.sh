#!/bin/sh
# Tests debs-list.sh with throwaway keys made here (never the real one).
# Needs gpg, gpgv, dpkg-deb, sha256sum. Run: sh core/packaging/release/debs-list-test.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dl="$here/debs-list.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }
make_deb() { # outdir pkg version arch [description]
    d=$(mktemp -d "$work/deb.XXXXXX")
    mkdir -p "$d/DEBIAN" "$1"
    printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: Test <test@example.invalid>\nDescription: %s\n' "$2" "$3" "$4" "${5:-test package}" > "$d/DEBIAN/control"
    dpkg-deb -Zgzip --build "$d" "$1/$2_$3_$4.deb" >/dev/null
}
new_key() { # dir -> armored secret key on stdout; public keyring in dir/keyring.gpg
    mkdir -m 700 "$1"
    GNUPGHOME="$1" gpg --batch --quiet --pinentry-mode loopback --passphrase '' --quick-generate-key 'Pikko test key <test@example.invalid>' ed25519 sign never
    GNUPGHOME="$1" gpg --batch --export > "$1/keyring.gpg"
    GNUPGHOME="$1" gpg --batch --armor --export-secret-keys
}
KEY=$(new_key "$work/k1")
OTHER=$(new_key "$work/k2")
export PIKKO_APT_KEYRING="$work/k1/keyring.gpg" PIKKO_EARLIER_DEBS="$work/earlier"
: > "$work/earlier"

# A build of two debs and its signed list, as release.yml and testing.yml make them.
make_deb "$work/build" pikko 1.0.0 amd64
make_deb "$work/build" pikko 1.0.0 arm64
PIKKO_APT_SIGNING_KEY=$KEY sh "$dl" sign "$work/list.asc" v1.0.0 "$work/build"/*.deb >/dev/null || fail "sign failed"
grep -q '^Tag: v1.0.0$' "$work/list.asc" || fail "the list does not name its tag"
fetched() { # name -> a fresh directory holding the build's debs and its list, as downloaded
    rm -rf "${work:?}/${1:?}"; mkdir -p "$work/$1"
    cp "$work/build"/*.deb "$work/list.asc" "$work/$1/"
    mv "$work/$1/list.asc" "$work/$1/SHA256SUMS-debs.asc"
}
check() { sh "$dl" check "$@" >/dev/null 2>"$work/err"; }

# the_build_s_own_debs_pass
fetched ok
check v1.0.0 "$work/ok" || fail "the build's own debs were refused: $(cat "$work/err")"
# GitHub renames ~ to . in asset names: only the contents count, not the names
mv "$work/ok/pikko_1.0.0_amd64.deb" "$work/ok/renamed.deb"
check v1.0.0 "$work/ok" || fail "a renamed deb was refused"

# a_deb_from_somewhere_else_is_refused (same name, other contents)
fetched swapped
make_deb "$work/elsewhere" pikko 1.0.0 amd64 "built somewhere else"
cp "$work/elsewhere/pikko_1.0.0_amd64.deb" "$work/swapped/"
if check v1.0.0 "$work/swapped"; then fail "a deb from somewhere else passed"; fi
grep -q 'not the ones' "$work/err" || fail "refusal reason: $(cat "$work/err")"

# an_extra_deb_is_refused
fetched extra
cp "$work/elsewhere/pikko_1.0.0_amd64.deb" "$work/extra/pikko-extra_1.0.0_amd64.deb"
if check v1.0.0 "$work/extra"; then fail "an extra deb passed"; fi

# a_missing_deb_is_refused
fetched missing
rm "$work/missing/pikko_1.0.0_arm64.deb"
if check v1.0.0 "$work/missing"; then fail "a build with a deb missing passed"; fi

# another_build_s_list_is_refused
fetched moved
if check v1.0.1 "$work/moved"; then fail "v1.0.0's list and debs passed as v1.0.1"; fi

# a_list_signed_by_another_key_is_refused
fetched forged
cp "$work/elsewhere/pikko_1.0.0_amd64.deb" "$work/forged/"
PIKKO_APT_KEYRING="$work/k2/keyring.gpg" PIKKO_APT_SIGNING_KEY=$OTHER sh "$dl" sign "$work/forged/SHA256SUMS-debs.asc" v1.0.0 "$work/forged"/*.deb >/dev/null \
    || fail "signing with the other key against its own keyring failed"
if check v1.0.0 "$work/forged"; then fail "a list signed by another key passed"; fi
grep -q 'not signed by a key' "$work/err" || fail "refusal reason: $(cat "$work/err")"

# a_changed_list_is_refused
fetched edited
sed -i 's/^Tag: v1.0.0$/Tag: v1.0.1/' "$work/edited/SHA256SUMS-debs.asc"
grep -q '^Tag: v1.0.1$' "$work/edited/SHA256SUMS-debs.asc" || fail "the edit did not apply"
if check v1.0.1 "$work/edited"; then fail "an edited list passed"; fi
grep -q 'not signed by a key' "$work/err" || fail "refusal reason: $(cat "$work/err")"

# lines_outside_the_signature_count_for_nothing
fetched appended
cp "$work/elsewhere/pikko_1.0.0_amd64.deb" "$work/appended/pikko-extra_1.0.0_amd64.deb"
printf '%s  pikko-extra_1.0.0_amd64.deb\n' "$(sha256sum "$work/elsewhere/pikko_1.0.0_amd64.deb" | cut -d' ' -f1)" >> "$work/appended/SHA256SUMS-debs.asc"
if check v1.0.0 "$work/appended"; then fail "a hash appended after the signature was trusted"; fi

# no_list_exits_3_unless_the_tag_is_an_earlier_build
fetched none
rm "$work/none/SHA256SUMS-debs.asc"
rc=0; check v1.0.0 "$work/none" || rc=$?
[ "$rc" = 3 ] || fail "no list: exit $rc, wanted 3"
for deb in "$work/build"/*.deb; do printf '%s  v1.0.0  %s\n' "$(sha256sum "$deb" | cut -d' ' -f1)" "$(basename "$deb")"; done > "$work/earlier"
check v1.0.0 "$work/none" || fail "an earlier build's own debs were refused: $(cat "$work/err")"
cp "$work/elsewhere/pikko_1.0.0_amd64.deb" "$work/none/"
if check v1.0.0 "$work/none"; then fail "a deb from somewhere else passed as an earlier build's"; fi
rc=0; check v9.9.9 "$work/none" || rc=$?
[ "$rc" = 3 ] || fail "a tag not in the earlier list: exit $rc, wanted 3"

# sign_refuses_a_key_the_keyring_does_not_know, and needs a key at all
if PIKKO_APT_SIGNING_KEY=$OTHER sh "$dl" sign "$work/x.asc" v1.0.0 "$work/build"/*.deb >/dev/null 2>&1; then fail "signed with a key the keyring does not have"; fi
if env -u PIKKO_APT_SIGNING_KEY -u PIKKO_APT_GPG_KEY_ID sh "$dl" sign "$work/y.asc" v1.0.0 "$work/build"/*.deb >/dev/null 2>&1; then fail "signed with no key"; fi
if PIKKO_APT_SIGNING_KEY=$KEY sh "$dl" sign "$work/z.asc" v1.0.0 "$work/nope.deb" >/dev/null 2>&1; then fail "listed a deb that does not exist"; fi

# the real earlier list is well formed: 64-hex hash, tag, name, and only .deb names
awk '!/^#/ && NF { if ($1 !~ /^[0-9a-f]{64}$/ || $2 !~ /^(v[0-9]+\.[0-9]+\.[0-9]+|testing-[0-9]{12})$/ || $3 !~ /\.deb$/ || NF != 3) { print; bad = 1 } } END { exit bad }' "$here/earlier-debs.sha256" \
    || fail "earlier-debs.sha256 has a malformed line"
echo "DEBS LIST TEST OK"
