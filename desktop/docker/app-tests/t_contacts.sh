#!/usr/bin/env bash
# App test: Contacts, its own page and the real backend.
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

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/contacts/index.html" ]; then
  echo "t_contacts: the UI build has no contacts page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
shell_start

export XDG_DATA_HOME="$RIG_RUNTIME/data"
PEOPLE="$XDG_DATA_HOME/pikko/contacts"
DRAFT="$XDG_STATE_HOME/pikko/apps/contacts-draft.json"
export PIKKO_TEST_PICK="$RIG_RUNTIME/Everyone.vcf"
rm -rf "$PEOPLE" "$DRAFT" "$PIKKO_TEST_PICK"
SAMPLES="$PWD/desktop/apps-core/tests/data/contacts"

# "role:words" of every node of the AT-SPI tree.
names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    words = n["name"] or n["text"]
    if words:
        yield n["role"] + ":" + words
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { names | grep -q -- "$1"; }
wait_shows() { # WORDS WHAT
  WORDS="$1"
  rig_wait 'shows "$WORDS"' 40 || {
    cat "$RIG_OUT/app-contacts.log" >&2
    names >&2 || true
    rig_assert_eq "not shown" "$1" "$2"
  }
}
# Presses Add from the question, which has the keyboard: Cancel is first, then Add.
press_add() {
  rig_wait 'has_keyboard' 20 || rig_assert_eq "no keyboard" "the keyboard" "Contacts has the keyboard"
  sleep 0.3
  rig_key Tab
  rig_key Tab
  rig_key Return
}
call() { app_call_as contacts '{"id":2,"body":{"call":"'"$1"'"'"${2:+,\"args\":$2}"'}}'; }
everyone() { json_get "$(call contacts_list '{"query":""}')" '[p["name"] for p in j["ok"]["people"]]'; }
has_keyboard() {
  [ "$(shell_json '[t["activated"] for t in s["toplevels"] if t["app_id"] == "org.pikkoos.Contacts"]')" = "[True]" ]
}
# The first keys can be lost while the window takes the keyboard.
new_person() {
  rig_wait 'has_keyboard && rig_key ctrl+n && sleep 0.3 && shows "First name"' 30 || {
    names >&2 || true
    rig_assert_eq "no form" "First name" "Ctrl+N opens the form"
  }
}

# ---- opened with a file, and again with another one
APP_PAGE="" app_start contacts "$SAMPLES/broken.vcf"
wait_shows "^heading:Add 2 people?" "the file it was opened with is shown"
rig_assert_eq "$(everyone)" "[]" "nobody is added before Add"
press_add
wait_shows "2 people were added. 3 people couldn't be read." "Add adds them"
wait_shows "^button:Good One" "who was in it is in the list"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
rig_assert_eq "$(app_title)" "Contacts" "the window's title"

rc=0
"$APP_BIN" contacts "$SAMPLES/v4.vcf" >/dev/null 2>&1 || rc=$?
rig_assert_eq "$rc" 0 "a second launch succeeds"
wait_shows "^heading:Add Mei Chen?" "its file is shown too"
press_add
wait_shows "1 person was added." "and added"
wait_shows "^heading:Mei Chen" "and the one person in it is shown"
rig_assert_eq "$(app_json 'len(s["windows"])')" 1 "in the same window"
rig_assert_eq "$(app_procs contacts)" 1 "of the same process"
rig_assert_eq "$(everyone)" "['Good One', 'Good Two', 'Mei Chen']" "everyone is there"

# ---- somebody new, by the keyboard
new_person
rig_type "Dana"
rig_wait 'grep -q Dana "$DRAFT"' 10 || rig_assert_eq "no draft" "Dana" "what is typed is kept"
rig_key ctrl+s
wait_shows "Dana was added." "Ctrl+S saves"
wait_shows "^heading:Dana" "and shows who was saved"
rig_assert_eq "$([ -e "$DRAFT" ] && echo there || echo gone)" gone "nothing is left to save"
rig_assert_eq "$(stat -c %a "$PEOPLE")" 700 "nobody else can look into the folder"

# ---- a kill before the save
new_person
rig_type "Eli"
rig_wait 'grep -q Eli "$DRAFT"' 10 || rig_assert_eq "no draft" "Eli" "what is typed is kept again"
kill -KILL "$APP_PID"
rig_wait '! kill -0 "$APP_PID"' 10 || rig_assert_eq "alive" "gone" "Contacts was killed"
APP_PAGE="" app_start contacts
wait_shows "This isn't saved yet." "what was typed is there again"
rig_assert_eq "$(json_get "$(call contacts_list '{"query":""}')" 'j["ok"]["draft"]["first"], j["ok"]["total"]')" "('Eli', 4)" "and nobody was added without a save"
rig_wait 'has_keyboard' 20 || rig_assert_eq "no keyboard" "the keyboard" "Contacts has the keyboard"
rig_key ctrl+s
wait_shows "^heading:Eli" "it can be saved now"

# ---- out to a file and back in
reply="$(call contacts_export '{"id":null}')"
rig_assert_eq "$(json_get "$reply" 'j["err"], j["ok"]["message"]')" "(None, '5 people were exported to Everyone.vcf.')" "everyone is exported"
rig_assert_eq "$(grep -c '^BEGIN:VCARD' "$PIKKO_TEST_PICK")" 5 "to one file"
id="$(json_get "$(call contacts_list '{"query":"mei"}')" 'j["ok"]["people"][0]["id"]')"
rig_assert_eq "$(json_get "$(call contacts_delete '{"id":"'"$id"'"}')" 'j["err"], j["ok"]["message"]')" "(None, 'Mei Chen was deleted.')" "somebody goes"
reply="$(call contacts_import)"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["adds"], j["ok"]["message"]')" "(1, '4 people are here already.')" "the file has them, and nobody else who is new"
rig_assert_eq "$(json_get "$(call contacts_add '{"id":"'"$(json_get "$reply" 'j["ok"]["id"]')"'"}')" 'j["ok"]["message"]')" "1 person was added. 4 people were here already." "and they come back from it, once"
rig_assert_eq "$(everyone)" "['Dana', 'Eli', 'Good One', 'Good Two', 'Mei Chen']" "nobody is there twice"
rig_assert_eq "$(json_get "$(call contacts_undo)" 'j["err"], j["ok"]["message"]')" "(None, 'Undone.')" "an import can be undone"
rig_assert_eq "$(everyone)" "['Dana', 'Eli', 'Good One', 'Good Two']" "whole"

# ---- who may ask for what
reply="$(app_call_as contacts '{"id":3,"body":{"call":"agent_ask","args":{"text":"hi"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Contacts"
for other in notes files calculator; do
  reply="$(app_call_as "$other" '{"id":4,"body":{"call":"contacts_list","args":{"query":""}}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"], j["ok"]')" "(\"This app can't do that.\", None)" "$other may not read contacts"
done

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:New person" --require "push button:Import…"

# ---- the window is closed while people come in
python3 -c 'for i in range(5000): print(f"BEGIN:VCARD\nVERSION:3.0\nFN:Person {i}\nEND:VCARD")' >"$RIG_RUNTIME/many.vcf"
people() { find "$PEOPLE" -maxdepth 1 -name '*.json' | wc -l; }
before="$(people)"
"$APP_BIN" contacts "$RIG_RUNTIME/many.vcf" >/dev/null 2>&1
wait_shows "^heading:Add 5000 people?" "a long file is shown"
rig_assert_eq "$(people)" "$before" "and nobody in it is added yet"
press_add
for _ in $(seq 1000); do
  [ "$(people)" -gt "$before" ] && break
  sleep 0.01
done
kill -STOP "$APP_PID"
so_far=$(($(people) - before))
call app_request_close >/dev/null &
sleep 1
kill -CONT "$APP_PID"
wait $! || true
rig_assert_eq "$([ "$so_far" -gt 0 ] && [ "$so_far" -lt 4500 ] && echo yes || echo "$so_far")" yes "it was closed half-way"
rig_wait '! kill -0 "$APP_PID" 2>/dev/null' 120 || rig_assert_eq "running" "gone" "Contacts ends once it is done"
rig_assert_eq "$(($(people) - before))" 5000 "everyone came in all the same"

echo "contacts ok"
