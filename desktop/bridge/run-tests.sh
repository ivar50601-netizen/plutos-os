#!/usr/bin/env bash
# Tests, lints and the generated-TypeScript check for pikko-bridge.
# `cargo test` regenerates desktop/ui/src/gen; the committed copy must match.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

gen=desktop/ui/src/gen

# ts-rs resolves `export_to` against TS_RS_EXPORT_DIR; set, it would write
# the generated files somewhere other than $gen.
if [ -n "${TS_RS_EXPORT_DIR+x}" ]; then
    echo "FAIL: TS_RS_EXPORT_DIR is set; unset it so the TypeScript types go to $gen" >&2
    exit 1
fi

# First, before anything regenerates them: are the files on disk current?
cargo test --manifest-path desktop/Cargo.toml -p pikko-bridge --test decode bindings_are_current

# The tests below write the TypeScript types. In the rig the commands run as
# its own user (`ubuntu`), who may not own the checkout and so cannot write
# $gen: the files then go to a scratch folder, and are compared with $gen
# once the tests have run (the bindings_are_current test above has already
# checked that no file is stale or missing). `export_to` is "../../ui/src/gen/" relative to
# the export base, so a base two levels below the scratch folder puts them
# at <scratch>/ui/src/gen.
scratch=""
if { : >"$gen/.write-probe"; } 2>/dev/null; then
    rm -f "$gen/.write-probe"
else
    scratch="$(mktemp -d "${TMPDIR:-/tmp}/pikko-bridge-gen.XXXXXX")"
    trap 'rm -rf "$scratch"' EXIT
    mkdir -p "$scratch/a/bindings"
    export TS_RS_EXPORT_DIR="$scratch/a/bindings"
    echo "note: $gen is not writable here; the tests write to a scratch folder and it is compared with $gen"
fi

cargo test --manifest-path desktop/Cargo.toml -p pikko-bridge
if [ -n "$scratch" ]; then
    unset TS_RS_EXPORT_DIR
    # One way: $gen also holds files other crates generate (apps/).
    [ -d "$scratch/ui/src/gen" ] || { echo "FAIL: nothing exported to $scratch" >&2; exit 1; }
    stale=0
    while IFS= read -r f; do
        if ! cmp -s "$scratch/ui/src/gen/$f" "$gen/$f"; then
            echo "differs or missing: $gen/$f" >&2
            stale=1
        fi
    done < <(cd "$scratch/ui/src/gen" && find . -type f | sort)
    if [ "$stale" -ne 0 ]; then
        echo "FAIL: $gen differs from the Rust types; commit the regenerated files" >&2
        exit 1
    fi
fi
cargo clippy --manifest-path desktop/Cargo.toml -p pikko-bridge --all-targets -- -D warnings

# Then: are they committed? (Skipped where git is missing, as in the rig;
# the first check above already compared the files on disk.)
if command -v git >/dev/null 2>&1; then
    if ! git diff --exit-code -- "$gen"; then
        echo "FAIL: $gen differs from the Rust types; commit the regenerated files" >&2
        exit 1
    fi
    untracked="$(git ls-files --others --exclude-standard -- "$gen")"
    if [ -n "$untracked" ]; then
        echo "FAIL: generated files not committed:" >&2
        echo "$untracked" >&2
        exit 1
    fi
else
    echo "note: git not installed; skipped the committed-copy check" >&2
fi
echo "BRIDGE TESTS PASSED"
