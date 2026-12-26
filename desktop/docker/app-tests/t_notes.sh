#!/usr/bin/env bash
# App test: Notes (Task 6), its own page, the real backend and a real agentd
# (`--fake-system --fake-cloud`: pretend system tools, a pretend cloud).
#   - typing into a new note writes a draft at once; the note file has the text
#     within 2.5 s and the draft is gone (the commit);
#   - kill -9 before the 2 s commit, start again: the page says what it kept
#     ("I kept your unsaved text. ...") and the text is back, the earlier
#     version read only beside it;
#   - new_note_killed_before_first_commit_recovers: NotesNew, type, kill -9
#     within 1 s, start again: the text is back (the most common power-cut case);
#   - a NotesNew nobody typed into, then closing Notes, leaves no empty file;
#   - Summarise under the fake cloud shows "(pretend cloud reply)" "in the cloud"
#     (by the keyboard on the page, and through the bridge);
#   - NotesGet for a UUID that does not exist is a plain error; CallAs with
#     files_list (and agent_ask) is refused; other apps may not use notes_*.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

# The page first: without it nothing below means anything (and no cargo build).
if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/notes/index.html" ]; then
  echo "t_notes: the UI build has no Notes page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"

rig_up
shell_start

# Everything Notes keeps is under this test's own folders.
export XDG_DATA_HOME="$RIG_RUNTIME/data"
unset LC_ALL
NOTES="$XDG_DATA_HOME/pikko/notes"
DRAFTS="$XDG_STATE_HOME/pikko/drafts/notes"
rm -rf "$NOTES" "$DRAFTS"

rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud >>"$RIG_OUT/agentd.log" 2>&1
rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 20 || {
  cat "$RIG_OUT/agentd.log" >&2
  rig_assert_eq "no socket" "agentd's socket" "agentd started"
}

# "role:name" of every node of the AT-SPI tree.
names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    if n["name"]:
        yield n["role"] + ":" + n["name"]
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { names | grep -q -- "$1"; }
page_up() { shows 'New note'; }
has_keyboard() {
  [ "$(shell_json '[t["activated"] for t in s["toplevels"] if t["app_id"] == "org.pikkoos.Notes"]')" = "[True]" ]
}

start_notes() {
  APP_PAGE="" app_start notes
  rig_wait 'page_up' 60 || {
    cat "$RIG_OUT/app-notes.log"
    names >&2 || true
    rig_assert_eq "no New note button" "Notes' page" "Notes' own page is up"
  }
  rig_wait 'has_keyboard' 30 || rig_assert_eq "$(shell_json 's["toplevels"]')" "Notes, activated" "Notes has the keyboard"
}

# The note files, as "body" lines (one per file), and how many are empty.
bodies() {
  python3 - "$NOTES" <<'PY'
import glob, json, sys

for p in sorted(glob.glob(sys.argv[1] + "/*.json")):
    print(json.load(open(p))["body"].replace("\n", "\\n"))
PY
}
empty_notes() {
  bodies | grep -c '^$' || true
}
# Only finished drafts: a draft is written to a hidden .tmp file first, and a
# kill before its rename rightly brings back the draft before it.
draft_has() { grep -rqF --include='*.json' -- "$1" "$DRAFTS" 2>/dev/null; }
note_has() { bodies | grep -qF -- "$1"; }
note_count() { find "$NOTES" -maxdepth 1 -name '*.json' 2>/dev/null | wc -l; }
# A new note (Ctrl+N), asked until its file is there: the first key can be
# lost while the window takes the keyboard. The editor has the focus then.
new_note() {
  local before
  before="$(note_count)"
  rig_wait 'rig_key ctrl+n; sleep 0.6; [ "$(note_count)" -gt "$before" ]' 30 || {
    names >&2 || true
    rig_assert_eq "no new note" "a new note file" "Ctrl+N opens a new note"
  }
}

start_notes
rig_assert_eq "$(app_json 'len(s["windows"])')" 1 "one window"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

# ---- autosave: draft at once, the note file after 2 s, then the draft goes.
new_note
rig_type "Milk and eggs"
rig_wait 'draft_has "Milk and eggs"' 5 || {
  ls -la "$DRAFTS" >&2 || true
  rig_assert_eq "no draft" "a draft with the text" "typing writes a draft"
}
rig_assert_eq "$(note_has 'Milk and eggs' && echo yes || echo no)" no "the note file is not written before the 2 s are up"
rig_assert_eq "$(shows 'Not saved yet' && echo yes || echo no)" yes "the footer does not say saved yet"
sleep 2.5
rig_wait 'note_has "Milk and eggs"' 5 || {
  bodies >&2 || true
  rig_assert_eq "not committed" "Milk and eggs in a note file" "the note file has the text after 2.5 s"
}
rig_wait '! draft_has "Milk and eggs"' 5 || rig_assert_eq "draft still there" "no draft" "the commit clears the draft"
rig_wait 'shows "Saved on this device"' 10 || {
  names >&2 || true
  rig_assert_eq "never said saved" "Saved on this device" "the footer says saved after the commit"
}

# ---- a kill before the commit: the draft is recovered at the next start.
rig_type " and bread"
rig_wait 'draft_has "and bread"' 5 || rig_assert_eq "no draft" "a draft with the new text" "typing again writes a draft"
kill -KILL "$APP_PID"
rig_wait '! kill -0 "$APP_PID"' 10 || rig_assert_eq "alive" "gone" "Notes was killed"
rig_assert_eq "$(note_has 'and bread' && echo yes || echo no)" no "the kill came before the commit"
start_notes
rig_wait 'note_has "Milk and eggs and bread"' 10 || {
  bodies >&2 || true
  cat "$RIG_OUT/app-notes.log" >&2
  rig_assert_eq "lost" "Milk and eggs and bread" "the typed text is back after kill -9"
}
rig_wait 'shows "I kept your unsaved text. The earlier version is in Milk and eggs (before recovery)."' 15 || {
  names >&2 || true
  rig_assert_eq "no message" "the recovery message" "the page says what it kept"
}
rig_assert_eq "$(shows 'Milk and eggs (before recovery)' && echo yes || echo no)" yes "the earlier version is listed, read only"
rig_wait '! draft_has "and bread"' 5 || rig_assert_eq "draft still there" "no draft" "recovery clears the draft"
rig_assert_eq "$(ls "$NOTES"/*.prev | wc -l)" 1 "one backup of the earlier text"

# ---- a new note killed before its first commit still comes back.
new_note
rig_type "Power cut words"
rig_wait 'draft_has "Power cut words"' 5 || rig_assert_eq "no draft" "a draft with the text" "a new note's first typing writes a draft"
kill -KILL "$APP_PID"
rig_wait '! kill -0 "$APP_PID"' 10 || rig_assert_eq "alive" "gone" "Notes was killed again"
rig_assert_eq "$(note_has 'Power cut words' && echo yes || echo no)" no "killed within the first 2 s: nothing committed"
start_notes
rig_wait 'note_has "Power cut words"' 10 || {
  bodies >&2 || true
  rig_assert_eq "lost" "Power cut words" "new_note_killed_before_first_commit_recovers"
}
rig_wait 'shows "I kept your unsaved text."' 15 || rig_assert_eq "no message" "the recovery message" "the first note's recovery is said"

# ---- Summarise under the fake cloud, by the keyboard: the note's menu ("Note
# actions") comes just before the editor, so Shift+Tab from it; Return opens the
# menu on Pin note, and Summarise is the next one down. The note is ordinary text: Summarise's own fixed marker line sends it to the cloud (pressed only).
new_note
rig_type "Milk, eggs, bread for Saturday"
rig_wait 'draft_has "bread for Saturday"' 5 || rig_assert_eq "no draft" "a draft" "the note is typed"
rig_assert_eq "$(shows 'pretend cloud reply' && echo yes || echo no)" no "nothing is asked of the assistant until Summarise is pressed"
rig_key shift+Tab
rig_key Return
rig_wait 'shows "menu item:Summarise"' 10 || {
  names >&2 || true
  rig_assert_eq "no menu" "Summarise in the note's menu" "Return opens the note's menu"
}
rig_key Down
rig_key Return
# The first Summarise asks before the note goes anywhere (b3fd2d8): Allow,
# Never send notes, Not now, just after the menu's button. The keyboard is back
# on that button, so Tab reaches Allow.
rig_wait 'shows "Send this note to the cloud?"' 10 || rig_assert_eq "no question" "Send this note to the cloud?" "the first Summarise asks before sending"
rig_assert_eq "$(shows 'pretend cloud reply' && echo yes || echo no)" no "nothing is sent until the question is answered"
rig_key Tab
rig_key Return
rig_wait 'shows "(pretend cloud reply)"' 30 || {
  names >&2 || true
  cat "$RIG_OUT/agentd.log" >&2 || true
  rig_assert_eq "no summary" "(pretend cloud reply)" "Summarise shows the pretend cloud's reply"
}
rig_assert_eq "$(shows 'Sent to the cloud' && echo yes || echo no)" yes "with its where-tag"

# ---- the bridge: a ghost note, refusals, and the same Summarise by CallAs.
ghost="00000000-0000-4000-8000-0000000000ff"
reply="$(app_call_as notes '{"id":2,"body":{"call":"notes_get","args":{"id":"'"$ghost"'"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "That note isn't there any more." "NotesGet of a UUID that does not exist is a plain error"
rig_assert_eq "$(json_get "$reply" 'j["ok"]')" "None" "and carries no note"
before="$(app_json 's["bridge_errors"]')"
reply="$(app_call_as notes '{"id":3,"body":{"call":"files_list","args":{"token":"0"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"] is not None and j["ok"] is None')" True "files_list is refused for Notes"
reply="$(app_call_as notes '{"id":4,"body":{"call":"agent_ask","args":{"text":"hi"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Notes"
rig_assert_eq "$(app_json 's["bridge_errors"]')" "$((before + 2))" "and both are counted"
for other in calculator files viewer; do
  reply="$(app_call_as "$other" '{"id":5,"body":{"call":"notes_list"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use notes_*"
done
reply="$(app_call_as notes '{"id":6,"body":{"call":"notes_list"}}')"
id="$(json_get "$reply" 'next(n["id"] for n in j["ok"]["notes"] if n["title"].startswith("Milk, eggs"))')"
reply="$(app_call_as notes '{"id":7,"body":{"call":"notes_summarise","args":{"id":"'"$id"'"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["kind"], j["ok"]["message"], j["ok"]["place"]')" "('done', '(pretend cloud reply)', 'cloud')" "notes_summarise answers with the cloud's reply and its place"

# ---- a note nobody typed into is not kept when Notes closes.
rig_wait '! draft_has "bread for Saturday"' 8 || true
new_note
rig_wait '[ "$(empty_notes)" -ge 1 ]' 10 || rig_assert_eq "$(empty_notes)" "1 or more" "Ctrl+N wrote an empty note file at once"
reply="$(app_call_as notes '{"id":8,"body":{"call":"app_request_close"}}')"
rig_wait '! kill -0 "$APP_PID"' 15 || rig_assert_eq "alive" "gone" "closing the only window ends Notes"
rig_assert_eq "$(empty_notes)" 0 "no empty note file is left after closing"
rig_assert_eq "$(note_has 'bread for Saturday' && echo yes || echo no)" yes "and what was typed is kept"
rig_assert_eq "$(ls "$DRAFTS" 2>/dev/null | wc -l)" 0 "no draft is left behind"

echo "notes ok"
