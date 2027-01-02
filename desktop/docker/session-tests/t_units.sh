#!/usr/bin/env bash
# Session test: the shipped session data. The login-screen entry validates,
# the user units verify, the skip condition answers right, and the units and
# portals config hold the documented values.
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
D=desktop/session/data

# desktop-file-validate knows only application entries. GDM's session key
# DesktopNames (which Ubuntu's own session files use too) is its one
# complaint; anything else fails the test.
E="$D/wayland-sessions/pikko-preview.desktop"
out="$(desktop-file-validate "$E" 2>&1 || true)"
out="$(grep -vxF "$E: error: file contains key \"DesktopNames\" in group \"Desktop Entry\", but keys extending the format should start with \"X-\"" <<<"$out" || true)"
rig_assert_eq "$out" "" "desktop-file-validate has nothing else to say"

# The units verify (syntax, the ordering of the whole transaction). The rig
# has no pikko-shell (built later) and no fcitx5, so the scratch copies
# run /usr/bin/true instead; nothing else in them changes.
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -m 700 "$TMP/run-user" "$TMP/units"
cp "$D"/units/*.service "$D"/units/*.target "$TMP/units/"
sed -i 's#^ExecStart=/usr/\(bin/pikko-shell\|libexec/pikko/pikko-safe\|bin/fcitx5 --replace\)$#ExecStart=/usr/bin/true#' "$TMP"/units/*.service
out="$(cd "$TMP/units" && XDG_RUNTIME_DIR="$TMP/run-user" systemd-analyze verify --user \
  pikko-session.target pikko-shell.service pikko-safe.service pikko-fcitx5.service 2>&1)" ||
  { echo "$out"; exit 1; }
rig_assert_eq "$out" "" "systemd-analyze verify is silent"

key() { # FILE KEY: every value of KEY
  sed -n "s/^$2=//p" "$1"
}
S="$D/units/pikko-shell.service"
rig_assert_eq "$(key "$S" PartOf)" graphical-session.target "shell PartOf"
rig_assert_eq "$(key "$S" EnvironmentFile)" "%t/pikko/trusted.env" "shell gets the real socket"
rig_assert_eq "$(key "$S" Restart)" on-failure "shell Restart"
rig_assert_eq "$(key "$S" RestartSec)" 1 "shell RestartSec"
rig_assert_eq "$(key "$S" StartLimitIntervalSec)" 300 "shell StartLimitIntervalSec"
rig_assert_eq "$(key "$S" RestartMode)" direct "shell RestartMode"
rig_assert_eq "$(key "$S" StartLimitBurst)" 3 "shell StartLimitBurst"
rig_assert_eq "$(key "$S" OnFailure)" pikko-safe.service "shell gives way to the safe desktop"
rig_assert_eq "$(key "$D/units/xdg-desktop-portal-wlr.service.d/pikko-trusted.conf" EnvironmentFile)" \
  "-%t/pikko/trusted.env" "the wlr portal gets the real socket when there is one"
grep -qx 'Wants=pikko-shell.service' "$D/units/pikko-session.target" ||
  rig_assert_eq "no" "yes" "the target pulls in the shell"

for u in localsearch-3.service tracker-miner-fs-3.service evolution-source-registry.service \
  evolution-calendar-factory.service evolution-addressbook-factory.service; do
  rig_assert_eq "$(key "$D/units/skip/$u.d/pikko-skip.conf" ExecCondition)" \
    /usr/libexec/pikko/pikko-not-in-pikko "$u is skipped in Plutos"
done

N="$D/libexec/pikko-not-in-pikko"
shellcheck "$N"
[ -x "$N" ] || rig_assert_eq "not executable" "executable" "pikko-not-in-pikko"
rc() { local r=0; "$@" || r=$?; echo "$r"; }
rig_assert_eq "$(rc env XDG_CURRENT_DESKTOP=Pikko:wlroots "$N")" 1 "skip in Pikko"
rig_assert_eq "$(rc env XDG_CURRENT_DESKTOP=Pikko "$N")" 1 "skip in Pikko (one name)"
rig_assert_eq "$(rc env XDG_CURRENT_DESKTOP=ubuntu:GNOME "$N")" 0 "run in GNOME"
rig_assert_eq "$(rc env -u XDG_CURRENT_DESKTOP "$N")" 0 "run with no desktop set"
rig_assert_eq "$(rc env XDG_CURRENT_DESKTOP=NotPikko "$N")" 0 "run in a desktop that only contains the word"

rig_assert_eq "$(cat "$D/portals/pikko-portals.conf")" "[preferred]
default=gtk
org.freedesktop.impl.portal.Screenshot=wlr
org.freedesktop.impl.portal.ScreenCast=wlr" "portals config"

rig_assert_eq "$(key "$E" Name)" "Plutos (preview)" "session Name"
rig_assert_eq "$(key "$E" Exec)" /usr/bin/pikko-session "session Exec"
rig_assert_eq "$(key "$E" DesktopNames)" "Pikko;wlroots" "session DesktopNames"
rig_assert_eq "$(key "$E" Type)" Application "session Type"

python3 -c 'import sys, xml.etree.ElementTree as ET; [ET.parse(f) for f in sys.argv[1:]]' \
  "$D/labwc/rc.xml" "$D/labwc/menu.xml"
# labwc's own keyboard defaults run programs (a terminal, a free-form
# launcher, amixer) with the real socket: Pikko lists its bindings itself and
# the only program a labwc config runs is `/usr/bin/pikko-shellctl <verb>`
# (by its absolute path: never looked up in PATH), each verb one of the
# shell's fixed Shell1 methods.
python3 - "$D/labwc/rc.xml" "$D/labwc/menu.xml" <<'PY'
import sys
import xml.etree.ElementTree as ET

VERBS = {"focus-ask-bar", "toggle-control-centre", "toggle-notifications", "volume-up", "volume-down",
         "mute-toggle", "brightness-up", "brightness-down", "toggle-command-bar", "open-terminal",
         "focus-menu-bar", "focus-dock", "open-home", "screenshot", "lock", "close-top-surface",
         "log-out", "focus-desktop", "focus-card", "toggle-overview", "screenshot-bar", "open-settings", "force-quit"}
local = lambda tag: tag.rsplit("}", 1)[-1]
rc = ET.parse(sys.argv[1]).getroot()
for kb in (e for e in rc.iter() if local(e.tag) == "keyboard"):
    if any(local(c.tag) == "default" for c in kb):
        sys.exit("rc.xml: <keyboard> loads labwc's <default /> bindings")
for path in sys.argv[1:]:
    for e in ET.parse(path).getroot().iter():
        # labwc's Exit ends the session with nothing asked: Log out is the
        # shell's (pikko-shellctl log-out).
        if local(e.tag) == "action" and e.get("name", "").lower() == "exit":
            sys.exit(f"{path}: uses labwc's Exit, not pikko-shellctl log-out")
        if local(e.tag) == "action" and e.get("name", "").lower() == "execute":
            words = (e.get("command") or "").split(" ")
            if e.get("name") != "Execute" or len(words) != 2 or words[0] != "/usr/bin/pikko-shellctl" or words[1] not in VERBS:
                sys.exit(f"{path}: runs {e.get('command')!r}, not /usr/bin/pikko-shellctl with a fixed verb")
PY
grep -q '<keybind key="Super_L" onRelease="yes"><action name="Execute" command="/usr/bin/pikko-shellctl focus-ask-bar" /></keybind>' "$D/labwc/rc.xml" ||
  rig_assert_eq "missing" "Super_L" "a Super tap focuses the ask bar"
grep -q '<keybind key="W-c"><action name="Execute" command="/usr/bin/pikko-shellctl toggle-control-centre" /></keybind>' "$D/labwc/rc.xml" ||
  rig_assert_eq "missing" "W-c" "Super+C opens the control centre"
# Super+N opens the notification history; the volume and brightness keys
# change the level through the shell (which shows the OSD); Super+Space
# opens the command bar.
for b in 'W-n:toggle-notifications' 'XF86AudioRaiseVolume:volume-up' 'XF86AudioLowerVolume:volume-down' \
  'XF86AudioMute:mute-toggle' 'XF86MonBrightnessUp:brightness-up' 'XF86MonBrightnessDown:brightness-down' \
  'W-space:toggle-command-bar' 'W-m:focus-menu-bar' 'W-d:focus-dock' 'W-e:open-home' \
  'C-A-t:open-terminal' 'Print:screenshot' 'W-l:lock' 'W-S-d:focus-desktop' 'W-p:focus-card' \
  'C-comma:open-settings' 'C-A-Escape:force-quit' 'W-Tab:toggle-overview' 'S-Print:screenshot-bar'; do
  grep -q "<keybind key=\"${b%%:*}\"><action name=\"Execute\" command=\"/usr/bin/pikko-shellctl ${b#*:}\" /></keybind>" "$D/labwc/rc.xml" ||
    rig_assert_eq "missing" "${b%%:*}" "rc.xml binds ${b#*:}"
done
glib-compile-schemas --strict --dry-run "$D/schemas" ||
  rig_assert_eq "invalid" "valid" "the shell's schema compiles"
grep -q "<default>\['org.pikkoos.Files.desktop', 'org.pikkoos.Terminal.desktop', 'firefox_firefox.desktop', 'firefox.desktop', 'org.pikkoos.Notes.desktop', 'org.pikkoos.Office.desktop', 'org.pikkoos.Calculator.desktop'\]</default>" \
  "$D/schemas/org.pikkoos.shell.gschema.xml" || rig_assert_eq "missing" "pinned-apps" "the dock's default pins"
for b in A-Tab A-S-Tab A-F4 W-Left W-Right W-Up W-S-Left W-S-Right W-h W-plus W-equal W-S-plus W-KP_Add \
  W-minus W-S-underscore W-KP_Subtract; do
  grep -q "<keybind key=\"$b\">" "$D/labwc/rc.xml" || rig_assert_eq "missing" "$b" "rc.xml lists the window keybinds"
done
# Super+D is Pikko's (keyboard into the dock): labwc's own show-desktop
# isn't bound; Esc is each surface's own, never a global binding.
if grep -qi 'ToggleShowDesktop\|key="Escape"' "$D/labwc/rc.xml"; then
  rig_assert_eq "bound" "not bound" "no show-desktop and no global Esc"
fi
if grep -q '^LABWC_UPDATE_ACTIVATION_ENV' "$D/labwc/environment"; then
  rig_assert_eq "sets it" "leaves it to pikko-session" "labwc environment must not re-enable the activation update"
fi
if grep -q '^XKB_' "$D/labwc/environment"; then
  rig_assert_eq "sets XKB" "leaves XKB alone" "labwc environment (the layout comes from GNOME's setting)"
fi
