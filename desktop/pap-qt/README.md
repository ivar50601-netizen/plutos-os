# pap-qt

The Qt 6 provider for the Plutos Agent Protocol (PAP). It is a Qt accessibility
bridge plugin (key `pap`): Qt loads it into a Qt app, and it puts each of the
app's windows on a `plutos_agent_v1` ring, as a live tree an assistant can read
and act on by name. The app needs no changes.

- Schema: [`core/pap-schema/proto/pap-v1.proto`](../../core/pap-schema/proto/pap-v1.proto)
- Conformance checks: [`core/pap-conformance`](../../core/pap-conformance)
- Licence: Apache-2.0

It works only on Wayland, only where the compositor offers
`plutos_agent_provider_v1` (`pikko-labwc` does), and only on the Qt version it
was built for: it calls Qt's private virtuals, and on another Qt it prints one
line on stderr and starts nothing. Anywhere else it does nothing. While nobody
observes a window it walks and sends nothing. The comments at the top of
[`src/bridge.cpp`](src/bridge.cpp) say how it works in full.

## Build

You need CMake, Qt 6.5 or later with its private headers (they give the
window's `wl_surface`), `wayland-client` and `wayland-scanner`, and
`libprotobuf-c`. On Ubuntu, as the rig's image installs them
([`desktop/docker/rig.Dockerfile`](../docker/rig.Dockerfile)):

```sh
sudo apt install cmake qt6-base-dev qt6-base-private-dev qt6-wayland \
  qt6-qpa-plugins libprotobuf-c-dev protobuf-c-compiler libwayland-dev
```

Then, from the repository root:

```sh
cmake -S desktop/pap-qt -B build
cmake --build build
```

This makes `build/plugins/accessiblebridge/libpap-qt.so`, the plugin, and
`build/pap-qt-ring-check`, a test of the plugin's C ring against the Rust
consumer. [`CMakeLists.txt`](CMakeLists.txt) has the target list.

## Use it in a Qt app

Put the plugins folder on the app's `QT_PLUGIN_PATH` and run it on Wayland:

```sh
QT_QPA_PLATFORM=wayland QT_PLUGIN_PATH=$PWD/build/plugins python3 my_app.py
```

Qt loads the plugin from `<plugin path>/accessiblebridge/` when the app enters
its event loop. `PLUTOS_PAP_QT_DEBUG=1` prints what the bridge does (never any
text of the window). `PLUTOS_PAP_RING_BYTES` sets the ring's size (256 KiB by
default) and `PLUTOS_PAP_QT_POLL_MS` the slow check for changes that send no
Qt event (500 ms by default; 0 turns it off).

An app can offer its own verbs, beyond the standard ones such as press. It
declares them in its window's `papVerbs` property and answers them in a
`papInvoke` slot; [`desktop/docker/rig/practice/practice_qt.py`](../docker/rig/practice/practice_qt.py)
(its `conformance` page) is an example, and [`src/tree.cpp`](src/tree.cpp) and
[`src/bridge.cpp`](src/bridge.cpp) say what is read.

## The C bindings of the schema

The plugin is C and C++, so it uses protobuf-c bindings of the schema
(`src/pap.pb-c.c` and `src/pap.pb-c.h`). They are generated and committed, so
building the plugin needs no `protoc-c`. After the schema changes:

```sh
sudo apt install protobuf-c-compiler python3
desktop/pap-qt/regen.sh          # regenerate them, then commit
desktop/pap-qt/regen.sh --check  # fail when the committed copy is stale
```

[`regen.sh`](regen.sh) explains why the schema is first turned into a proto2
copy for `protoc-c`. CI runs `regen.sh --check` on every pull request that is
not a draft (the `pap` job in
[`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)).

## Tests

The conformance check needs a compositor, so the test runs in the rig, in full
CI runs (see "In CI" in the conformance
[README](../../core/pap-conformance/README.md)). On its own:

```sh
desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh pap_qt
```

[`desktop/docker/cc-tests/t_pap_qt.sh`](../docker/cc-tests/t_pap_qt.sh) builds
the plugin, then checks that the C bindings are current, that the C ring and
the Rust consumer agree, that a PySide6 practice app read through the plugin
passes `pap-conformance`, that a password field arrives secure and its text is
in no frame, and that the plugin starts nothing on another Qt version.
