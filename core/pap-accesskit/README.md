# pap-accesskit

The Plutos Agent Protocol (PAP) for toolkits that already speak AccessKit: it
turns their tree updates into PAP frames and PAP invokes into AccessKit action
requests.

On Linux, `PapAdapter` puts a window's tree on its `plutos_agent_v1` ring, as
AccessKit's own adapters put it on the platform's accessibility bus: make one
per window (after the surface has its `xdg_toplevel` role) and give it every
`TreeUpdate`. The conversion alone works without a desktop:

    cargo run -p pap-accesskit --example hello

## The app's part

The adapter never commits the app's surface and never runs the app's action
handlers on its own thread. The app gives it a callback:

    adapter.set_needs_app(move || loop_proxy.wake());

The adapter calls it (from its thread) when a reader's request waits, or when
frames wait for a surface commit. The app answers on its own thread with its
next turn: `adapter.update_if_active(|| tree)`, then its normal surface
commit. Inside `update_if_active` the adapter hands the waiting requests to
the app's handlers first, so the update shows what they did and each answer
names the frame that shows it; handlers do what they are asked there and
then. An app that doesn't answer has its requests refused `late` at their
deadline, and the reader takes its window as quiet.

## Wayland backends

The adapter's thread never reads the app's socket: events for its queue wake
it when the app's own loop reads them. That waking is wayland-client's Rust
backend's (its default). An app on libwayland's backend (wayland-client's
`system` feature, which winit's `wayland-dlopen` and toolkits that hand EGL a
`wl_display` use) must call `adapter.after_read()` after each read of its
socket, or the adapter hears nothing. This has not been tried with a winit
app in the rig yet.

## Tests and CI

`cargo test -p pap-accesskit` runs the tests of the conversion, the invokes
and the ring, with no compositor.
The `pap` job in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)
runs them on every pull request that is not a draft.

`examples/conformance.rs` is a small AccessKit app with a window that passes
the PAP conformance app (`core/pap-conformance`). The rig runs it in
`desktop/docker/cc-tests/t_pap_conformance.sh`, which the `os-labwc` job runs
in full runs (pushes to `release/**` and `integration-*` branches). On its
own: `desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh pap_conformance`.

## More

- Licence: Apache-2.0
