#!/usr/bin/env bash
# Session test (issue #753): with the home up over the windows (a Super
# tap, ADR-0066), choosing an app that is already open puts the home back
# under the windows and gives that app's window the keyboard, even when
# another app was in front. The stand-in for Files keeps one window, as
# Files does: choosing it again shows the window it has.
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

# The stand-in for Files: one window, shown again when it is started again.
home_held_before_shell() {
  FILES_TEXT="$RIG_RUNTIME/files.txt"
  cat >"$RIG_RUNTIME/bin/files-standin" <<PY
#!/usr/bin/env python3
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk
app = Gtk.Application(application_id="org.pikkoos.Files")
state = {}
def activate(a):
    if "w" not in state:
        w = state["w"] = Gtk.ApplicationWindow(application=a, title="Files one")
        w.set_default_size(480, 320)
        v = Gtk.TextView()
        b = v.get_buffer()
        b.connect("changed", lambda b: open("$FILES_TEXT", "w").write(b.get_text(b.get_start_iter(), b.get_end_iter(), True)))
        w.set_child(v)
        v.grab_focus()
    state["w"].present()
app.connect("activate", activate)
app.run([])
PY
  chmod +x "$RIG_RUNTIME/bin/files-standin"
  printf '[Desktop Entry]\nType=Application\nName=Files\nExec=files-standin\n' \
    >"$XDG_DATA_HOME/applications/org.pikkoos.Files.desktop"
}
home_held_up 1

choose_files() { shell_call_as home '{"id":9,"body":{"call":"apps_launch","args":{"desktop_id":"org.pikkoos.Files.desktop"}}}'; }

# ------------------------------------------------ Files open, in front
reply="$(choose_files)"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Files starts from the home"
expect_front "Files one" "Files is in front"
rig_type "a"
expect_typed "$FILES_TEXT" "a" "Files has the keyboard"

# ------------------------------------------------ chosen again on the raised home
rig_key super
expect_line "Super, Files in front: the keyboard is in the Ask Plutos line"
reply="$(choose_files)"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Files chosen again"
expect_line_let_go "choosing Files, already open, puts the home back"
rig_type "b"
expect_typed "$FILES_TEXT" "ab" "and Files has the keyboard"

# ------------------------------------------------ another app in front
OTHER_TEXT="$RIG_RUNTIME/other.txt"
rig_spawn python3 "$TESTAPP" --record "$OTHER_TEXT" "Other app" >"$RIG_OUT/testapp-other.log" 2>&1
expect_front "Other app" "the other app is in front"
rig_type "x"
expect_typed "$OTHER_TEXT" "x" "the other app has the keyboard"
rig_key super
expect_line "Super, another app in front"
reply="$(choose_files)"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Files chosen over the other app"
expect_line_let_go "the home goes back"
expect_front "Files one" "Files comes in front of the other app"
rig_type "c"
expect_typed "$FILES_TEXT" "abc" "Files has the keyboard"
rig_assert_eq "$(typed "$OTHER_TEXT")" "x" "and the other app doesn't"

rig_log "t_home_chosen: ok"
