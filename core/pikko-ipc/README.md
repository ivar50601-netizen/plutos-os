# pikko-ipc

The messages agentd and its clients send each other. This page is for anyone
writing a client, such as a script, in any language. The Rust types are in
[`src/lib.rs`](src/lib.rs) (`Request`, `Response`); every JSON example below is
checked by `cargo test -p pikko-ipc` against those types, so this page can't
drift from them.

## Framing

- agentd listens on a Unix socket, by default `$XDG_RUNTIME_DIR/pikko/agentd.sock`
  (only its owner can open it).
- A message is one JSON object on one line, in UTF-8, ending with a new line.
  No object may contain a raw new line (JSON writes it as `\n`).
- A client sends a request line and reads reply lines. Most requests get exactly
  one reply. Two kinds of request keep the connection open for more:
  `{"type":"subscribe"}` (every event as it happens) and an `ask` with
  `"stream": true` (progress events, then the final reply).
- A request line may be at most about 64 KiB. Keep page text and other large
  content out of requests.
- A line agentd can't read gets `{"type":"error",...}`, and the connection stays
  open.

## Requests and replies

A request is an object with a `"type"` word and the fields that request takes:

```json request
{"type":"status"}
{"type":"ask","text":"brightness up"}
{"type":"ask","text":"free up space"}
{"type":"pending"}
{"type":"approve","id":"3f1c1cf5-8b2e-4b0a-9d52-2f1f1b7f9a10"}
{"type":"decline","id":"3f1c1cf5-8b2e-4b0a-9d52-2f1f1b7f9a10"}
{"type":"history"}
{"type":"undo"}
```

A reply is an object with a `"type"` word and, when it carries anything, its
fields under `"data"`:

```json response
{"type":"done","data":{"message":"Set brightness to 60%","where":"device","change_id":"69718339-c5df-4418-9fb5-0a0817ed2851"}}
{"type":"needs_approval","data":{"id":"3f1c1cf5-8b2e-4b0a-9d52-2f1f1b7f9a10","summary":"Moves 14.3 KB to a recoverable area; the space is freed after 7 days or when you empty it now.","details":["/home/sam/Downloads/setup.deb"],"not_run":[],"approve_label":"Free up 14.3 KB","where":"device"}}
{"type":"pending","data":[{"id":"3f1c1cf5-8b2e-4b0a-9d52-2f1f1b7f9a10","summary":"Press Send in Mail","details":["Mail, the Send button"],"where":"device"}]}
{"type":"history","data":[{"at_unix":1798197386,"summary":"Set brightness to 60%","undoable":true,"change_id":"69718339-c5df-4418-9fb5-0a0817ed2851","kind":"setting"}]}
{"type":"refused","data":{"message":"That is switched off in Settings."}}
{"type":"error","data":{"message":"I didn't understand that request."}}
```

How a request goes:

- `ask` takes the person's words. The reply is `done` (it happened),
  `needs_approval` (it is waiting for a yes), `refused`, or `error`.
- `needs_approval` carries an `id`. Answer it with `approve` or `decline`
  using that `id`, on any connection. A second answer gets `error`, because the
  question isn't waiting any more.
- `pending` lists the questions about the screen that are waiting.
- `history` lists what was changed. `undo` puts the latest change back, or the
  one named by `change_id`.
- A reply field you don't know can be ignored.

## Status and features

`status` tells a client what it is talking to:

```json request
{"type":"status"}
```

```json response
{"type":"status","data":{"protocol":6,"version":"0.4.1","device_only":true,"cloud_configured":false,"safe_mode":null,"locked":false,"features":["prefs","spend","suggest","file_results","show_me"],"cap_usd_per_month":5.0}}
```

- `protocol` is `PROTOCOL_VERSION` in `src/lib.rs`. It goes up whenever the
  protocol gains something a client may want to detect. Its comment says what
  each number added.
- `features` is a list of words for optional things this agentd can do, such as
  `file_results`. Check for the word before you use the thing. An older agentd
  leaves `features` out, which means none.
- `locked` is true while the screen is locked, and most requests are refused
  until it is unlocked.
- `safe_mode` holds a reason, in plain words, when agentd started in safe mode.

## The compatibility rule

Pikko 0.3.0 is in the field, so changes are additive only: a new field is
optional, has a default, and is left out of the JSON when it holds that
default, so messages that haven't changed are byte for byte the same as in
0.3.0. A client written today keeps working, as long as it ignores the fields
and reply types it doesn't know. An agentd that doesn't know a request type
answers `error`.

## Try it

Start agentd with pretend tools and a pretend home folder, which is safe
anywhere, then talk to it with `socat`:

```sh
cargo run -p agentd -- --socket /tmp/pikko/agentd.sock --fake-system &
sleep 5   # wait for it to start (the first build takes longer)

echo '{"type":"status"}' | socat -t 2 - UNIX-CONNECT:/tmp/pikko/agentd.sock
echo '{"type":"ask","text":"brightness up"}' | socat -t 2 - UNIX-CONNECT:/tmp/pikko/agentd.sock
echo '{"type":"history"}' | socat -t 2 - UNIX-CONNECT:/tmp/pikko/agentd.sock
```

`ask` for "free up space" answers `needs_approval`; send an `approve` with the
`id` it gave you, on a new connection, and then `history` to see the change.
