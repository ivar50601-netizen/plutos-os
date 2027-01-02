# shellcheck shell=bash
# What the tests of Office in the real app share: what it shows and what has
# the keyboard, read from the accessibility bus. Source after rig.sh, shell.sh
# and apphost.sh.

# office_pages_ready: the UI build has Office's page and its editors'.
office_pages_ready() {
  local page
  for page in office docs sheets slides; do
    if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/$page/index.html" ]; then
      echo "the UI build has no $page page; run desktop/docker/ui-run.sh npm run build:test" >&2
      return 1
    fi
  done
}

# One line per accessible object on screen, "role:name:text", with "*" before
# the one that has the keyboard.
on_screen() {
  python3 - <<'PY'
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def walk(acc, depth=0):
    try:
        text = ""
        t = acc.get_text_iface()
        if t is not None:
            text = Atspi.Text.get_text(t, 0, Atspi.Text.get_character_count(t)).replace("\n", " ")
        mark = "*" if acc.get_state_set().contains(Atspi.StateType.FOCUSED) else ""
        print(f"{mark}{acc.get_role_name()}:{acc.get_name() or ''}:{text}")
        kids = [acc.get_child_at_index(i) for i in range(acc.get_child_count())]
    except GLib.Error:
        return  # it went away meanwhile
    if depth < 64:
        for k in kids:
            if k is not None:
                walk(k, depth + 1)


walk(Atspi.get_desktop(0))
PY
}
# (grep -c reads to the end: with pipefail, -q could end on_screen early and
# turn a match into a failure.)
shows() { on_screen | grep -cF -- "$1" >/dev/null; }
# (An editor's frame is named "Document: Essay…": not that one.)
has_keys() { on_screen | grep -c -- "^\*[^:]*:$1:\([^ ]\|$\)" >/dev/null; }
# The cell $1 ("A1") of the workbook has the keyboard. It is the selected one,
# and it is what the accessibility bus gives the focus, not the grid around it.
# Its name is where it is, then what it holds: "A1, Monsoon"; "A1" when empty.
cell_has_keys() { on_screen | grep -c -- "^\*table cell:$1[,:]" >/dev/null; }

# Fails with what there is to see.
fail_seen() {
  rig_shot office-failed || true
  on_screen | head -n 80 >&2 || true
  tail -n 20 "$RIG_OUT/app-office.log" >&2 || true
  echo "pages the window refused to load: $(app_json 's["refused_loads"]')" >&2
  rig_assert_eq "$1" "$2" "$3"
}
