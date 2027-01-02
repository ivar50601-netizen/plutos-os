# pap-tree

The consumer side of the Plutos Agent Protocol (PAP). An app (the provider)
sends frames describing what is on its screen; this crate keeps a mirror of
that tree, compares mirrors, and writes the short lines the model reads.

- Schema: [`core/pap-schema/proto/pap-v1.proto`](../pap-schema/proto/pap-v1.proto)
- Conformance checks: [`core/pap-conformance`](../pap-conformance)
- Licence: Apache-2.0

## What it does

- **Mirror** (`Mirror`): applies frames from a surface (snapshots in parts,
  diffs, text deltas, settle and activated frames). Frames are untrusted: a
  bad one is refused whole and asks for a resync. Memory stays bounded by
  `MAX_NODES`, `MAX_TREE_BYTES` and `MAX_VALUE_BYTES`.
- **Diffs** (`diff`, `Mirror::to_snapshot`): turn two mirrors into one diff
  body, and a mirror into snapshot parts.
- **Outline** (`outline_line`, `outline_diff`, `compact_outline`,
  `outline_children`, `Refs`): the lines the model reads, such as
  `~ [save] button "Save" enabled`, and the `[key]` or `[#id]` names it uses
  to point at a node.
- **Wait-for** (`waitfor::parse`, `Waiter`): reads conditions such as
  `node save enabled` or `settled 150` and checks them on every applied frame.
- **Care with words** (`node_risk`, `names_secret`, `names_card_field`,
  `hide_card_numbers`, `Site`, `site_of`): what counts as a risky action, a
  secret or card field, and which site a web page belongs to.

The crate docs in [`src/lib.rs`](src/lib.rs) describe the main parts; the
`pub use` lines there list every public item.

## Feature `test-hooks`

`test-hooks` is a test seam and must never be in a shipped build. Only with it
does a `Waiter` on a bare `Mirror` see an app's idle stamp
(`Settle.test_sent_unix_us`).

## Tests

From the repository root:

```sh
cargo +1.93.1 test --manifest-path core/Cargo.toml -p pap-tree --locked
cargo +1.93.1 test --manifest-path core/Cargo.toml -p pap-tree --features test-hooks --locked
```

The tests are in [`tests/`](tests), one file per part (`mirror`, `outline`,
`outline_children`, `outline_find`, `waitfor`, `risk`, `site`, `web`). CI runs
the crate's tests without the feature, and the library and `waitfor` tests
with it. It formats and lints the whole `core` workspace, which includes this
crate:

```sh
cargo fmt --manifest-path core/Cargo.toml --all --check
cargo +1.93.1 clippy --manifest-path core/Cargo.toml --workspace --all-targets --locked -- -D warnings
```
