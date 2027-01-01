#!/usr/bin/env bash
# Session test: the menu bar's mark for a question the home asks while a
# window covers it (issue #410), in the shipped session (the home and the
# menu bar, no dock), against the real agentd (`--fake-system`). Read
# through the AT-SPI tree, as a screen reader would.
# - A window covers the home and the home asks a question: the menu bar
#   shows "Needs your OK".
# - A new ask on the home keeps the older question waiting: the mark stays.
# - A Super tap holds the home over the windows (its questions are in
#   sight): the mark goes; a second tap puts it back under them: it comes
#   back.
# - agentd going away takes its questions with it: the mark goes.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=home_held.sh
. desktop/docker/session-tests/home_held.sh
trap rig_down EXIT

home_held_up 1

# The menu bar's mark, as "role:name" ("" when there is none).
mark() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n, inside):
    inside = inside or (n["role"] == "application" and "pikko" in n["name"].lower())
    if inside and n["role"] in ("button", "push button") and "need your OK: show the question" in n["name"].replace("Needs", "need"):
        yield n["name"]
    for c in n.get("children", []):
        yield from walk(c, inside)

print(next(walk(json.load(sys.stdin), False), ""))'
}
expect_mark() { # WANT WHAT ("" for no mark)
  if ! rig_wait "[ \"\$(mark)\" = $(printf %q "$1") ]" 20; then
    fail "$(mark)" "$1" "$2"
  fi
}

expect_mark "" "no question, no mark"

# A window over the home.
rig_spawn python3 "$TESTAPP" "Cover" >"$RIG_OUT/testapp-cover.log" 2>&1
expect_front "Cover" "the window is in front, over the home"
expect_mark "" "a window but no question: no mark"

# The home asks a question while the window covers it.
reply="$(shell_call_as home '{"id":1,"body":{"call":"home_ask","args":{"text":"free up space"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "the home's ask is taken"
expect_mark "Needs your OK: show the question" "the covered question shows the mark"

# A new ask keeps the older question waiting (its card stays in the thread).
reply="$(shell_call_as home '{"id":2,"body":{"call":"home_ask","args":{"text":"hello"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "the second ask is taken"
sleep 2
if [ -z "$(mark)" ]; then
  fail "" "a mark" "a new ask on the home keeps the older question's mark"
fi

# Held over the windows, the home's questions are in sight: no mark.
rig_key super
expect_line "Super: the home is held over the window"
expect_mark "" "the home held over the windows: no mark"
rig_key super
expect_line_let_go "a second Super: the home goes back under the window"
if ! rig_wait '[ -n "$(mark)" ]' 20; then
  fail "" "a mark" "under the window again, the mark is back"
fi

# agentd goes, with its questions.
pkill -f -- "$AGENTD_BIN" || true
expect_mark "" "agentd gone: no question waits, no mark"
echo "home_question_mark ok"
