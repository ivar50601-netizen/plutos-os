#!/usr/bin/env bash
# App test: Office opens each kind of file in the real app. A document, a
# workbook and a deck, opened as Files opens them (the first starts Office, the
# next two join its window), each get a tab whose editor shows what the file
# holds; nothing is refused (`refused_loads`); and what is then typed and saved
# with Ctrl+S is in that file, and in no other. Then each is closed with
# unsaved changes that are given up, and once Office has gone round its tab
# numbers the same numbers show the files as they are, and save them.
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
# shellcheck source=office.sh
. desktop/docker/app-tests/office.sh
trap rig_down EXIT

office_pages_ready || exit 1
shell_build
app_build
rig_up
shell_start

# The three files, in this test's own home.
export HOME="$RIG_RUNTIME/home"
DOCS="$HOME/Documents"
DOC="$DOCS/Essay.pikkodoc"
BOOK="$DOCS/Rainfall.pikkosheet"
DECK="$DOCS/Talk.pikkoslides"
mkdir -p "$DOCS"
python3 -I - "$DOC" "$BOOK" "$DECK" <<'PY'
import json, sys, zipfile

def run(text):
    return {"text": text}

def cell(row, col, text):
    return {"row": row, "col": col, "input": text, "fmt": "General", "bold": False}

bodies = [
    {"format_version": 1, "title": "Essay", "page": "A4",
     "blocks": [{"type": "paragraph", "align": "Left", "runs": [run("Leaves make sugar")]}]},
    {"format_version": 1, "title": "Rainfall",
     "sheets": [{"name": "Sheet1", "col_widths": [], "cells": [cell(0, 0, "Monsoon")], "charts": []}]},
    {"format_version": 1, "title": "Talk", "theme": "Plain",
     "slides": [{"layout": "TitleBody", "title": [run("Volcanoes")], "body": [[run("Magma rises")]]}]},
]
for path, body in zip(sys.argv[1:], bodies):
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("body.json", json.dumps(body))
PY

# What a file holds now: every text in it, joined by "|".
in_file() {
  python3 -I - "$1" <<'PY'
import json, sys, zipfile

b = json.loads(zipfile.ZipFile(sys.argv[1]).read("body.json"))
line = lambda runs: "".join(r["text"] for r in runs)
if "blocks" in b:
    out = [line(x.get("runs", [])) for x in b["blocks"]]
elif "sheets" in b:
    out = [c["input"] for s in b["sheets"] for c in sorted(s["cells"], key=lambda c: (c["row"], c["col"]))]
else:
    out = [t for s in b["slides"] for t in (line(s["title"]), *map(line, s["body"]))]
print("|".join(t for t in out if t))
PY
}

# open_file FILE TEXT: opens FILE and waits until its editor shows TEXT.
open_file() {
  if [ -z "$APP_PID" ]; then
    APP_PAGE="" app_start office "$1"
    rig_wait '[ "$(shell_json "[t[\"activated\"] for t in s[\"toplevels\"] if t[\"app_id\"] == \"org.pikkoos.Office\"]")" = "[True]" ]' 30 ||
      fail_seen "$(shell_json 's["toplevels"]')" "Office, activated" "Office has the keyboard"
  else
    "$APP_BIN" office "$1" >>"$RIG_OUT/app-office.log" 2>&1
  fi
  rig_wait "shows '$2'" 60 || fail_seen "not shown" "$2" "$(basename "$1") opens in a tab that shows what it holds"
  rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was refused when $(basename "$1") opened"
}

# save_file FILE HOLDS: the tab says not saved; Ctrl+S, and FILE holds HOLDS.
save_file() {
  local name
  name="$(basename "$1")"
  rig_wait 'app_title | grep -qF "(not saved)"' 20 || fail_seen "$(app_title)" "(not saved)" "what is typed in $name is not saved yet"
  rig_key ctrl+s
  rig_wait '! app_title | grep -qF "(not saved)"' 30 || fail_seen "$(app_title)" "${name%.*} - Office" "Ctrl+S saves $name"
  rig_assert_eq "$(in_file "$1")" "$2" "$name holds the edit"
  rig_assert_eq "$(app_title)" "${name%.*} - Office" "and its tab has its name"
}

# ---- a document: typed at the end of its text.
open_file "$DOC" "Leaves make sugar"
rig_wait 'has_keys Document' 20 || fail_seen "no" "the document" "the document has the keyboard"
rig_key ctrl+End
rig_type " from light"
save_file "$DOC" "Leaves make sugar from light"

# ---- a workbook: typed in A2.
open_file "$BOOK" "Monsoon"
rig_wait 'has_keys Spreadsheet' 20 || fail_seen "no" "the grid" "the workbook has the keyboard"
rig_key Down
rig_type "Winter"
rig_key Return
save_file "$BOOK" "Monsoon|Winter"

# ---- a deck: written on the slide. Tab reaches the title and then the text,
# where Return makes a point of its own.
in_title() { has_keys Title; }
open_file "$DECK" "Magma rises"
for _ in $(seq 1 40); do
  in_title && break
  rig_key Tab
  sleep 0.3
done
in_title || fail_seen "no" "the Title field" "Tab reaches the slide's title"
rig_key End
rig_type " erupt"
rig_key Tab
rig_wait 'has_keys Text' 20 || fail_seen "no" "the slide's text" "Tab goes on from the title to the text"
rig_key ctrl+End
rig_key Return
rig_type "Lava cools"
save_file "$DECK" "Volcanoes erupt|Magma rises|Lava cools"
rig_shot office-slide

# ---- all three are open in the one window, and no save reached another's file.
rig_assert_eq "$(app_json 'len(s["windows"])')" 1 "one Office window"
for tab in Essay Rainfall Talk; do
  on_screen | grep -q "^\**page tab:$tab:" || fail_seen "no tab" "$tab" "$tab is open in a tab"
done
rig_assert_eq "$(in_file "$DOC")" "Leaves make sugar from light" "the document has its own text"
rig_assert_eq "$(in_file "$BOOK")" "Monsoon|Winter" "the workbook has its own cells"
rig_assert_eq "$(in_file "$DECK")" "Volcanoes erupt|Magma rises|Lava cools" "the deck has its own slide"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was refused"

# ---- tabs close, and their numbers come round. (Once one has closed, WebKitGTK
# may show the accessibility bus nothing of the page for a while, so from here
# on the window's title and the files tell.)
titled() { [ "$(app_title)" = "$1" ]; }

# close_all: Ctrl+W until Home shows (nothing here is unsaved).
close_all() {
  for _ in $(seq 1 60); do
    titled Office && return 0
    rig_key ctrl+w
    sleep 0.3
  done
  fail_seen "$(app_title)" "Office" "Ctrl+W closes $1"
}

# reopen FILE NAME: opens FILE; its editor has it and the keyboard.
reopen() {
  local name="$2"
  "$APP_BIN" office "$1" >>"$RIG_OUT/app-office.log" 2>&1
  rig_wait 'titled "$name - Office"' 60 || fail_seen "$(app_title)" "$name - Office" "$name opens"
  sleep 2
}

# give_up NAME TEXT: types TEXT and closes the tab with "Don't save".
give_up() {
  local name="$1"
  rig_type "$2"
  rig_key Return
  rig_wait 'titled "$name (not saved) - Office"' 20 || fail_seen "$(app_title)" "$name (not saved) - Office" "$name has unsaved changes"
  sleep 6 # an autosave keeps it meanwhile
  rig_key ctrl+w
  sleep 2
  rig_key Tab
  rig_key Return
  rig_wait 'titled Office' 20 || fail_seen "$(app_title)" "Office" "Don't save closes $name"
}

close_all "the three files"
reopen "$DOC" Essay
give_up Essay "thrown"
reopen "$BOOK" Rainfall
give_up Rainfall "thrown"

# There are 24 numbers and five are used: blank documents take the other 19,
# and the first three again.
for n in $(seq 1 22); do
  "$APP_BIN" docs >>"$RIG_OUT/app-office.log" 2>&1
  rig_wait 'titled "Untitled - Office"' 30 || fail_seen "$(app_title)" "Untitled - Office" "blank document $n opens"
  close_all "blank document $n"
done

# The same two numbers: each file is as it was saved (what is added to it and
# saved shows that), with nothing of what was given up.
reopen "$DOC" Essay
rig_key ctrl+End
rig_type " and air"
save_file "$DOC" "Leaves make sugar from light and air"
reopen "$BOOK" Rainfall
rig_key Down
rig_key Down
rig_type "Spring"
rig_key Return
save_file "$BOOK" "Monsoon|Winter|Spring"
rig_assert_eq "$(in_file "$DECK")" "Volcanoes erupt|Magma rises|Lava cools" "the deck has what was saved"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was refused"

echo "office ok"
