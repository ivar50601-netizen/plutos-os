#!/usr/bin/env bash
# Connectors (SPEC-0033, slice 1) end to end: the real CLI and agentd (pretend
# system, pretend cloud with a scripted reply) against the practice MCP server
# on loopback. Nothing leaves the machine.
#   add_lists_tools_and_calls_none     `pikko connectors add`: listed, may
#     only read, the change tool not usable, no tool called
#   a_change_is_refused_while_read_only  a model's call to add_event isn't
#     offered and doesn't run
#   a_change_asks_and_nothing_is_sent_before_the_yes  after allow-changes the
#     same call waits for a yes; declined, the server saw no call
#   a_yes_sends_it_once                approved, one call and one audit line
#     that holds no argument
#   remove_takes_it_away               gone from the list and the registry
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-connectors.XXXXXX)"
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; rig_down; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP/agentd.log" "$TMP/practice.err" "$TMP/calls.jsonl" "$TMP/out.txt"; do
    echo "--- $f" >&2
    tail -n 40 "$f" >&2 2>/dev/null || echo "(none)" >&2
  done
}

cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli -p agentd
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-mcp --features practice --bin pikko-mcp-practice
PIKKO="$PWD/core/target/debug/pikko"
AGENTD_BIN="$PWD/core/target/debug/agentd"
PRACTICE_BIN="$PWD/core/target/debug/pikko-mcp-practice"

rig_up --outputs 1
export HOME="$TMP/home"
mkdir -p "$HOME"

rig_spawn "$PRACTICE_BIN" --port-file "$TMP/port" --log "$TMP/calls.jsonl" 2>"$TMP/practice.err"
rig_wait '[ -s "$TMP/port" ]' 10 || { echo "the practice server didn't start" >&2; exit 1; }
ADDRESS="http://127.0.0.1:$(cat "$TMP/port")/mcp"
calls() { [ -f "$TMP/calls.jsonl" ] && wc -l <"$TMP/calls.jsonl" | tr -d ' ' || echo 0; }

# The pretend cloud answers a "#script" ask with this call, if it was offered.
echo '[{"tool":"connector.local.add_event","args":{"title":"Cake at four"}}]' >"$TMP/script.json"
export PIKKO_TEST_ASK_SCRIPT="$TMP/script.json"
rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud >>"$TMP/agentd.log" 2>&1
rig_wait '"$PIKKO" history' 20 || { echo "agentd didn't start" >&2; exit 1; }
AUDIT="$XDG_RUNTIME_DIR/pikko/connectors-audit.jsonl"

echo "test: add_lists_tools_and_calls_none"
"$PIKKO" connectors add "$ADDRESS" >"$TMP/out.txt" 2>&1
grep -q "Added Practice calendar with 4 tools. It may only read" "$TMP/out.txt"
"$PIKKO" connectors list >"$TMP/out.txt" 2>&1
grep -q "^local  Practice calendar" "$TMP/out.txt"
grep -q "may only read, asking each time" "$TMP/out.txt"
grep -q "list_events  reads  usable" "$TMP/out.txt"
grep -q "add_event  changes  not usable: Allow changes to use it." "$TMP/out.txt"
grep -q "pay_invoice  pays  not usable" "$TMP/out.txt"
rig_assert_eq "$(calls)" 0 "adding called no tool"

echo "test: a_change_is_refused_while_read_only"
"$PIKKO" ask "#script add the cake" >"$TMP/out.txt" 2>&1 || true
grep -q "that tool wasn't offered" "$TMP/out.txt"
rig_assert_eq "$(calls)" 0 "nothing was sent"

echo "test: a_change_asks_and_nothing_is_sent_before_the_yes"
"$PIKKO" connectors allow-changes local on >"$TMP/out.txt" 2>&1
grep -q "may now change things. Each change asks you first." "$TMP/out.txt"
"$PIKKO" ask "#script add the cake" >"$TMP/out.txt" 2>&1
grep -q "hasn't checked" "$TMP/out.txt"
grep -q "title: Cake at four" "$TMP/out.txt"
ID="$(sed -n 's/^Approval id: //p' "$TMP/out.txt")"
[ -n "$ID" ] || { echo "no question" >&2; exit 1; }
rig_assert_eq "$(calls)" 0 "nothing is sent before the yes"
"$PIKKO" decline "$ID" >/dev/null 2>&1
rig_assert_eq "$(calls)" 0 "a no sends nothing"

echo "test: a_yes_sends_it_once"
"$PIKKO" ask "#script add the cake" >"$TMP/out.txt" 2>&1
ID="$(sed -n 's/^Approval id: //p' "$TMP/out.txt")"
"$PIKKO" approve "$ID" >"$TMP/out.txt" 2>&1
grep -q "Practice calendar answered" "$TMP/out.txt"
rig_assert_eq "$(calls)" 1 "one call"
grep -q '"tool":"add_event"' "$TMP/calls.jsonl"
rig_assert_eq "$(grep -c '"outcome":"done"' "$AUDIT")" 1 "one audit line for the call"
if grep -q "Cake" "$AUDIT"; then echo "the audit log holds an argument" >&2; exit 1; fi

echo "test: remove_takes_it_away"
"$PIKKO" connectors remove local >"$TMP/out.txt" 2>&1
grep -q "Removed Practice calendar." "$TMP/out.txt"
"$PIKKO" connectors list >"$TMP/out.txt" 2>&1
grep -q "No connectors yet." "$TMP/out.txt"
"$PIKKO" ask "#script add the cake" >"$TMP/out.txt" 2>&1 || true
grep -q "that tool wasn't offered" "$TMP/out.txt"
rig_assert_eq "$(calls)" 1 "nothing more was sent"
echo "t_connectors: all passed"
