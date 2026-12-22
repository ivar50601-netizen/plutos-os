# pap-schema

The wire format of the Plutos Agent Protocol (PAP): the Protocol Buffers
schema, the fixed 28-byte frame header, the per-stream string table, snapshot
parts and the JSON debug mirror.

- Schema: [`proto/pap-v1.proto`](proto/pap-v1.proto)
- Licence: Apache-2.0

`src/gen/` is generated from the schema and committed. After changing the
schema, regenerate it with `PAP_REGEN=1 cargo test -p pap-schema --test regen`;
no system `protoc` is needed.

## Tests and CI

`cargo test -p pap-schema` runs the codec and ring tests, `regen` (the
committed `src/gen/` matches the schema) and `frozen` (no field or enum number
in `tests/frozen-fields.txt` changed). When you add a field, freeze its number
with `PAP_FREEZE=1 cargo test -p pap-schema --test frozen`.

The `pap` job in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)
runs these tests on every pull request that is not a draft, and checks the C
bindings made from the same schema (`desktop/pap-qt/regen.sh --check`). The
conformance app ([`core/pap-conformance`](../pap-conformance)) needs a
compositor, so it runs in full runs only: the `os-labwc` job, rig tests
`pap_conformance` and `pap_qt`.

