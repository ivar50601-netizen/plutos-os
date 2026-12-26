#!/usr/bin/env bash
# Installs the pikko and pikko-desktop .debs into a clean Ubuntu 26.04 and
# checks the packaging promises (plan: Global Constraints, Packaging):
# - the files the session expects are at their fixed paths, and the session
#   entry, the schemas, the user units and the labwc config are valid;
# - no test hook is built in (test-hooks is never packaged);
# - no maintainer scripts at all, so nothing touches a home folder;
# - reinstalling (an upgrade) leaves a running shell alone;
# - purge removes the package's own files and nothing in /home;
# - lintian finds no errors.
# Run by desktop/docker/package.Dockerfile (as root, debs in /debs). Prints
# DESKTOP PACKAGE TEST OK.
set -euo pipefail

fail() {
  echo "FAIL: $*"
  exit 1
}

PIKKO_DEB="$(ls /debs/pikko_*.deb)"
DEB="$(ls /debs/pikko-desktop_*.deb)"

# Before installing: lintian on the package as built.
out="$(lintian --fail-on error --tag-display-limit 0 "$DEB" 2>&1)" || {
  echo "$out"
  fail "lintian reports errors"
}
echo "lintian (no errors):"
echo "${out:-  nothing to report}"

apt-get update -qq >/dev/null
apt-get install -y -qq "$PIKKO_DEB" "$DEB" >/tmp/install.log 2>&1 || {
  cat /tmp/install.log
  fail "install pikko and pikko-desktop"
}

# The files the session finds at fixed paths.
for f in \
  /usr/bin/pikko-shell /usr/bin/pikko-shellctl /usr/bin/pikko-session /usr/bin/pikko-mem \
  /usr/libexec/pikko/pikko-session-start /usr/libexec/pikko/pikko-not-in-pikko \
  /usr/libexec/pikko/pikko-safe; do
  [ -x "$f" ] || fail "$f is missing or not executable"
done
for f in \
  /usr/share/wayland-sessions/pikko-preview.desktop \
  /usr/share/pikko/labwc/rc.xml /usr/share/pikko/labwc/menu.xml /usr/share/pikko/labwc/environment \
  /usr/share/pikko/wallpapers/sunrise.jpg /usr/share/pikko/wallpapers/dawn.jpg \
  /usr/share/pikko/wallpapers/night.jpg /usr/share/pikko/wallpapers/monsoon.jpg \
  /usr/share/themes/Pikko/labwc/themerc /usr/share/themes/Pikko/labwc/close.svg \
  /usr/share/themes/Pikko/labwc/iconify.svg /usr/share/themes/Pikko/labwc/max.svg \
  /usr/share/themes/Pikko/labwc/max_toggled.svg \
  /usr/lib/systemd/user/pikko-session.target /usr/lib/systemd/user/pikko-shell.service \
  /usr/lib/systemd/user/pikko-safe.service \
  /usr/lib/systemd/user/xdg-desktop-portal-wlr.service.d/pikko-trusted.conf \
  /usr/lib/systemd/user/localsearch-3.service.d/pikko-skip.conf \
  /usr/lib/systemd/user/tracker-miner-fs-3.service.d/pikko-skip.conf \
  /usr/lib/systemd/user/evolution-source-registry.service.d/pikko-skip.conf \
  /usr/lib/systemd/user/evolution-calendar-factory.service.d/pikko-skip.conf \
  /usr/lib/systemd/user/evolution-addressbook-factory.service.d/pikko-skip.conf \
  /usr/share/glib-2.0/schemas/org.pikkoos.shell.gschema.xml \
  /usr/share/glib-2.0/schemas/org.pikkoos.privacy.gschema.xml \
  /usr/share/glib-2.0/schemas/org.pikkoos.settings.gschema.xml \
  /etc/fonts/conf.d/52-pikko-rendering.conf \
  /usr/share/xdg-desktop-portal/pikko-portals.conf; do
  [ -f "$f" ] || fail "$f is missing"
done
grep -qx 'UnsetEnvironment=WEBKIT_INSPECTOR_SERVER WEBKIT_INSPECTOR_HTTP_SERVER' \
  /usr/lib/systemd/user/pikko-shell.service || fail "pikko-shell.service keeps WebKit's inspector variables"
# Three shell crashes in 5 minutes: systemd stops restarting it and starts
# the safe desktop, a native GTK card that never links WebKit.
U=/usr/lib/systemd/user/pikko-shell.service
grep -qx 'StartLimitBurst=3' "$U" || fail "pikko-shell.service: StartLimitBurst=3"
grep -qx 'StartLimitIntervalSec=300' "$U" || fail "pikko-shell.service: StartLimitIntervalSec=300"
grep -qx 'RestartMode=direct' "$U" || fail "pikko-shell.service: RestartMode=direct"
grep -qx 'OnFailure=pikko-safe.service' "$U" || fail "pikko-shell.service: OnFailure=pikko-safe.service"
S=/usr/lib/systemd/user/pikko-safe.service
grep -qx 'ExecStart=/usr/libexec/pikko/pikko-safe' "$S" ||
  fail "pikko-safe.service runs /usr/libexec/pikko/pikko-safe"
# The safe desktop restarts itself, but never in a tight loop: at most five
# starts in ten seconds (session-tests/t_safe.sh counts on these numbers).
grep -qx 'StartLimitBurst=5' "$S" || fail "pikko-safe.service: StartLimitBurst=5"
grep -qx 'StartLimitIntervalSec=10' "$S" || fail "pikko-safe.service: StartLimitIntervalSec=10"
out="$(ldd /usr/libexec/pikko/pikko-safe 2>&1)" || fail "ldd pikko-safe: $out"
! grep -q 'not found' <<<"$out" || fail "pikko-safe misses a library: $out"
! grep -q 'libwebkitgtk-6.0' <<<"$out" || fail "pikko-safe links libwebkitgtk-6.0"
grep -q 'libgtk-4' <<<"$out" || fail "pikko-safe does not link GTK 4: $out"
grep -q 'command="/usr/bin/pikko-shellctl focus-ask-bar"' /usr/share/pikko/labwc/rc.xml ||
  fail "rc.xml does not run /usr/bin/pikko-shellctl"

# The login-screen entry. GDM's session key DesktopNames is
# desktop-file-validate's one complaint (as in session-tests/t_units.sh).
E=/usr/share/wayland-sessions/pikko-preview.desktop
out="$(desktop-file-validate "$E" 2>&1 || true)"
out="$(grep -vxF "$E: error: file contains key \"DesktopNames\" in group \"Desktop Entry\", but keys extending the format should start with \"X-\"" <<<"$out" || true)"
[ -z "$out" ] || fail "desktop-file-validate: $out"

glib-compile-schemas --strict --dry-run /usr/share/glib-2.0/schemas || fail "the installed schemas do not compile"
# GLib's own dpkg trigger compiled the schema on install (no script of ours).
keys="$(GSETTINGS_BACKEND=memory gsettings list-keys org.pikkoos.shell 2>&1)" ||
  fail "org.pikkoos.shell is not compiled after install: $keys"
grep -qx pinned-apps <<<"$keys" || fail "org.pikkoos.shell has no pinned-apps key: $keys"
# The choices in Settings. One that isn't installed is greyed out there as
# "Not available yet", and the shell keeps to its own default.
for s in appearance power displays notifications input accessibility; do
  out="$(GSETTINGS_BACKEND=memory gsettings list-keys "org.pikkoos.$s" 2>&1)" ||
    fail "org.pikkoos.$s is not compiled after install: $out"
done

# The installed units, with their drop-ins, against the installed binaries.
RUNTIME="$(mktemp -d)"
chmod 700 "$RUNTIME"
out="$(XDG_RUNTIME_DIR="$RUNTIME" systemd-analyze verify --user \
  pikko-session.target pikko-shell.service pikko-safe.service \
  xdg-desktop-portal-wlr.service 2>&1)" || fail "systemd-analyze verify: $out"
[ -z "$out" ] || fail "systemd-analyze verify is not silent: $out"
grep -qx 'EnvironmentFile=-%t/pikko/trusted.env' \
  /usr/lib/systemd/user/xdg-desktop-portal-wlr.service.d/pikko-trusted.conf || fail "the wlr portal drop-in"
grep -qx 'ExecCondition=/usr/libexec/pikko/pikko-not-in-pikko' \
  /usr/lib/systemd/user/localsearch-3.service.d/pikko-skip.conf || fail "the skip drop-ins"

python3 -c 'import sys, xml.etree.ElementTree as ET; [ET.parse(f) for f in sys.argv[1:]]' \
  /usr/share/pikko/labwc/rc.xml /usr/share/pikko/labwc/menu.xml \
  /etc/fonts/conf.d/52-pikko-rendering.conf || fail "rc.xml, menu.xml or the fontconfig file is not XML"
# Grayscale smoothing (rgba 5 is "none") with slight hinting reaches fontconfig's answer.
# Read all of fc-match's output first: "fc-match | grep -q" under pipefail fails
# at random when grep quits on its match and fc-match is killed by SIGPIPE.
inter="$(fc-match -v Inter)"
grep -q 'rgba: 5' <<<"$inter" || fail "fontconfig: Inter is not drawn grayscale"
grep -q 'hintstyle: 1' <<<"$inter" || fail "fontconfig: Inter is not slight-hinted"

# The lock is pikko-lock's now: no swaylock in the dependencies or in any
# shipped file.
dpkg-deb -f "$DEB" Depends | grep -qw swaylock && fail "pikko-desktop still depends on swaylock"
dpkg-deb -f "$DEB" Depends | grep -qw lxpolkit && fail "pikko-desktop still depends on lxpolkit"
# The shell's --font-script fallbacks name Noto Sans Tamil, Arabic, Hebrew,
# Devanagari and Bengali: all in fonts-noto-core, so the package needs it itself.
dpkg-deb -f "$DEB" Depends | grep -qw fonts-noto-core || fail "pikko-desktop does not depend on fonts-noto-core"
dpkg-deb -c "$DEB" | grep -q pikko-polkit-stopgap.service && fail "the polkit stopgap unit is still shipped"
if dpkg -L pikko-desktop | while read -r f; do [ -f "$f" ] && echo "$f"; done | xargs -r grep -l swaylock; then
  fail "a shipped file still mentions swaylock"
fi

# No test hook in any shipped binary: the shell's ShellTest1 interface and
# its switches (every PIKKO_TEST*, the sysfs root, the clipboard and command
# bar timings), the test page, the session's systemd
# recorder, failure switch and labwc overrides. A pattern, not a list, so a new hook named
# like the others is caught too. (PIKKO_WL_DIR is the session's own.)
HOOKS='PIKKO_(TEST|IDLE_TEST|LOCKINFO_EXE|SESSION_(NO_SYSTEMD|RECORD|LABWC|START|FAIL)|SYSFS_ROOT|CLIP_READ|CMDBAR_KEEP|HIDE_AFTER_S)|ShellTest1|Plutos test page|PIKKO_PW_DUMP|cc_calls'
for b in /usr/bin/pikko-shell /usr/bin/pikko-shellctl /usr/bin/pikko-session /usr/bin/pikko-mem \
  /usr/libexec/pikko/pikko-session-start \
  /usr/libexec/pikko/pikko-safe /usr/libexec/pikko/pikko-not-in-pikko; do
  hits="$(strings "$b" | grep -oE -- "$HOOKS" | sort | uniq -c || true)"
  [ -z "$hits" ] || fail "$b contains test hook strings: $hits"
done
# The pattern itself catches every hook the test builds have (a pattern
# that matched nothing would pass anything).
for s in ShellTest1 PIKKO_TEST_NO_WALLPAPER PIKKO_TESTPAGE_PROBE PIKKO_TEST_AUDIO_BIN \
  PIKKO_CLIP_READ_TIMEOUT_MS PIKKO_CMDBAR_KEEP_S PIKKO_SYSFS_ROOT \
  PIKKO_SESSION_FAIL_IMPORT PIKKO_SESSION_NO_SYSTEMD PIKKO_SESSION_RECORD \
  PIKKO_SESSION_LABWC PIKKO_SESSION_LABWC_CONFIG PIKKO_SESSION_START PIKKO_HIDE_AFTER_S \
  "Plutos test page"; do
  grep -qE -- "$HOOKS" <<<"$s" || fail "the hook pattern misses $s"
done
! grep -qE -- "$HOOKS" <<<"PIKKO_WL_DIR" || fail "the hook pattern takes the session's PIKKO_WL_DIR"
# The UI the shell embedded was built without the test page (build.mjs
# leaves it out unless PIKKO_UI_TESTPAGE=1).
[ -d /ui-dist ] || fail "the package build's UI dist/ is missing"
[ -f /ui-dist/dock/index.html ] || fail "the package build's UI dist/ has no dock"
[ ! -e /ui-dist/testpage ] || fail "the package build's UI dist/ has the test page"

# No maintainer scripts: nothing runs on install, upgrade or removal.
for s in preinst postinst prerm postrm config triggers; do
  [ ! -e "/var/lib/dpkg/info/pikko-desktop.$s" ] || fail "pikko-desktop ships a $s script"
done

pikko-mem >/tmp/mem.txt 2>&1 || fail "pikko-mem: $(cat /tmp/mem.txt)"
grep -q "^Plutos's desktop is using " /tmp/mem.txt || fail "pikko-mem said: $(cat /tmp/mem.txt)"

# A user with a home folder and a "running shell".
useradd -m -s /bin/bash tester
su tester -c 'mkdir -p ~/.config/pikko ~/.local/share/pikko ~/.config/labwc &&
  echo "pinned" >~/.config/pikko/settings && echo "<labwc_config/>" >~/.config/labwc/rc.xml &&
  echo "history" >~/.local/share/pikko/history.json'
home_hash() {
  (cd /home/tester && find . -printf '%p %y %m %s\n' -type f -exec sha256sum {} + | LC_ALL=C sort | sha256sum)
}
BEFORE="$(home_hash)"
SHELL_PID="$(su tester -c '(exec -a pikko-shell sleep 600) >/dev/null 2>&1 & echo $!')"
sleep 0.5
[ "$(tr '\0' ' ' </proc/"$SHELL_PID"/cmdline)" = "pikko-shell 600 " ] || fail "the stand-in shell did not start"

# An upgrade (a reinstall) never restarts a running session.
apt-get install -y -qq --reinstall "$DEB" >/tmp/reinstall.log 2>&1 || {
  cat /tmp/reinstall.log
  fail "reinstall"
}
kill -0 "$SHELL_PID" 2>/dev/null || fail "the reinstall stopped the running shell"
[ "$(home_hash)" = "$BEFORE" ] || fail "the reinstall changed /home/tester"

# Purge: the package's files go, the home folder stays as it was.
FILES="$(dpkg-query -L pikko-desktop | while read -r f; do [ -f "$f" ] && echo "$f"; done)"
apt-get purge -y -qq pikko-desktop >/tmp/purge.log 2>&1 || {
  cat /tmp/purge.log
  fail "purge"
}
[ ! -e /usr/bin/pikko-shell ] || fail "purge left /usr/bin/pikko-shell"
while read -r f; do
  [ ! -e "$f" ] || fail "purge left $f"
done <<<"$FILES"
[ "$(home_hash)" = "$BEFORE" ] || fail "purge changed /home/tester"
kill -0 "$SHELL_PID" 2>/dev/null || fail "the purge stopped the running shell"
kill "$SHELL_PID"

echo "DESKTOP PACKAGE TEST OK"
