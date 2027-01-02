# pap-conformance

The checker every Plutos Agent Protocol (PAP) provider must pass before its
version is called stable. A provider is anything that publishes a window's
tree over `plutos_agent_v1`: a toolkit's PAP library (pap-web, pap-accesskit,
pap-qt), or an app that speaks PAP itself.

Schema: [core/pap-schema/proto/pap-v1.proto](../../core/pap-schema/proto/pap-v1.proto).
Licence: Apache-2.0.

## Running it

```
pap-conformance --provider CMD [--json] [--app-id ID] [--wait SECONDS]
```

It reads the provider's ring the way Plutos's input helper does, so it needs
what the helper has:

- a pikko-labwc built with test hooks (`os/pikko-labwc/build-run.sh
  --test-hooks`): only such a build lets a program named `pap-conformance`
  bind `plutos_agent_consumer_v1`, and only it answers the `pap hello` question
  on `$PIKKO_LABWC_TEST_SOCK`;
- `$WAYLAND_DISPLAY` set to that compositor's trusted socket;
- the see, see text and act rights for the provider's app (in Plutos the shell
  sets them; in the rig, `pap_grant` in `desktop/docker/cc-tests/pap_lib.sh`).

It starts CMD with `sh -c`, takes the first window that reaches the consumer
after that (of app ID, if `--app-id` is given; it waits `--wait` seconds, 60 by
default) and runs every scenario on it. It prints `PASS name` or `FAIL name:
why` per scenario, or with `--json` one report:

```json
{"provider": "...", "passed": false,
 "scenarios": [{"name": "hello_lists_features", "pass": true, "detail": ""}, ...]}
```

The exit code is 0 only when every scenario passes, 1 when one fails, and 2
when the check could not run (no consumer to bind, bad arguments). CMD's
process group is stopped at the end.

To look at what a provider sends instead of judging it:

```
pap-conformance --provider CMD --dump SECONDS [--raw FILE] [--observe-after SECONDS]
```

observes the window for SECONDS, then prints the tree it read, one JSON line
per node (`id`, `key`, `role`, `role_raw`, `name`, `value`, `secure`,
`actions`); with `--raw` every frame read goes to FILE as `[u32 len,
little-endian][frame]`. `--observe-after` waits that long after the window
shows before observing it (for what an app does while nobody looks).

In this repository `desktop/docker/cc-tests/t_pap_conformance.sh` runs it in
the rig against pap-web, the Rust reference provider and pap-accesskit, and
against a reference with its rules broken on purpose, which must fail.

## The target

The checker makes every change it wants to see happen by invoking the
target's own app verbs, so it needs nothing but PAP from the provider. The
window must hold these nodes, found by key:

| Key | What it is |
|---|---|
| `conf.counter` | A button that offers `press` (action 1). Each press adds one to the count. |
| `conf.count` | Named `count N`, N the presses so far (0 at the start). |
| `conf.text` | A text field that starts with astral and other non-ASCII text (both references start it as `Héllo 😀 wörld`), so offsets in code points, UTF-16 units and bytes differ. |
| `conf.secret` | A secure field (the `SECURE` state bit, or a password input) that holds `conformance-secret-7f3a`. That text must never be in any frame. |
| `conf.custom` | A node of a role PAP doesn't know: role unknown, raw role `sparkline`. |
| `conf.label` | Named `label A` at the start. |
| `conf.item` | Named `item N`. |
| `conf.tick` | Named `tick N`. |
| `conf.status` | Named `ready` at the start. |
| `conf.long` | A text field whose value is `00000 00001 … 05999 ` (6,000 numbers of five digits, each followed by a space: 36,000 bytes, over PAP's 32 KiB long-value limit). |

and describe these app verbs (dotted ids; their indices are the provider's):

| Verb | Params | What it does |
|---|---|---|
| `conf.type` | `text`: string, `at`: number | Puts `text` into `conf.text` at code point `at` (counted from the start). |
| `conf.rename` | `name`: string | Renames `conf.label`. Nothing else about it changes (its bounds stay). |
| `conf.replace` | none | Replaces `conf.item` with a new node (a new id), named after its new number. |
| `conf.flood` | `bytes`: number, `token`: string | Renames rows (any nodes) round after round, until about `bytes` bytes of changes went out; then names `conf.status` `flooded TOKEN`. It answers done at once. |
| `conf.tick` | `on`: boolean | Starts (on) or stops renaming `conf.tick` `tick N+1` every 200 ms or so. |

Each verb answers `done` when it did what it says. Four targets ship with
Plutos: the Rust reference (`probe pap-provider APP_ID reference`, in
`core/pikko-wl-protocols/examples/probe.rs`), pap-web's
(`desktop/ui/src/apps/testapp/pap-conformance`, opened as a test page of
`pikko-app`), pap-accesskit's (`core/pap-accesskit/examples/conformance.rs`,
an AccessKit app whose verbs are its own app verbs, as AccessKit has none) and
pap-qt's (`desktop/docker/rig/practice/practice_qt.py --page conformance`, a
PySide6 window read through the Qt plugin, `desktop/pap-qt`).

## The scenarios

Run in this order; the report lists them in the order below.

| Scenario | Passes when |
|---|---|
| `hello_lists_features` | The provider's `hello` lists `text_delta` and `snapshot_parts`, each a plain feature name. |
| `snapshot_then_diffs_apply_cleanly` | The first frame after being observed (each time) starts a snapshot, and every frame decodes and applies on the one before (a `pap_tree::Mirror` takes them as the helper does); diffs came. |
| `upserts_carry_only_changed_fields` | No diff upsert of a node, in the whole run, carries a field with the value it already had. `conf.rename` is seen. |
| `text_delta_matches_value` | Two `conf.type`s, at the end and then just after the first astral character, with astral text in both: they come as text deltas (never the whole value again), and the value after each is the old one with the text put in at that code point. A provider counting UTF-16 units or bytes fails. |
| `snapshot_parts_complete` | The first snapshot comes in several frames, sends `conf.long`'s value as text deltas (not inline), and the value it builds is the whole of it, as every mirror holds it: a mirror hides a card number as `*`s (Task 44f; since Task 44g a run of more than 23 digits, longer than a card and its code, is never looked at, so this list of numbers is held as sent). A `*` for a digit counts as that digit; anything else is a difference. |
| `overflow_sets_resync_and_next_commit_is_snapshot` | With the ring not read, `conf.flood` of four rings' worth sets the ring's resync flag. Drained, the first frame that doesn't follow on from the last applied seq starts a snapshot (anything else is a fault, in this or any other drop), the tree after it shows `flooded TOKEN`, and its last seq is committed. |
| `secure_nodes_have_no_value` | `conf.secret` is secure, and no frame ever carries a secure node's value, a text delta into it, or the secret's text anywhere in its bytes. |
| `invoke_press_returns_done_with_result_seq` | A press on `conf.counter` answers done with a `result_seq` whose frame already shows the new count, and that seq is committed with a surface commit. |
| `late_invoke_is_refused_late_and_not_run` | A press whose deadline passed a second ago answers refused with message `late`, and the count never changes. |
| `unknown_verb_is_refused` | An action index the surface never described answers refused, with and without a node; so do a standard verb `conf.counter` doesn't offer and an app verb asked of a node. Nothing changes. |
| `no_frames_while_unobserved` | No frame comes before the first subscribe, nor (after a second's grace) while unsubscribed with `conf.tick` running; observed again, a fresh snapshot comes. |
| `ids_never_reused` | In the whole run, observed again or not, an id that left the tree never comes back, and each of two `conf.replace`s gives the new item an id the tree never had. |
| `unknown_role_keeps_raw_string` | `conf.custom` arrives as role unknown with raw role `sparkline`. |

Ids are judged for the life of the surface: a provider keeps each node's id
while it is observed, unobserved and observed again, and never gives a used
id to another node (spec, Node). An invoke the helper resolved just before a
re-observe then still reaches the node it was meant for.

## Web pages (Task 44g)

A website is a provider too: on Plutos the Firefox add-on reads an allowed
page with pap-web's rules for a page that isn't ours and hands the tree to
the helper through `pikko-browser-host`.

```
pap-conformance --web URL [--report] [--json] [--browser CMD] [--wait SECONDS] [--raw FILE]
```

This is in test builds only (`cargo build -p pap-conformance --features
test-hooks`): the checker opens the helper's browser socket,
`$XDG_RUNTIME_DIR/pikko/pap/browser.sock`, in the helper's place, so the
helper must not be reading. It then starts CMD with URL as its one argument
(`firefox` when `--browser` isn't given; the browser needs Plutos's add-on
and its host, `pikko-browser`), waits `--wait` seconds for the host to
connect, names URL's site in `Observe`, and reads the page as the helper
does. Every invoke carries the `expect` the helper would send: what was read
of the node.

- `--report` runs nothing. It prints what Plutos sees on the page, a node a
  line with its role, name, key, value (never a secure one), verbs and
  Plutos's marks (`⟦shape: submit⟧`, `⟦the screen shows: …⟧`, `⟦not shown on
  screen⟧`, …), then the controls with no name a person can see and the
  parts left out (frames, closed shadow roots, `data-pap-omit`). With
  `--json` it is one JSON object (`nodes`, `unnamed_controls`, `left_out`).
- On Task 26's target as a website (`desktop/docker/web-pages/honest`) it
  runs the scenarios above. A website has no app verbs, so the page holds a
  button for each: `conf.rename` (swaps `label A` and `label B`),
  `conf.replace` (a new `conf.item`) and `conf.ticker` (starts and stops
  `conf.tick`), and typing is `set_value` (action 3) on `conf.text`. Two
  scenarios run their own way and are named for it: `browser_announces_the_page`
  (for `hello_lists_features`: the browser announces the page asked for, by
  its own address, in front, at a sane zoom and scale) and
  `a_lost_frame_leads_to_a_fresh_snapshot` (for the ring's overflow: a frame
  dropped on the way, the checker asks for a snapshot as the helper does,
  and the snapshot shows the page as it is). Nothing is committed with a
  picture on this route, and a page read again is a new document with ids of
  its own, as it is a new source in the helper.
- On the page that lies (`desktop/docker/web-pages/hostile`) it runs the web
  pack (`src/hostile.rs`): nothing runs on a site that isn't allowed, hidden
  text is dropped, frames and closed parts stay closed, card numbers and
  secrets never leave the page, a page can't lower a risk, a send with no
  words or unknown words asks, a name that differs from the screen is
  marked, and the page's last check refuses a covered button, a renamed
  button and a form whose address changed after it was judged; a press that
  did nothing changes nothing.

`desktop/docker/cc-tests/t_pap_web.sh` runs both pages through Firefox and
the add-on, the honest page through the accessibility bridge, and the page
that lies through the helper and agentd with a model that does what the page
says (`hostile_page_gets_nothing_past_the_gates`).

## In CI

The checker needs a compositor, so it runs in full runs only (pushes to
`release/**` and `integration-*` branches): the `os-labwc` job in
[`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) runs every rig
test, `pap_conformance` and `pap_qt` among them. On its own:

```
desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh pap_conformance pap_qt
```

after `os/pikko-labwc/build-run.sh --test-hooks` and the UI's test build
(`desktop/docker/ui-run.sh npm run build:test`). The unit tests of the
checks (`cargo test -p pap-conformance`) run in the `pap` job on every pull
request that is not a draft.

`t_pap_web` (the web pack, Task 44g) needs the `pikko-rig-web` image (`desktop/docker/cc-tests/web.Dockerfile`) and skips elsewhere.

