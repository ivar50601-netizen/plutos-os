# pap-page

The Plutos Agent Protocol (PAP) for pages. A web page or built-in app sends its
tree as JSON frames; this crate holds the contract those frames follow, checks
them against PAP's limits, and encodes them as PAP protobuf frames
([`pap-schema`](../pap-schema)).

- Licence: Apache-2.0

## What is here

- **The contract** ([`src/types.rs`](src/types.rs)): the JSON types of a page's
  frames (`PapPageFrame`, `PapPageInvoke`, `PapPageResult`, `PapHostEvent` and
  friends) and the checks on them (`check_frame`, `check_result`). A page is
  untrusted: unknown fields are refused, and sizes and ids are capped.
  `decode_frame` also refuses a frame that is not in its canonical form.
- **The encoder** ([`src/encode.rs`](src/encode.rs)): turns one page's frames
  into PAP protobuf (`OnePage`, `diff_parts`, `node_pb`). It drops the hidden
  bit and never lets a page name its own site.
- **Browser messages** ([`src/browser.rs`](src/browser.rs)): the messages
  between the browser add-on's native host and `pikko-input-helper`.

## Who uses it

- `pikko-app-bridge` ([`desktop/app-bridge`](../../desktop/app-bridge)) checks
  the frames of the built-in apps.
- `pikko-web-host` ([`desktop/web-host`](../../desktop/web-host)) encodes them.
- `pikko-input-helper` and `pikko-browser-host` use the browser messages.

All of them check and encode a page with the same code, so a page is held to
one set of rules wherever it runs.

## TypeScript types

The page's side is written in TypeScript, so the contract's types are generated
from the Rust ones with [ts-rs](https://crates.io/crates/ts-rs) into
[`desktop/ui/src/gen/apps/`](../../desktop/ui/src/gen/apps). Running the tests
writes those files, so after changing a type in `src/types.rs`:

```sh
cargo +1.93.1 test --manifest-path core/Cargo.toml -p pap-page --locked
git status desktop/ui/src/gen   # commit what changed
```

The test `generated_types_are_byte_identical` in
[`tests/page.rs`](tests/page.rs) checks that the committed files match what the
types generate, and CI runs `git diff --exit-code -- desktop/ui/src/gen` after
the tests.

## Tests

```sh
cargo +1.93.1 test --manifest-path core/Cargo.toml -p pap-page --locked
```

[`tests/page.rs`](tests/page.rs) covers the contract, the encoder and the
generated types; [`tests/browser.rs`](tests/browser.rs) covers the browser
messages.
