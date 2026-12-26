#!/bin/sh
# Signs and verifies the Plutos OS image checksums with minisign (plan Task 18).
#   sign.sh ISO_DIR                 writes ISO_DIR/SHA256SUMS.minisig for ISO_DIR/SHA256SUMS
#   sign.sh --verify PUBKEY ISO_DIR checks the signature, then every file listed in SHA256SUMS
# The secret key is the repository secret PIKKO_IMAGE_SIGNING_KEY, passed in the
# environment as the contents of an unencrypted minisign secret key file. It is written
# only to a private temporary file (mode 600) that is removed on exit, and it is never
# printed or put on a command line. The matching public key is os/keys/pikko-image.pub
# (the founder creates the pair; see os/keys/PIKKO-IMAGE-KEY-PLACEHOLDER.md).
# This script never creates a key.
set -eu
umask 077

usage() {
    echo "usage: sign.sh ISO_DIR | sign.sh --verify PUBKEY ISO_DIR" >&2
    exit 2
}
need() { command -v "$1" >/dev/null 2>&1 || { echo "sign.sh: $1 is not installed" >&2; exit 1; }; }
sumcheck() { # in the current directory
    if command -v sha256sum >/dev/null 2>&1; then sha256sum -c --status SHA256SUMS; else shasum -a 256 -c SHA256SUMS >/dev/null 2>&1; fi
}

verify() { # PUBKEY DIR
    pub=$1 dir=$2
    [ -s "$pub" ] || { echo "sign.sh: no public key at $pub" >&2; exit 1; }
    [ -s "$dir/SHA256SUMS" ] || { echo "sign.sh: no SHA256SUMS in $dir" >&2; exit 1; }
    [ -s "$dir/SHA256SUMS.minisig" ] || { echo "sign.sh: no SHA256SUMS.minisig in $dir" >&2; exit 1; }
    need minisign
    minisign -V -q -p "$pub" -m "$dir/SHA256SUMS" -x "$dir/SHA256SUMS.minisig" || { echo "sign.sh: the signature on SHA256SUMS does not verify" >&2; exit 1; }
    (cd "$dir" && sumcheck) || { echo "sign.sh: a file does not match SHA256SUMS" >&2; exit 1; }
    echo "sign.sh: signature and checksums verify"
}

sign() { # DIR
    dir=$1
    [ -s "$dir/SHA256SUMS" ] || { echo "sign.sh: no SHA256SUMS in $dir" >&2; exit 1; }
    [ -n "${PIKKO_IMAGE_SIGNING_KEY:-}" ] || { echo "sign.sh: PIKKO_IMAGE_SIGNING_KEY is not set (the founder stores the minisign secret key as that repository secret)" >&2; exit 1; }
    need minisign
    keyfile=$(mktemp)
    trap 'rm -f "$keyfile"' EXIT
    printf '%s\n' "$PIKKO_IMAGE_SIGNING_KEY" >"$keyfile"
    rm -f "$dir/SHA256SUMS.minisig"
    minisign -S -s "$keyfile" -m "$dir/SHA256SUMS" -x "$dir/SHA256SUMS.minisig" -t "Plutos OS image checksums" >/dev/null ||
        { echo "sign.sh: minisign could not sign (is the secret an unencrypted minisign key?)" >&2; exit 1; }
    [ -s "$dir/SHA256SUMS.minisig" ] || { echo "sign.sh: no signature was written" >&2; exit 1; }
    echo "sign.sh: wrote $dir/SHA256SUMS.minisig"
}

case "${1:-}" in
    --verify) [ "$#" -eq 3 ] || usage; verify "$2" "$3" ;;
    -*|"") usage ;;
    *) [ "$#" -eq 1 ] || usage; sign "$1" ;;
esac
