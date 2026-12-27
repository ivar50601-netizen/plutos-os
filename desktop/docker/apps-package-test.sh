#!/usr/bin/env bash
# Installs the pikko, pikko-desktop and pikko-apps .debs into a clean Ubuntu
# 26.04 and checks the packaging promises (plan: Global Constraints,
# Packaging):
# - the binaries, the desktop entries, the default-app list and the Terminal's
#   shell integration are at their fixed paths, and every entry validates;
# - no test hook is built into a shipped binary (test-hooks is never packaged);
# - no maintainer scripts at all, so nothing touches a home folder;
# - the package does not depend on snapd, snap or flatpak;
# - reinstalling (an upgrade) leaves a running pikko-app alone;
# - purge removes the package's own files and leaves /home as it was;
# - lintian finds no errors.
# Run by desktop/docker/apps-package.Dockerfile (as root, debs in /debs).
# Prints APPS PACKAGE TEST OK.
# shellcheck source-path=SCRIPTDIR
set -euo pipefail

fail() {
  echo "FAIL: $*"
  exit 1
}

PIKKO_DEB="$(ls /debs/pikko_*.deb)"
DESKTOP_DEB="$(ls /debs/pikko-desktop_*.deb)"
DEB="$(ls /debs/pikko-apps_*.deb)"

out="$(lintian --fail-on error --tag-display-limit 0 "$DEB" 2>&1)" || {
  echo "$out"
  fail "lintian reports errors"
}
echo "lintian (no errors):"
echo "${out:-  nothing to report}"

apt-get update -qq >/dev/null
apt-get install -y -qq "$PIKKO_DEB" "$DESKTOP_DEB" "$DEB" >/tmp/install.log 2>&1 || {
  cat /tmp/install.log
  fail "install pikko, pikko-desktop and pikko-apps"
}

for f in /usr/bin/pikko-app /usr/bin/pikko-terminal /usr/bin/pikko-drafts; do
  [ -x "$f" ] || fail "$f is missing or not executable"
done
# The apps in their own folders add theirs (APPS_GEN_ENTRIES, from
# desktop/apps/apps.gen.sh, which the Dockerfile copies in beside this script).
# shellcheck source=../apps/apps.gen.sh
. "$(dirname "$0")/apps.gen.sh"
ENTRIES="Browser Calculator Calendar Camera Contacts Editor Files Notes Office Terminal Video Viewer $APPS_GEN_ENTRIES"
for a in $ENTRIES; do
  f="/usr/share/applications/org.pikkoos.$a.desktop"
  [ -f "$f" ] || fail "$f is missing"
  out="$(desktop-file-validate "$f" 2>&1)" || fail "desktop-file-validate $f: $out"
  [ -z "$out" ] || fail "desktop-file-validate $f is not silent: $out"
  # The Apps grid's "Built in" section lists only entries with this key.
  grep -qx 'X-Pikko-Builtin=true' "$f" || fail "$f is not marked X-Pikko-Builtin=true, so the Apps grid hides it"
done
for f in /usr/share/applications/pikko-mimeapps.list /usr/share/pikko/terminal/bashrc \
  /usr/share/pikko/terminal/zdotdir/.zshrc /usr/share/pikko/terminal/zdotdir/.zshenv /usr/share/pikko/terminal/integration.bash \
  /usr/share/pikko/terminal/integration.zsh; do
  [ -f "$f" ] || fail "$f is missing"
done
# Office is the one office app; Docs, Sheets and Slides stay as hidden aliases
# that run it, so shortcuts, pinned dock items, xdg-open and MIME defaults that
# name them keep working.
grep -qx 'Exec=pikko-app office %U' /usr/share/applications/org.pikkoos.Office.desktop ||
  fail "the Office entry's Exec"
grep -qx 'NoDisplay=true' /usr/share/applications/org.pikkoos.Office.desktop &&
  fail "the Office entry is hidden from the Apps grid"
for a in Docs Sheets Slides; do
  f="/usr/share/applications/org.pikkoos.$a.desktop"
  lower="$(tr 'A-Z' 'a-z' <<<"$a")"
  [ -f "$f" ] || fail "$f is missing (the alias of Office)"
  out="$(desktop-file-validate "$f" 2>&1)" || fail "desktop-file-validate $f: $out"
  [ -z "$out" ] || fail "desktop-file-validate $f is not silent: $out"
  grep -qx "Exec=pikko-app $lower %U" "$f" || fail "$f's Exec is not the alias word"
  grep -qx 'NoDisplay=true' "$f" || fail "$f is not hidden, so the Apps grid would show it beside Office"
  grep -qx 'StartupWMClass=org.pikkoos.Office' "$f" || fail "$f's windows are not Office's"
done
for m in x-pikko-doc x-pikko-sheet x-pikko-slides; do
  grep -qx "application/$m=org.pikkoos.Office.desktop" /usr/share/applications/pikko-mimeapps.list ||
    fail "pikko-mimeapps.list: application/$m is not Office's"
done
# The ready-made web apps: each opens one website in Plutos Browser's engine as
# an app of its own, marked so the launcher lists it under "From the web",
# never as built in: Plutos didn't make these websites.
n=0
for f in /usr/share/applications/org.pikkoos.WebApp.*.desktop; do
  [ -f "$f" ] || fail "no ready-made web app is installed"
  out="$(desktop-file-validate "$f" 2>&1)" || fail "desktop-file-validate $f: $out"
  [ -z "$out" ] || fail "desktop-file-validate $f is not silent: $out"
  grep -qx 'X-Pikko-WebApp=true' "$f" || fail "$f is not marked X-Pikko-WebApp=true, so the Apps grid hides it"
  ! grep -q '^X-Pikko-Builtin' "$f" || fail "$f says it is a built-in app"
  grep -Eqx 'Exec=pikko-browser --web-app [a-z-]+' "$f" || fail "$f's Exec"
  grep -Eqx 'Comment=A website run by .+, opened as an app' "$f" || fail "$f doesn't say whose website it is"
  n=$((n + 1))
done
echo "web apps: $n ready-made OK"
# The three document types open in Office, whichever entry names them.
grep -qx 'MimeType=application/x-pikko-doc;application/x-pikko-sheet;application/x-pikko-slides;' \
  /usr/share/applications/org.pikkoos.Office.desktop || fail "the Office entry's MimeType"
# The templates Office's Home offers (OfficeTemplate in app-bridge names them).
for t in letter.pikkodoc cv.pikkodoc invoice.pikkosheet budget.pikkosheet presentation.pikkoslides essay.pikkodoc; do
  [ -s "/usr/share/pikko/templates/$t" ] || fail "the template $t is not installed"
done
# The default handlers (ruling 16).
grep -qx 'inode/directory=org.pikkoos.Files.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list: inode/directory"
# Files shows what is in a zip, and takes its files out.
grep -qx 'application/zip=org.pikkoos.Files.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list: application/zip"
grep -qx 'MimeType=inode/directory;application/zip;' /usr/share/applications/org.pikkoos.Files.desktop ||
  fail "the Files entry's MimeType"
grep -qx 'application/pdf=org.pikkoos.Viewer.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list: application/pdf"
grep -qx 'text/plain=org.pikkoos.Viewer.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list: text/plain"
grep -qx 'text/calendar=org.pikkoos.Calendar.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list: text/calendar"
grep -qx 'MimeType=text/calendar;' /usr/share/applications/org.pikkoos.Calendar.desktop ||
  fail "the Calendar entry's MimeType"
# What the Video player always plays, as the Camera makes it. It is offered for the rest too.
for m in webm ogg; do
  grep -qx "video/$m=org.pikkoos.Video.desktop" /usr/share/applications/pikko-mimeapps.list ||
    fail "pikko-mimeapps.list: video/$m"
done
grep -qx 'text/vcard=org.pikkoos.Contacts.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list: text/vcard"
grep -qx 'MimeType=text/vcard;' /usr/share/applications/org.pikkoos.Contacts.desktop ||
  fail "the Contacts entry's MimeType"
# Every entry runs a program the packages ship.
grep -qx 'Exec=pikko-app calculator' /usr/share/applications/org.pikkoos.Calculator.desktop ||
  fail "the Calculator entry's Exec"
# Every entry's Icon= is a drawing the packages install (no theme name that
# Pikko has no theme for).
for f in /usr/share/applications/org.pikkoos.*.desktop; do
  icon="$(sed -n 's/^Icon=//p' "$f" | head -n 1)"
  [ -n "$icon" ] || fail "$f has no Icon="
  [ -f "/usr/share/icons/hicolor/scalable/apps/$icon.svg" ] || fail "$f: icon $icon is not installed"
done
# The shell's default pins name entries that exist.
for id in org.pikkoos.Files.desktop org.pikkoos.Terminal.desktop org.pikkoos.Notes.desktop \
  org.pikkoos.Office.desktop org.pikkoos.Calculator.desktop; do
  [ -f "/usr/share/applications/$id" ] || fail "the dock's default pin $id is not installed"
done

# The Camera (its own window, not a pikko-app page): the binary, the scan
# helper, the entry that launches it, the GStreamer plugins its pipelines make
# (JPEG snapshots, VP8 + Opus in WebM, v4l2 and pipewire sources, the GTK
# preview sink) and the camera portal. Needs no real camera.
for f in /usr/bin/pikko-camera /usr/libexec/pikko/pikko-scan; do
  [ -x "$f" ] || fail "$f is missing or not executable"
done
grep -qx 'Exec=pikko-camera' /usr/share/applications/org.pikkoos.Camera.desktop ||
  fail "the Camera entry's Exec"
grep -qx 'StartupWMClass=org.pikkoos.Camera' /usr/share/applications/org.pikkoos.Camera.desktop ||
  fail "the Camera entry's StartupWMClass"
dpkg-query -L pikko-apps | grep -qx /usr/bin/pikko-camera || fail "pikko-apps does not own /usr/bin/pikko-camera"
dpkg-query -L pikko-apps | grep -qx /usr/share/applications/org.pikkoos.Camera.desktop ||
  fail "pikko-apps does not own the Camera entry"
deps_camera="$(dpkg-query -W -f='${Depends}\n' pikko-apps)"
for want in gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pipewire gstreamer1.0-gtk4 xdg-desktop-portal; do
  grep -Eq "(^|[ ,])$want([ ,(]|$)" <<<"$deps_camera" || fail "pikko-apps does not depend on $want (Camera): $deps_camera"
done
# gst-inspect (test image only: gstreamer1.0-tools is not a dependency) finds
# every element the Camera's pipelines build, from the Depends alone.
for el in pipewiresrc v4l2src videotestsrc audiotestsrc pulsesrc videoconvert tee queue level \
  audioconvert audioresample vp8enc opusenc webmmux filesink gtk4paintablesink; do
  gst-inspect-1.0 "$el" >/dev/null 2>&1 || fail "GStreamer element $el (Camera) is not installed by pikko-apps' Depends"
done
echo "camera: binary, entry, Depends and GStreamer elements OK"
# A headless smoke test with the same elements the Camera uses: a test picture
# to JPEG, and a test picture and tone to WebM (VP8 + Opus).
gst-launch-1.0 -q videotestsrc num-buffers=3 ! videoconvert ! jpegenc ! filesink location=/tmp/cam.jpg ||
  fail "camera smoke: JPEG"
[ "$(head -c2 /tmp/cam.jpg | xxd -p)" = ffd8 ] || fail "camera smoke: not a JPEG"
gst-launch-1.0 -q -e videotestsrc num-buffers=30 ! videoconvert ! vp8enc deadline=1 ! queue ! mux. \
  audiotestsrc num-buffers=20 ! audioconvert ! audioresample ! opusenc ! queue ! mux. \
  webmmux name=mux ! filesink location=/tmp/cam.webm || fail "camera smoke: WebM (VP8 + Opus)"
[ "$(head -c4 /tmp/cam.webm | xxd -p)" = 1a45dfa3 ] || fail "camera smoke: not a WebM"
echo "camera: JPEG and WebM smoke OK"
for el in playbin3 scaletempo matroskademux oggdemux vp8dec vp9dec theoradec opusdec vorbisdec; do
  gst-inspect-1.0 "$el" >/dev/null 2>&1 || fail "GStreamer element $el (Video player) is not installed by pikko-apps' Depends"
done

# Plutos Browser (Task 45a): the binary, for `pikko-browser --doctor` and the
# ready-made web apps. The pikko-browser package is the Firefox add-on's, so
# pikko-apps owns the binary.
[ -x /usr/bin/pikko-browser ] || fail "/usr/bin/pikko-browser is missing or not executable"
dpkg-query -L pikko-apps | grep -qx /usr/bin/pikko-browser || fail "pikko-apps does not own /usr/bin/pikko-browser"
# Its entry in the app list (Task 45l; validated with the others above): it
# starts the browser, its windows are the browser's, and its icon is ours.
B=/usr/share/applications/org.pikkoos.Browser.desktop
dpkg-query -L pikko-apps | grep -qx "$B" || fail "pikko-apps does not own $B"
grep -qx 'Exec=pikko-browser' "$B" || fail "the Browser entry's Exec"
grep -qx 'StartupWMClass=org.pikkoos.Browser' "$B" || fail "the Browser entry's windows are not the browser's"
grep -qx 'Icon=org.pikkoos.Browser' "$B" || fail "the Browser entry's Icon"
grep -qx 'NoDisplay=true' "$B" && fail "the Browser entry is hidden from the Apps grid"
# Firefox stays the default browser until the 50-site count (Task 45k): the
# entry claims no MIME type, and the default-app list never names it.
! grep -q '^MimeType=' "$B" || fail "the Browser entry claims MIME types before the 50-site count"
! grep -q 'org.pikkoos.Browser.desktop' /usr/share/applications/pikko-mimeapps.list ||
  fail "pikko-mimeapps.list makes Plutos Browser a default before the 50-site count"
# WebKit's page sandbox: bubblewrap and the D-Bus proxy come with the package.
for f in /usr/bin/bwrap /usr/bin/xdg-dbus-proxy; do
  [ -x "$f" ] || fail "$f is missing (the browser's page sandbox)"
done
# Its AppArmor profile: a conffile that gives userns to /usr/bin/pikko-browser
# only (never to bwrap, never to another path), and that AppArmor's own parser
# accepts (-Q: parse and compile without loading).
P=/etc/apparmor.d/pikko-browser
[ -f "$P" ] || fail "$P is missing"
dpkg-query -W -f='${Conffiles}\n' pikko-apps | grep -q " $P " || fail "$P is not a conffile"
grep -qx 'profile pikko-browser /usr/bin/pikko-browser flags=(unconfined) {' "$P" || fail "$P does not attach to /usr/bin/pikko-browser only"
[ "$(grep -cE '^[[:space:]]*profile ' "$P")" = 1 ] || fail "$P has more than one profile"
rules="$(sed -n '/^profile /,/^}/p' "$P" | grep -vE '^[[:space:]]*(#|$)|^profile |^}$')"
[ "$rules" = "$(printf '  userns,\n  include if exists <local/pikko-browser>')" ] || fail "$P grants more than userns: $rules"
! grep -v '^[[:space:]]*#' "$P" | grep -q bwrap || fail "$P names bwrap outside its comments"
apparmor_parser -Q -K "$P" || fail "apparmor_parser does not accept $P"
# Its web process extension (Task 45f): WebKit loads every library in the
# folder into each page's web process, so the folder is root's, no one else
# may write it, and it holds pikko-browser-pages' library alone.
X=/usr/lib/pikko-browser/web-process-extensions
[ -d "$X" ] || fail "$X is missing"
[ "$(stat -c '%U:%G %a' "$X")" = "root:root 755" ] || fail "$X is not root's, or others may write it: $(stat -c '%U:%G %a' "$X")"
[ "$(ls -A "$X")" = libpikko_browser_pages.so ] || fail "$X holds more than the browser's extension: $(ls -A "$X")"
[ "$(stat -c '%U:%G %a' "$X/libpikko_browser_pages.so")" = "root:root 644" ] || fail "the extension is not root's 644"
dpkg-query -L pikko-apps | grep -qx "$X/libpikko_browser_pages.so" || fail "pikko-apps does not own the extension"
nm -D --defined-only "$X/libpikko_browser_pages.so" | grep -qw webkit_web_process_extension_initialize ||
  fail "the extension has no WebKit entry point"
echo "browser: binary and AppArmor profile OK"
# Its tracker list (ADR-0037): EasyPrivacy as published, and the same rules
# in WebKit's form, which the browser reads; root's, and credited in the
# notices with the version that ships.
F=/usr/share/pikko/browser/filters
for f in trackers.json easyprivacy.txt; do
  [ "$(stat -c '%U:%G %a' "$F/$f")" = "root:root 644" ] || fail "$F/$f is missing, or not root's 644"
  dpkg-query -L pikko-apps | grep -qx "$F/$f" || fail "pikko-apps does not own $F/$f"
done
grep -qx '! Title: EasyPrivacy' "$F/easyprivacy.txt" || fail "$F/easyprivacy.txt is not EasyPrivacy"
n="$(python3 -c 'import json, sys
r = json.load(open(sys.argv[1]))
assert all(set(x) == {"trigger", "action"} for x in r)
print(len(r))' "$F/trackers.json")" || fail "$F/trackers.json is not a list of rules"
[ "$n" -gt 40000 ] || fail "$F/trackers.json has only $n rules"
v="$(sed -n 's/^! Version: //p' "$F/easyprivacy.txt")"
grep -q "^EasyPrivacy $v (GPL-3.0-or-later OR CC-BY-SA-3.0+) <https://easylist.to/>" /usr/share/doc/pikko-apps/THIRD-PARTY-NOTICES.txt ||
  fail "the notices do not credit EasyPrivacy $v"
echo "browser: tracker list OK ($n rules, EasyPrivacy $v)"

for b in /usr/bin/pikko-app /usr/bin/pikko-terminal /usr/bin/pikko-drafts /usr/bin/pikko-camera /usr/libexec/pikko/pikko-scan \
  /usr/libexec/pikko/pikko-ringer /usr/libexec/pikko/pikko-reminders /usr/bin/pikko-browser; do
  out="$(ldd "$b" 2>&1)" || fail "ldd $b: $out"
  ! grep -q 'not found' <<<"$out" || fail "$b misses a library: $out"
done

# No test hook in any shipped binary (AppTest1 and TerminalTest1 are the
# test interfaces; the others are switches that only a test build reads,
# PIKKO_PAP_HELPER_EXE among them: a shipped app talks to the installed
# helper only).
HOOKS='AppTest1|TerminalTest1|PIKKO_APP_TEST|PIKKO_TERMINAL_DATA|PIKKO_NOTIFY_AFTER_S|PIKKO_TEST|PIKKO_TEST_APPS_DIR|PIKKO_HIDE_AFTER_S|PIKKO_UI_TESTPAGE|PIKKO_PAP_HELPER_EXE|Plutos test app'
for b in /usr/bin/pikko-app /usr/bin/pikko-terminal /usr/bin/pikko-drafts /usr/libexec/pikko/pikko-ringer /usr/libexec/pikko/pikko-reminders /usr/bin/pikko-browser; do
  n="$(strings "$b" | grep -cE -- "$HOOKS" || true)"
  [ "$n" = 0 ] || fail "$b contains $n test hook strings: $(strings "$b" | grep -oE -- "$HOOKS" | sort -u | tr '\n' ' ')"
done
n="$(strings /usr/bin/pikko-app | grep -c AppTest1 || true)"
[ "$n" = 0 ] || fail "strings /usr/bin/pikko-app | grep -c AppTest1 is $n, not 0"
# The pattern itself catches every hook a test build has.
for b in /usr/bin/pikko-camera /usr/libexec/pikko/pikko-scan; do
  n="$(strings "$b" | grep -cE -- 'PIKKO_CAMERA_TEST_SOURCE|PIKKO_SCAN_BIN' || true)"
  [ "$n" = 0 ] || fail "$b contains camera test hook strings"
done
for s in AppTest1 TerminalTest1 PIKKO_APP_TEST_PAGE PIKKO_TERMINAL_DATA PIKKO_TEST_APPS_DIR PIKKO_HIDE_AFTER_S; do
  grep -qE -- "$HOOKS" <<<"$s" || fail "the hook pattern misses $s"
done
# The shell (pikko-desktop) never reads the hide wait from the environment.
[ "$(strings /usr/bin/pikko-shell | grep -c PIKKO_HIDE_AFTER_S || true)" = 0 ] ||
  fail "pikko-shell reads PIKKO_HIDE_AFTER_S"

# The only maintainer scripts load and unload Plutos Browser's AppArmor
# profile: postinst loads it, prerm unloads it on removal, postrm cleans its
# cache on purge. Nothing else runs on install, upgrade or removal.
for s in preinst config triggers; do
  [ ! -e "/var/lib/dpkg/info/pikko-apps.$s" ] || fail "pikko-apps ships a $s script"
done
I=/var/lib/dpkg/info/pikko-apps
grep -q 'apparmor_parser -r -T -W /etc/apparmor.d/pikko-browser || true' $I.postinst || fail "postinst does not (only) load the browser's profile"
# It loads nothing when the profile is disabled, in a chroot (an image build)
# or without AppArmor (aa-enabled), as dh_apparmor's snippet does.
grep -q '! -e /etc/apparmor.d/disable/pikko-browser' $I.postinst || fail "postinst ignores /etc/apparmor.d/disable/pikko-browser"
grep -q '! ischroot' $I.postinst || fail "postinst would load the profile from a chroot"
grep -q 'aa-enabled --quiet' $I.postinst || fail "postinst does not ask aa-enabled"
grep -q 'apparmor_parser -R /etc/apparmor.d/pikko-browser || true' $I.prerm || fail "prerm does not unload the browser's profile"
grep -q 'rm -f /var/cache/apparmor/\*/pikko-browser /etc/apparmor.d/local/pikko-browser' $I.postrm || fail "postrm does not clean the profile's cache"
for s in postinst prerm postrm; do
  # Every command line is one of the few the scripts need (no systemctl, no /home).
  bad="$(grep -vE '^[[:space:]]*(#|$|set -e$|exit 0$|if |fi$|then$|apparmor_parser |rm -f /var/cache/apparmor/)' "$I.$s" | grep -v '^#!/bin/sh$' || true)"
  [ -z "$bad" ] || fail "pikko-apps.$s does more than the AppArmor profile: $bad"
done
# snapd is never a dependency (it is installed on the first Snap install,
# after asking); flatpak is (the App Store's Flathub source).
deps="$(dpkg-query -W -f='${Depends}\n' pikko-apps)"
! grep -Eq '(^|[ ,|])(snapd|snap)([ ,|(]|$)' <<<"$deps" || fail "pikko-apps depends on snapd: $deps"
for want in pikko-desktop libwebkitgtk-6.0-4 libgtk4-layer-shell0 gvfs-backends udisks2 fonts-inter fonts-sora fonts-ibm-plex fonts-noto-core libvte-2.91-gtk4-0 pipewire-bin tzdata wireplumber bubblewrap xdg-dbus-proxy; do
  grep -q "$want" <<<"$deps" || fail "pikko-apps does not depend on $want: $deps"
done

# The default-app list parses: a [section] header, then key=value lines only.
awk 'NF == 0 || /^#/ { next } /^\[[A-Za-z ]+\]$/ { next } /^[A-Za-z0-9.+\/-]+=[A-Za-z0-9.;_-]+$/ { next } { bad = 1; print "bad line: " $0 } END { exit bad }' \
  /usr/share/applications/pikko-mimeapps.list || fail "pikko-mimeapps.list does not parse"

# The terminal's shell integration is in the package itself, not made later.
for f in bashrc integration.bash integration.zsh zdotdir/.zshrc zdotdir/.zshenv; do
  dpkg-query -L pikko-apps | grep -qx "/usr/share/pikko/terminal/$f" || fail "pikko-apps does not own /usr/share/pikko/terminal/$f"
done

# No snapd and no outside-archive dependency in any relationship field: snapd
# comes only with the first Snap install (founder, 30 Nov). flatpak is from
# Ubuntu's archive and the App store's Flathub source needs it (SP7).
for field in Pre-Depends Depends Recommends Suggests; do
  v="$(dpkg-query -W -f="\${$field}\n" pikko-apps)"
  ! grep -Eq '(^|[ ,|])(snapd|snap)([ ,|(]|$)' <<<"$v" || fail "pikko-apps $field names snapd: $v"
  ! grep -Eq '://' <<<"$v" || fail "pikko-apps $field names an address: $v"
done
# Every package it depends on (other than Pikko's own) comes from Ubuntu's archive.
for d in $(dpkg-query -W -f='${Depends}\n' pikko-apps | tr ',|' '\n\n' | sed 's/(.*//' | tr -d ' ' | grep -v '^$' | sort -u); do
  case "$d" in pikko*) continue ;; esac
  pol="$(apt-cache policy "$d")"
  grep -Eq 'archive\.ubuntu\.com|security\.ubuntu\.com|ports\.ubuntu\.com|/var/lib/dpkg/status' <<<"$pol" || fail "$d does not come from Ubuntu's archive: $pol"
done

# A user with a home folder and a running app.
useradd -m -s /bin/bash tester
su tester -c 'mkdir -p ~/.config/pikko ~/.local/share/pikko ~/.local/state/pikko/apps &&
  echo "{\"history\":[\"6*7\"]}" >~/.local/state/pikko/apps/calculator.json &&
  echo "a note" >~/.local/share/pikko/note.txt'
home_hash() {
  (cd /home/tester && find . -printf '%p %y %m %s\n' -type f -exec sha256sum {} + | LC_ALL=C sort | sha256sum)
}
BEFORE="$(home_hash)"
APP_PID="$(su tester -c '(exec -a pikko-app sleep 600) >/dev/null 2>&1 & echo $!')"
sleep 0.5
[ "$(tr '\0' ' ' </proc/"$APP_PID"/cmdline)" = "pikko-app 600 " ] || fail "the stand-in app did not start"

# An upgrade (a reinstall) never restarts a running app.
apt-get install -y -qq --reinstall "$DEB" >/tmp/reinstall.log 2>&1 || {
  cat /tmp/reinstall.log
  fail "reinstall"
}
kill -0 "$APP_PID" 2>/dev/null || fail "the reinstall stopped the running pikko-app"
[ "$(home_hash)" = "$BEFORE" ] || fail "the reinstall changed /home/tester"

# The unsaved-notes notice (Task 25): a user oneshot, started by the session
# target through a drop-in (no maintainer script, no symlink).
U=/usr/lib/systemd/user
[ -f $U/pikko-drafts.service ] || fail "pikko-drafts.service is missing"
grep -qx 'ExecStart=/usr/bin/pikko-drafts --scan' $U/pikko-drafts.service || fail "pikko-drafts.service ExecStart"
grep -qx 'Wants=pikko-drafts.service' $U/pikko-session.target.d/pikko-drafts.conf || fail "pikko-session.target drop-in"
# (a user manager needs a runtime folder, as in package-test.sh)
RUNTIME="$(mktemp -d)"
chmod 700 "$RUNTIME"
out="$(XDG_RUNTIME_DIR="$RUNTIME" systemd-analyze verify --user $U/pikko-drafts.service 2>&1)" || fail "systemd-analyze verify pikko-drafts.service: $out"

# Calendar's reminders: a small program without GTK that runs all the time.
R=/usr/libexec/pikko/pikko-reminders
! ldd $R | grep -qiE 'gtk|glib|gobject|webkit' || fail "pikko-reminders links GTK or GLib: $(ldd $R)"
grep -qx "ExecStart=$R" $U/pikko-reminders.service || fail "pikko-reminders.service ExecStart"
grep -qx 'Wants=pikko-reminders.service' $U/pikko-session.target.d/pikko-reminders.conf || fail "pikko-reminders' drop-in"
out="$(XDG_RUNTIME_DIR="$RUNTIME" systemd-analyze verify --user $U/pikko-reminders.service 2>&1)" || fail "systemd-analyze verify pikko-reminders.service: $out"

# Alarms and timers: a small program without GTK, started with the session and
# again by the bus when someone calls it.
R=/usr/libexec/pikko/pikko-ringer
! ldd $R | grep -qiE 'gtk|glib|gobject|webkit' || fail "pikko-ringer links GTK or GLib: $(ldd $R)"
[ "$(head -c4 /usr/share/pikko/sounds/chime.wav)" = RIFF ] || fail "the chime is missing"
grep -qx 'Wants=pikko-ringer.service' $U/pikko-session.target.d/pikko-ringer.conf || fail "pikko-ringer's drop-in"
out="$(XDG_RUNTIME_DIR="$RUNTIME" systemd-analyze verify --user $U/pikko-ringer.service 2>&1)" || fail "systemd-analyze verify pikko-ringer.service: $out"
# Into a file, not a pipe, and at most a minute: the ringer the bus starts
# inherits the bus's output, and a pipe it holds open would never end.
rc=0
XDG_DATA_HOME="$(mktemp -d)" timeout -k 5 60 dbus-run-session -- gdbus call --session --dest org.pikkoos.Ringer1 \
  --object-path /org/pikkoos/Ringer1 --method org.pikkoos.Ringer1.Ringing >/tmp/ringer-call.log 2>&1 </dev/null || rc=$?
out="$(cat /tmp/ringer-call.log)"
[ "$rc" = 0 ] || fail "a call doesn't start pikko-ringer (exit $rc): $out"
grep -q '"rings":\[\]' <<<"$out" || fail "pikko-ringer answered: $out"
# What it makes the sound with, what the world clock goes by, and where its cities are from.
grep -qx 'Exec=pikko-app clock' /usr/share/applications/org.pikkoos.Clock.desktop || fail "the Clock entry's Exec"
for f in /usr/bin/pw-play /usr/bin/pw-dump /usr/bin/wpctl /usr/share/zoneinfo/Asia/Kolkata /usr/share/doc/pikko-apps/NOTICE-cities; do
  [ -e "$f" ] || fail "$f is missing (Clock)"
done

# Purge: the package's files go, the home folder stays as it was.
FILES="$(dpkg-query -L pikko-apps | while read -r f; do [ -f "$f" ] && echo "$f"; done)"
apt-get purge -y -qq pikko-apps >/tmp/purge.log 2>&1 || {
  cat /tmp/purge.log
  fail "purge"
}
[ ! -e /usr/bin/pikko-app ] || fail "purge left /usr/bin/pikko-app"
[ ! -e /etc/apparmor.d/pikko-browser ] || fail "purge left the browser's AppArmor profile"
while read -r f; do
  [ ! -e "$f" ] || fail "purge left $f"
done <<<"$FILES"
[ "$(home_hash)" = "$BEFORE" ] || fail "purge changed /home/tester"
kill -0 "$APP_PID" 2>/dev/null || fail "the purge stopped the running pikko-app"
kill "$APP_PID"
# pikko-desktop is still there: removing the apps never takes the shell.
[ -x /usr/bin/pikko-shell ] || fail "purging pikko-apps removed pikko-desktop's shell"

echo "APPS PACKAGE TEST OK"
