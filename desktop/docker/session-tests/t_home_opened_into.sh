#!/usr/bin/env bash
# Session test (issue #758): with the home up over the windows (a Super
# tap, ADR-0066), a file opened from the home in an app that is already
# open puts the home back under the windows and gives that app's window the
# keyboard, as choosing the app does (#753), also with another app in
# front. The stand-in for Files keeps one window, as Files does: a file
# opened in it shows the window it has. Clock, opened from the home in the
# same way, takes the same path in the shell.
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

# The stand-in for Files, which opens text files and folders: one window,
# shown again when it is started again. A file in the saved thread, so the
# home has a token for it.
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
  printf '[Desktop Entry]\nType=Application\nName=Files\nExec=files-standin %%f\nMimeType=text/plain;inode/directory;\n' \
    >"$XDG_DATA_HOME/applications/org.pikkoos.Files.desktop"
  printf '[Default Applications]\ntext/plain=org.pikkoos.Files.desktop\ninode/directory=org.pikkoos.Files.desktop\n' \
    >"$XDG_CONFIG_HOME/mimeapps.list"
  NOTES="$RIG_RUNTIME/notes/notes.txt"
  mkdir -p "$(dirname "$NOTES")"
  echo "notes" >"$NOTES"
  (
    umask 077
    mkdir -p "$XDG_DATA_HOME/pikko/home"
    python3 -c 'import json, sys; print(json.dumps({"v": 1, "items": [{"id": "f1", "kind": "file", "at": 1, "path": sys.argv[1], "name": "notes.txt"}]}))' \
      "$NOTES" >"$XDG_DATA_HOME/pikko/home/thread.json"
  )
}
home_held_up 1

choose_files() { shell_call_as home '{"id":9,"body":{"call":"apps_launch","args":{"desktop_id":"org.pikkoos.Files.desktop"}}}'; }
# Opens notes.txt from the home, WITH "default" (the app for its type) or
# "files" (its folder). The token is the one the host issues on a load; the
# live page may save its thread meanwhile, which forgets tokens it doesn't
# hold, so a few tries.
open_notes() { # WITH
  local reply token
  for _ in 1 2 3 4 5; do
    reply="$(shell_call_as home '{"id":10,"body":{"call":"home_thread_load"}}')"
    token="$(json_get "$reply" '[i["token"] for i in json.loads(j["ok"]["json"])["items"] if i.get("kind") == "file"][0]')"
    reply="$(shell_call_as home "{\"id\":11,\"body\":{\"call\":\"home_open_file\",\"args\":{\"token\":\"$token\",\"with\":\"$1\"}}}")"
    [ "$(json_get "$reply" 'j["err"]')" = None ] && return 0
    sleep 1
  done
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "notes.txt opens from the home ($1)"
}

# ------------------------------------------------ Files open, in front
reply="$(choose_files)"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Files starts from the home"
expect_front "Files one" "Files is in front"
rig_type "a"
expect_typed "$FILES_TEXT" "a" "Files has the keyboard"

# ------------------------------------------------ a file opened in it from the raised home
rig_key super
expect_line "Super, Files in front: the keyboard is in the Ask Plutos line"
open_notes default
expect_line_let_go "a file opened in Files, already open, puts the home back"
rig_type "b"
expect_typed "$FILES_TEXT" "ab" "and Files has the keyboard"

# ------------------------------------------------ its folder, another app in front
OTHER_TEXT="$RIG_RUNTIME/other.txt"
rig_spawn python3 "$TESTAPP" --record "$OTHER_TEXT" "Other app" >"$RIG_OUT/testapp-other.log" 2>&1
expect_front "Other app" "the other app is in front"
rig_type "x"
expect_typed "$OTHER_TEXT" "x" "the other app has the keyboard"
rig_key super
expect_line "Super, another app in front"
open_notes files
expect_line_let_go "the file's folder opened in Files puts the home back"
expect_front "Files one" "Files comes in front of the other app"
rig_type "c"
expect_typed "$FILES_TEXT" "abc" "Files has the keyboard"
rig_assert_eq "$(typed "$OTHER_TEXT")" "x" "and the other app doesn't"

rig_log "t_home_opened_into: ok"
