#!/usr/bin/env bash
# App test: the text editor, its own page and the real backend, on real files.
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

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/editor/index.html" ]; then
  echo "t_editor: the UI build has no editor page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
shell_start

export XDG_DATA_HOME="$RIG_RUNTIME/data"
DOCS="$RIG_OUT/editor-files"
DRAFTS="$XDG_STATE_HOME/pikko/drafts/editor"
rm -rf "$DOCS" "$DRAFTS"
mkdir -p "$DOCS"
export PIKKO_TEST_PICK="$DOCS/saved.txt"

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
shows() { names | grep -qF -- "$1"; }
has_keyboard() {
  [ "$(shell_json '[t["activated"] for t in s["toplevels"] if t["app_id"] == "org.pikkoos.Editor"]')" = "[True]" ]
}
fail() { # what was expected
  names >&2 || true
  cat "$RIG_OUT/app-editor.log" >&2
  rig_assert_eq "not seen" "$1" "$1"
}
start() {
  APP_PAGE="" app_start editor "$@"
  rig_wait 'shows ":Save" && has_keyboard' 60 || fail "the editor's page, with the keyboard"
}
title() { app_json '[w["title"] for w in s["windows"]]'; }
titled() { [ "$(title)" = "$1" ]; }
draft_has() { grep -rqF --include='*.json' -- "$1" "$DRAFTS" 2>/dev/null; }
ask() { app_call_as editor "{\"id\":9,\"body\":$1}"; }
save() { ask '{"call":"editor_save","args":{"copy":false,"answers":[]}}'; }
gone() { ! kill -0 "$APP_PID" 2>/dev/null; }

# ---- a file with Windows line ends and Arabic is saved as it was, plus what is typed.
ORIGINAL="one\r\n\u0645\u0631\u062d\u0628\u0627\u200f\r\n"
python3 -c "open('$DOCS/a.txt', 'wb').write('$ORIGINAL'.encode())"
start "$DOCS/a.txt"
rig_wait 'titled "['"'a.txt'"']"' 20 || fail "the file's name in the title"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
rig_wait 'rig_type x; sleep 0.5; titled "['"'a.txt (not saved)'"']"' 20 || fail "typing makes the text unsaved"
rig_wait 'draft_has "one"' 10 || fail "a draft of the unsaved text"
rig_key ctrl+s
rig_wait 'titled "['"'a.txt'"']"' 20 || fail "saved with Ctrl+S"
rig_assert_eq "$(python3 -c "b = open('$DOCS/a.txt', 'rb').read(); print(b[:1] == b'x' and b.lstrip(b'x') == '$ORIGINAL'.encode())")" True "the file has the typed text and its own line ends"
rig_wait '! draft_has "one"' 10 || fail "saving clears the draft"

# ---- a second launch: the same file comes forward, another gets a window.
printf 'two\n' >"$DOCS/b.txt"
"$APP_BIN" editor "$DOCS/a.txt"
"$APP_BIN" editor "$DOCS/b.txt"
rig_wait '[ "$(app_json "len(s[\"windows\"])")" = 2 ]' 20 || fail "a window for each file"
rig_wait 'title | grep -q "b.txt"' 20 || fail "the second file's name"
rig_assert_eq "$(app_procs editor)" 1 "one process"
rig_key ctrl+w
rig_wait '[ "$(app_json "len(s[\"windows\"])")" = 1 ]' 20 || fail "a saved text closes without asking"

# ---- changed by another program: not overwritten unasked.
ask '{"call":"editor_change","args":{"at":0,"del":0,"text":"mine "}}' >/dev/null
printf 'theirs\n' >"$DOCS/a.txt"
rig_assert_eq "$(json_get "$(save)" 'j["ok"]["kind"]')" changed "a file that changed is asked about"
rig_assert_eq "$(cat "$DOCS/a.txt")" theirs "and is left alone"

# ---- closing with unsaved text asks; Escape keeps the window.
rig_wait 'has_keyboard' 20 || fail "the first window has the keyboard"
rig_key ctrl+w
rig_wait 'shows "Save your changes?"' 20 || fail "closing asks"
rig_key Escape
rig_wait '! shows "Save your changes?"' 20 || fail "Escape takes the question away"
rig_assert_eq "$(app_json 'len(s["windows"])')" 1 "the window is still there"

# ---- killed: the unsaved text comes back, and the file is as it was.
rig_wait 'draft_has "mine "' 10 || fail "a draft of the unsaved text"
kill -KILL "$APP_PID"
rig_wait 'gone' 10 || fail "the editor was killed"
start
rig_wait 'shows "Go back to the saved file"' 20 || fail "the page says what it kept"
rig_assert_eq "$(json_get "$(ask '{"call":"editor_open"}')" 'j["ok"]["text"].startswith("mine ")')" True "the text is back"
rig_assert_eq "$(cat "$DOCS/a.txt")" theirs "the file wasn't touched"

# ---- put away without a page: closing brings it back to ask.
page_is() { [ "$(app_json 's["windows"][0]["has_view"]')" = "$1" ]; }
app_action hidden true
rig_wait 'page_is False' 10 || fail "a text nobody changed since it opened lets its page go"
shell_test Window Close "$(shell_json '[t["id"] for t in s["toplevels"] if t["app_id"] == "org.pikkoos.Editor"][0]')"
rig_wait 'shows "Save your changes?"' 20 || fail "the page comes back to ask"
rig_key Escape
rig_wait '! shows "Save your changes?"' 20 || fail "Escape keeps the window"

# ---- with something to undo, the page stays.
rig_wait 'rig_type z; sleep 0.5; [ "$(json_get "$(ask '"'"'{"call":"editor_open"}'"'"')" "j[\"ok\"][\"text\"].count(\"z\")")" != 0 ]' 20 || fail "typing after the page came back"
app_action hidden true
sleep 1
page_is True || rig_assert_eq "no page" "a page" "the page stays, with its undo"
rig_wait 'rig_key ctrl+z; sleep 0.5; [ "$(json_get "$(ask '"'"'{"call":"editor_open"}'"'"')" "j[\"ok\"][\"text\"].startswith(\"mine \")")" = True ]' 20 || fail "undo after it was put away"

# ---- a file the person may only read is left alone.
chmod 0444 "$DOCS/a.txt"
rig_assert_eq "$(json_get "$(ask '{"call":"editor_save","args":{"copy":false,"answers":["replace"]}}')" 'j["ok"]["kind"]')" read_only "a read-only file is said"
rig_assert_eq "$(cat "$DOCS/a.txt")" theirs "and isn't replaced"

# ---- a copy goes where the person chooses.
rig_assert_eq "$(json_get "$(ask '{"call":"editor_save","args":{"copy":true,"answers":[]}}')" 'j["ok"]["kind"], j["ok"]["file"]["name"]')" "('saved', 'saved.txt')" "Save as writes the chosen file"
rig_assert_eq "$(head -c 5 "$DOCS/saved.txt")" "mine " "with the text"

# ---- only the editor may use its calls.
rig_assert_eq "$(json_get "$(app_call_as notes '{"id":4,"body":{"call":"editor_open"}}')" 'j["err"]')" "This app can't do that." "notes may not use the editor's calls"

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input --require "push button:Save" --require "entry:Text"
rig_key ctrl+w
rig_wait 'gone' 20 || fail "the last window's close ends the editor"

# ---- Viewer's Edit opens its file here.
mkdir -p "$XDG_DATA_HOME/applications"
sed "s|^Exec=.*|Exec=$APP_BIN editor %U|" desktop/apps/data/org.pikkoos.Editor.desktop >"$XDG_DATA_HOME/applications/org.pikkoos.Editor.desktop"
APP_PAGE="" app_start viewer "$DOCS/b.txt"
rig_wait 'shows ":Edit"' 60 || fail "Viewer's Edit button"
rig_assert_eq "$(json_get "$(app_call_as viewer '{"id":5,"body":{"call":"viewer_edit"}}')" 'j["err"]')" None "Viewer starts the editor"
APP_BUS=org.pikkoos.Editor
rig_wait 'app_bus_up && title | grep -q "b.txt"' 60 || fail "the file, in the editor"

echo "editor ok"
