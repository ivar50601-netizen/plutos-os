#!/usr/bin/env bash
# Plutos's own apps over rings (Task 23): Notes and Office's Sheets publish
# their trees through pikko-labwc, and do nothing while nobody reads them.
# (The dock is t_pap_shell.sh's, the verbs t_pap_office.sh's, and which picture
# a tree goes with t_pap_frames.sh's.)
#   no_tree_work_while_unobserved: while Notes is typed into, not a byte goes
#     into its ring; the ring takes one page of memory; and idle, Notes takes no
#     processor time to speak of
#   notes_tree_arrives_over_ring, and follows what is typed
#   a_window_without_its_tree_is_the_bridges (its rights taken away), and
#     given back it is its own again
#   interim_socket_is_gone: no way around the compositor is left, whatever an
#     old setting says
#   ring_size_env_override_applies (PLUTOS_PAP_RING_BYTES)
#   sheets_tree_arrives_over_ring, through the smallest ring there is
#   slides_text_is_what_the_slide_says: the texts written on a slide are read
#     by their names, a line for each point
#   the_tree_goes_with_the_window
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh

TMP="$(mktemp -d /tmp/cc-pap-apps.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in "$TMP"/*.err "${RIG_OUT:-/nonexistent}"/app-*.log; do [ -f "$f" ] || continue; echo "--- $f" >&2; { grep -i pap "$f" || true; } | tail -n 15 | cut -c -600 >&2; done; }; exec 5>&- 7>&-; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
fail() { echo "$*" >&2; exit 1; }

pap_build "$TMP/pap"
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"
shell_build
app_build
APP_BIN="$(pap_app_bin "$APP_BIN")"
rig_up --trusted
shell_start
pap_admin_up
pap_grant org.pikkoos.Notes 7
pap_grant org.pikkoos.Office 7
export XDG_SESSION_TYPE=wayland HOME="$RIG_RUNTIME/home" GTK_A11Y=atspi
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$HOME/Documents"
echo '{}' >"$TMP/guard.json"
rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud >>"$RIG_OUT/agentd.log" 2>&1
rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 20 || fail "agentd did not start"

dump() { # NAME: what the helper reads now
  "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 >"$TMP/$1.jsonl" 2>"$TMP/$1.err" || fail "$1: the read failed"
}
nodes() { jq -c '.nodes[]?' "$TMP/$1.jsonl"; } # NAME
by_key() { nodes "$1" | jq -c --arg k "$2" 'select(.key == $k)'; } # NAME KEY
# The bytes of the different names, keys and values in a read: a tree that came
# through a ring put at least these in it.
text_bytes() { # NAME
  nodes "$1" | jq -s '[.[] | .name, .key, .value | select(. != null) | tostring] | unique | map(utf8bytelength) | add // 0'
}
rings() { pap_hook "pap count" | jq '.live - .shell'; } # the apps' scenes

# The processor time (ms) of $APP_PID and everything under it.
cpu_ms() {
  python3 -I - "$APP_PID" <<'PY'
import os, sys

kids, ticks = {}, {}
for p in filter(str.isdigit, os.listdir("/proc")):
    try:
        f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
    except OSError:
        continue
    kids.setdefault(int(f[1]), []).append(int(p))
    ticks[int(p)] = int(f[11]) + int(f[12])
todo, total = [int(sys.argv[1])], 0
while todo:
    p = todo.pop()
    total += ticks.get(p, 0)
    todo += kids.get(p, [])
print(total * 1000 // os.sysconf("SC_CLK_TCK"))
PY
}
# Another window in front while Notes is measured, so Notes's caret doesn't
# blink. WebKit blinks a caret for as long as its window is in front (GTK's
# cursor-blink setting doesn't stop it), and each blink draws the whole
# window again: about 16 frames in 10 s, which cost 80 to 140 ms on GitHub's
# runners and 270 to 300 ms on a busy 16-core one. What is measured is
# Notes's own work.
cat >"$TMP/front.py" <<'PY'
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk
app = Gtk.Application(flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", lambda a: Gtk.ApplicationWindow(application=a, title="In front").present())
app.run([])
PY
idle_cpu() { # SECONDS: ms of processor time in that long, doing nothing
  local before front
  env GTK_A11Y=none python3 "$TMP/front.py" >/dev/null 2>&1 &
  front=$!
  sleep 2
  before="$(cpu_ms)"
  sleep "$1"
  echo $(($(cpu_ms) - before))
  kill "$front" 2>/dev/null || true
  wait "$front" 2>/dev/null || true
  # Notes is in front again, its caret where it was.
  sleep 1
}

# ---- no_tree_work_while_unobserved
APP_PAGE="" app_start notes
rig_wait '[ "$(rings)" = 1 ]' 30 || fail "Notes has no scene: $(pap_hook "pap count")"
# The first key can be lost while the window takes the keyboard.
note_count() { find "$XDG_DATA_HOME/pikko/notes" -maxdepth 1 -name '*.json' 2>/dev/null | wc -l; }
rig_wait 'rig_key ctrl+n; sleep 0.6; [ "$(note_count)" -gt 0 ]' 30 || fail "Ctrl+N opened no note"
rig_type "nobody reads this"
sleep 3
# The shell's rings and Notes's: all alike.
rig_assert_eq "$(pap_rings | sort -u)" "0 4096" "typing writes nothing into a ring, and each takes one page"
UNOBSERVED="$(idle_cpu 10)"
echo "unobserved: $UNOBSERVED ms of processor time in 10 s, $(rig_mem "$APP_PID") KiB (Pss) in the host"
# Nothing is drawn (see idle_cpu); 2% of one processor allows for the
# app's own timers.
[ "$UNOBSERVED" -le 200 ] || fail "Notes works while nobody reads it: $UNOBSERVED ms in 10 s"
echo "ok: no_tree_work_while_unobserved"

# ---- notes_tree_arrives_over_ring
dump notes
grep -Eq "pap read: 1 window\(s\)" "$TMP/notes.err" || fail "Notes's own tree was not read: $(grep 'pap read' "$TMP/notes.err")"
rig_assert_eq "$(by_key notes notes.new | jq -r .role)" Button "its New button is there"
rig_assert_eq "$(by_key notes notes.body | jq -r '.value' | grep -c "nobody reads this")" 1 "and what was typed before anybody read"
rig_assert_eq "$(by_key notes notes.new | jq '(.actions // []) | index(1) != null')" true "a press may be asked of it"
# Every ring was empty before this read (above).
TEXT="$(text_bytes notes)"
RING="$(pap_rings | sort -n | tail -n 1 | cut -d' ' -f1)"
[ "$TEXT" -gt 0 ] && [ "${RING:-0}" -ge "$TEXT" ] ||
  fail "the tree did not go through a ring: ${RING:-0} bytes in the fullest one, $TEXT bytes of text in the tree"
echo "Notes's tree: $RING bytes in its ring, $TEXT bytes of text"
rig_type " and more"
sleep 1
dump notes2
rig_assert_eq "$(by_key notes2 notes.body | jq -r '.value' | grep -c "nobody reads this and more")" 1 "the tree follows the typing"
AFTER="$(idle_cpu 10)"
echo "after the reader left: $AFTER ms of processor time in 10 s"
[ "$AFTER" -le 200 ] || fail "Notes goes on working after its reader left: $AFTER ms in 10 s"
echo "ok: notes_tree_arrives_over_ring"

# ---- a_window_without_its_tree_is_the_bridges
# The window is still read, through the accessibility tree (what WebKit puts
# there of a page is much less than its own tree has).
pap_grant org.pikkoos.Notes 0
bridge_reads() { # the accessibility tree of a page is built when first asked for
  dump bridged
  grep -q "have their app's own tree" "$TMP/bridged.err" && fail "a tree without rights was used: $(cat "$TMP/bridged.err")"
  rig_assert_eq "$(by_key bridged notes.new)" "" "nothing of its own tree is left"
  [ -n "$(nodes bridged | jq -c 'select(.role == "MultilineTextInput")')" ]
}
rig_wait bridge_reads 30 || fail "the bridge read no text field of Notes: $(nodes bridged | jq -c '[.role, .name, .key, .states]' | head -n 30)"
pap_grant org.pikkoos.Notes 7
dump back
rig_assert_eq "$(by_key back notes.new | jq -r .role)" Button "its own tree again"
echo "ok: a_window_without_its_tree_is_the_bridges"

# ---- interim_socket_is_gone
# Stage 2 had a socket of the helper's own, turned on by this variable.
PIKKO_PAP_INTERIM=1 "$DRIVE" --fake-guard "$TMP/guard.json" pap-tree "wait:$TMP/looked" >"$TMP/old.jsonl" 2>"$TMP/old.err" &
OLD_PID=$!
helper_pid() { pgrep -P "$OLD_PID" -x pikko-input-hel; }
rig_wait 'grep -q "\"kind\":\"tree\"" "$TMP/old.jsonl"' 15 || fail "the helper read nothing: $(cat "$TMP/old.err")"
helper_pid >/dev/null || fail "the helper is gone already, so this shows nothing"
rig_assert_eq "$(find "$XDG_RUNTIME_DIR/pikko" -path '*pap*')" "" "the helper makes no socket"
rig_assert_eq "$(grep -c 'pikko/pap' /proc/net/unix || true)" 0 "and nobody listens on one"
touch "$TMP/looked"
wait "$OLD_PID" || fail "the read failed: $(cat "$TMP/old.err")"
echo "ok: interim_socket_is_gone"

# ---- ring_size_env_override_applies
pap_sizes() {
  python3 -I - "$RIG_LABWC_PID" <<'PY'
import os, sys

folder = f"/proc/{sys.argv[1]}/fd"
sizes = []
for fd in os.listdir(folder):
    try:
        if os.readlink(f"{folder}/{fd}").startswith("/memfd:pap-ring"):
            sizes.append(os.stat(f"{folder}/{fd}").st_size)
    except OSError:
        pass
print(*sorted(sizes))
PY
}
case " $(pap_sizes) " in *" 131072 "*) fail "a ring is small already" ;; esac
python3 -I - "$HOME/Documents/Marks.pikkosheet" <<'PY'
import json, sys, zipfile

cells = [{"row": r, "col": c, "input": f"R{r}C{c} " + "x" * 40, "fmt": "General", "bold": False}
         for r in range(200) for c in range(8)]
body = {"format_version": 1, "title": "Marks",
        "sheets": [{"name": "Sheet1", "col_widths": [], "cells": cells, "charts": []}]}
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("body.json", json.dumps(body))
PY
export PLUTOS_PAP_RING_BYTES=131072
APP_PAGE="" app_start office "$HOME/Documents/Marks.pikkosheet"
unset PLUTOS_PAP_RING_BYTES
rig_wait 'app_title | grep -q "^Marks"' 60 || fail "the workbook did not open: $(app_title)"
rig_wait '[ "$(rings)" = 2 ]' 30 || fail "Office has no scene: $(pap_hook "pap count")"
case " $(pap_sizes) " in *" 131072 "*) ;; *) fail "no ring of 128 KiB: $(pap_sizes)" ;; esac
echo "ok: ring_size_env_override_applies"

# ---- sheets_tree_arrives_over_ring
sheets_read() {
  dump sheets
  # Counted, not grep -q: that stops reading, and the pipe would fail.
  [ -n "$(by_key sheets tab.0)" ] && [ "$(nodes sheets | jq -r '.name // empty, (.value | strings)' | grep -c "R3C2 x")" -ge 1 ]
}
rig_wait sheets_read 40 || fail "the workbook's cells were not read: $(nodes sheets | jq -c '[.role, .name, .key, .value]' | cut -c -120 | head -n 40)"
grep -Eq "pap read: [12] window\(s\)" "$TMP/sheets.err" || fail "Office's own tree was not read"
echo "ok: sheets_tree_arrives_over_ring"

# ---- slides_text_is_what_the_slide_says
python3 -I - "$HOME/Documents/Talk.pikkoslides" <<'PY'
import json, sys, zipfile

run = lambda text, **on: {"text": text, **on}
body = {"format_version": 1, "title": "Talk", "theme": "Plain",
        "slides": [{"layout": "TitleBody", "title": [run("Volcanoes")],
                    "body": [[run("Magma "), run("rises", bold=True)], [run("Lava cools")]],
                    "notes": "Show the map"}]}
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("body.json", json.dumps(body))
PY
"$APP_BIN" office "$HOME/Documents/Talk.pikkoslides" >>"$RIG_OUT/app-office.log" 2>&1
rig_wait 'app_title | grep -q "^Talk"' 60 || fail "the deck did not open: $(app_title)"
value_of() { nodes "$1" | jq -r --arg n "$2" 'select(.name == $n and (.value | type) == "string") | .value'; } # OUT NAME
slide_read() { dump slide && [ "$(value_of slide Title)" = Volcanoes ]; }
rig_wait slide_read 40 || fail "the slide's title was not read: $(nodes slide | jq -c '[.role, .name, .key, .value]' | cut -c -120 | head -n 60)"
rig_assert_eq "$(value_of slide Text)" $'Magma rises\nLava cools' "each point is a line"
rig_assert_eq "$(value_of slide Notes)" "Show the map" "and the notes are under it"
echo "ok: slides_text_is_what_the_slide_says"

# ---- the_tree_goes_with_the_window
kill "$APP_PID"
rig_wait '[ "$(rings)" = 1 ]' 20 || fail "Office's scene outlived it: $(pap_hook "pap count")"
dump gone
rig_assert_eq "$(by_key gone tab.0)" "" "nothing of it is left to click"
echo "ok: the_tree_goes_with_the_window"

echo "pap apps OK"
