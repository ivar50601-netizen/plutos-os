#!/usr/bin/env bash
# App test: a window without its own top (the Calculator's; app-host's
# window.rs) gets what Clock's top gives its page.
# - The page is told the system's high contrast (the `contrast` event) when
#   it is ready, and again when the setting changes.
# - Tab off the page's last part never stays in the text view WebKit keeps,
#   0 px big, in every web view: Tab comes back into the page, and Space
#   then presses what has the keyboard.
# Every check runs, and the test fails at the end if one of them did.
# Functions take commands in single quotes on purpose.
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

BAD=0
finish() {
  local rc=$?
  gsettings set org.gnome.desktop.a11y.interface high-contrast false 2>/dev/null || true
  if [ "$rc" != 0 ] || [ "$BAD" != 0 ]; then
    tail -n 20 "$RIG_OUT/app-calculator.log" >&2 || true
  fi
  rig_down
}
trap finish EXIT

is() { # GOT WANT WHAT
  [ "$1" = "$2" ] && return 0
  echo "NOT RIGHT: $3: got '$1', want '$2'" >&2
  BAD=$((BAD + 1))
}

soon() { # CMD WANT WHAT: CMD prints WANT within 5 s
  local got="" i
  for ((i = 0; i < 25; i++)); do
    got="$(eval "$1" 2>/dev/null || true)"
    [ "$got" = "$2" ] && return 0
    sleep 0.2
  done
  is "$got" "$2" "$3"
}

shell_build
app_build
rig_up
# The shell lists the toplevels; labwc gives the new window the keyboard.
shell_start
gsettings set org.gnome.desktop.a11y.interface high-contrast false
app_start calculator

page_ran() { [[ "$(app_title)" =~ ^Count\ [0-9]+$ ]]; }
rig_wait page_ran 30 || is "$(app_title)" "Count N" "the test page ran"
count() { app_title | sed 's/^Count //'; }
told() { app_json "s['event_counts'].get('contrast', 0)"; }
told_more() { [ "$(told)" -gt "$1" ] && echo yes || echo no; }
is "$(app_json 's["windows"][0]["top"]')" None "the Calculator's window has no top of its own"

# ------------------------------------------------------------ high contrast
soon told 1 "the page is told the contrast once it is ready"
was_told="$(told)"
gsettings set org.gnome.desktop.a11y.interface high-contrast true
soon "told_more $was_told" yes "the page is told when high contrast is switched on"
was_told="$(told)"
gsettings set org.gnome.desktop.a11y.interface high-contrast false
soon "told_more $was_told" yes "and when it is switched off"

# ------------------------------------------------------------- the keyboard
# The page's only part is "Add one": Tab reaches it, and Space adds one.
before="$(count)"
rig_key Tab
rig_key space
soon count "$((before + 1))" "Tab reaches the page's first part"
# Tab goes off the page's last part. However the window goes round, within a
# few presses Tab is back on "Add one": Space typed into WebKit's own text
# view adds nothing.
back=no
for _ in 1 2 3 4; do
  before="$(count)"
  rig_key Tab
  rig_key space
  sleep 0.5
  if [ "$(count)" = "$((before + 1))" ]; then
    back=yes
    break
  fi
done
is "$back" yes "Tab off the page's last part comes back into the page"

[ "$BAD" = 0 ] || {
  echo "$BAD checks failed" >&2
  exit 1
}
echo "app contrast ok"
