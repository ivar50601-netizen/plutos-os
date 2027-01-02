#!/usr/bin/env bash
# App test: every template on Office's Home opens in the real app. Each is
# chosen from Home with the keyboard, as a person would, in an Office started
# for it: it opens in a tab of its own, in its own editor, with its name and
# what it holds, and not saved.
# The invoice and the budget calculate: their totals show, and change when a
# number does. The files are the ones the package carries
# (desktop/apps/office/data/templates), read from this checkout.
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
export PIKKO_TEMPLATES_DIR="$PWD/desktop/apps/office/data/templates"

titled() { [ "$(app_title)" = "$1" ]; }
on_button() { on_screen | grep -c -- "^\*[^:]*:$1:" >/dev/null; }

# Tab to the button called $1.
tab_to() {
  for _ in $(seq 1 30); do
    on_button "$1" && return
    rig_key Tab
    sleep 0.3
  done
  on_button "$1" || fail_seen "no" "$1" "Tab reaches it"
}

# from_template WORDS NAME TEXT: starts Office in an empty home, and on its
# Home page Tab to "New WORDS, from a template" and Return; a tab called NAME
# opens whose editor shows TEXT.
from_template() {
  local words="$1" name="$2" text="$3"
  if [ -n "$APP_PID" ]; then
    kill "$APP_PID"
    rig_wait '! rig_bus_has session "$APP_BUS"' 20 || rig_assert_eq "still there" "gone" "Office ends"
  fi
  export HOME="$RIG_RUNTIME/home-$name"
  export XDG_STATE_HOME="$HOME/.local/state"
  mkdir -p "$HOME/Documents"
  APP_PAGE="" app_start office
  rig_wait '[ "$(shell_json "[t[\"activated\"] for t in s[\"toplevels\"] if t[\"app_id\"] == \"org.pikkoos.Office\"]")" = "[True]" ]' 30 ||
    fail_seen "$(shell_json 's["toplevels"]')" "Office, activated" "Office has the keyboard"
  rig_wait "shows 'New letter, from a template'" 60 || fail_seen "not shown" "the letter" "Home is there"
  # Three templates are in the first row; the others are under More templates.
  if ! shows "New $words, from a template"; then
    tab_to "More templates"
    rig_key Return
  fi
  rig_wait "shows 'New $words, from a template'" 20 || fail_seen "not shown" "$words" "Home offers it"
  if [ "$name" = Letter ]; then rig_shot office-templates-home; fi
  tab_to "New $words, from a template"
  rig_key Return
  rig_wait "shows '$text'" 60 || fail_seen "not shown" "$text" "the $words opens in its editor"
  on_screen | grep -c "^\**page tab:$name:" >/dev/null || fail_seen "no tab" "$name" "its tab has its name"
  rig_assert_eq "$(app_title)" "$name - Office" "the window is called after it"
  rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was refused when the $words opened"
  rig_assert_eq "$(find "$HOME/Documents" -type f | wc -l)" 0 "opening the $words made no file"
}

# go_to FROM CELL KEY TIMES [KEY TIMES]: with the keyboard in the cell FROM,
# presses the arrow keys until CELL is the selected one, as the formula bar
# names it, and has the keyboard.
go_to() {
  local from="$1" cell="$2" key n
  shift 2
  rig_wait "cell_has_keys $from" 20 || fail_seen "no" "the cell $from" "the workbook has the keyboard"
  while [ "$#" -gt 0 ]; do
    key="$1" n="$2"
    shift 2
    for _ in $(seq 1 "$n"); do
      rig_key "$key"
      sleep 0.15
    done
  done
  rig_wait "shows ':Formula bar:$cell '" 10 || fail_seen "another cell" "$cell" "the arrow keys reach it"
  rig_wait "cell_has_keys $cell" 10 || fail_seen "no" "the cell $cell" "it has the keyboard"
}

# sums WHAT NUMBER…: each number is on screen.
sums() {
  local what="$1" sum
  shift
  for sum in "$@"; do
    rig_wait "shows ':$sum'" 20 || fail_seen "not shown" "$sum" "$what"
  done
}

from_template letter Letter "Dear (their name),"
rig_shot template-letter
from_template CV CV "Education and training"
rig_shot template-cv

# 2 x 50, 1 x 120 and 3 x 15 with 10% tax; then 4 of the first one. (The
# window shows 14 rows: at the total, the lines still show too.)
from_template invoice Invoice "Invoice no."
rig_shot template-invoice
go_to A1 A22 Down 21
sums "the invoice's amounts, subtotal, tax and total" 100.00 120.00 45.00 265.00 10.00% 26.50 291.50
rig_shot template-invoice-total
go_to A22 B12 Up 10 Right 1
rig_type 4
rig_key Return
sums "four of the first line" 200.00 365.00 36.50 401.50
rig_wait 'titled "Invoice (not saved) - Office"' 20 || fail_seen "$(app_title)" "Invoice (not saved)" "the edit isn't saved anywhere yet"

# 3200 in, 2500 planned; then 500 is spent on food, where 450 was planned.
from_template budget Budget "Money in"
rig_shot template-budget
go_to A1 A21 Down 20
sums "the budget's money in and out, and what is left" 3200.00 2500.00 700.00
rig_shot template-budget-left
go_to A21 C12 Up 9 Right 2
rig_type 500
rig_key Return
sums "500 spent on food" -50.00 500.00 2700.00

from_template presentation Presentation "Title of your talk"
rig_shot template-presentation
from_template essay Essay "Essay title"
rig_shot template-essay

echo "office templates ok"
