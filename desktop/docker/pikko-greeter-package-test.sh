#!/usr/bin/env bash
# Installs the pikko-greeter .deb (with pikko, pikko-desktop and greetd) into a
# clean Ubuntu 26.04 and checks the packaging promises (plan: Global
# Constraints, Packaging; Task 15):
# - the files are at their fixed paths; the unit files verify; greetd.toml
#   loads with tomllib and has the promised keys (greetd has no check mode);
# - the PAM decision rule: if the stock /etc/pam.d/greetd lacks
#   pam_gnome_keyring.so in its auth or session stack, the package diverts it
#   (dpkg-divert --package pikko-greeter --rename, undone on removal) and ships
#   its own with both lines; otherwise the package ships nothing for PAM;
# - installing never changes display-manager.service or its enabled state, and
#   the maintainer scripts never mention display-manager;
# - no file under any home folder changes; no test hook in a binary;
# - lintian has no errors; purge removes the package's files only.
# Run by desktop/docker/package.Dockerfile (as root, debs in /debs). Prints
# GREETER PACKAGE TEST OK.
set -euo pipefail

fail() {
  echo "FAIL: $*"
  exit 1
}

DEB="$(ls /debs/pikko-greeter_*.deb)"
PIKKO_DEB="$(ls /debs/pikko_*.deb)"
DESKTOP_DEB="$(ls /debs/pikko-desktop_*.deb)"

out="$(lintian --fail-on error --tag-display-limit 0 "$DEB" 2>&1)" || {
  echo "$out"
  fail "lintian reports errors"
}
echo "lintian (no errors):"
echo "${out:-  nothing to report}"

apt-get update -qq >/dev/null
# greetd first, as the founder's computer has it: this is the baseline.
apt-get install -y -qq greetd libpam-gnome-keyring >/tmp/greetd.log 2>&1 || {
  cat /tmp/greetd.log
  fail "install greetd"
}
STOCK=/etc/pam.d/greetd
[ -f "$STOCK" ] || fail "greetd ships no $STOCK"
stack_has() { # FILE TYPE: a non-comment line of that stack names pam_gnome_keyring.so
  grep -Ev '^[[:space:]]*#' "$1" | grep -E "^[[:space:]]*-?$2[[:space:]]" | grep -q pam_gnome_keyring.so
}
# `@include` lines pull other stacks in; the rule looks at the file as shipped.
if stack_has "$STOCK" auth && stack_has "$STOCK" session; then
  NEED_DIVERT=no
else
  NEED_DIVERT=yes
fi
echo "stock /etc/pam.d/greetd has keyring in both stacks: $([ "$NEED_DIVERT" = no ] && echo yes || echo no)"
STOCK_HASH="$(sha256sum "$STOCK" | cut -d' ' -f1)"

DM_LINK="$(readlink -f /etc/systemd/system/display-manager.service 2>/dev/null || true)"
DM_ENABLED="$(systemctl is-enabled display-manager.service 2>/dev/null || true)"

# A user with a home folder; nothing may change in it.
useradd -m -s /bin/bash tester
su tester -c 'mkdir -p ~/.config/pikko && echo pinned >~/.config/pikko/settings'
home_hash() {
  (cd /home/tester && find . -printf '%p %y %m %s\n' -type f -exec sha256sum {} + | LC_ALL=C sort | sha256sum)
}
BEFORE="$(home_hash)"

apt-get install -y -qq "$PIKKO_DEB" "$DESKTOP_DEB" "$DEB" >/tmp/install.log 2>&1 || {
  cat /tmp/install.log
  fail "install pikko, pikko-desktop and pikko-greeter"
}

for f in \
  /usr/libexec/pikko/pikko-greeter /usr/libexec/pikko/pikko-lock /usr/libexec/pikko/pikko-greeter-labwc; do
  [ -x "$f" ] || fail "$f is missing or not executable"
done
for f in \
  /usr/share/pikko/greeter/greetd.toml \
  /usr/share/pikko/greeter/labwc/rc.xml /usr/share/pikko/greeter/labwc/menu.xml /usr/share/pikko/greeter/labwc/environment \
  /usr/lib/systemd/system/greetd.service.d/pikko.conf \
  /usr/lib/sysusers.d/pikko-greeter.conf /usr/lib/tmpfiles.d/pikko-greeter.conf \
  /usr/lib/systemd/user/pikko-lock.service /usr/lib/systemd/user/pikko-lock-fallback.service /etc/pam.d/pikko-lock; do
  [ -f "$f" ] || fail "$f is missing"
done

# The greeter user and its folders come from the two data files.
getent passwd pikko-greeter | grep -q ':/var/lib/pikko-greeter:/usr/sbin/nologin$' || fail "the pikko-greeter user"
[ "$(stat -c '%a %U %G' /var/lib/pikko-greeter)" = "750 pikko-greeter pikko-greeter" ] || fail "/var/lib/pikko-greeter mode or owner"
[ "$(stat -c '%a %U %G' /run/pikko-greeter)" = "1777 root root" ] || fail "/run/pikko-greeter mode or owner"
grep -qx 'u pikko-greeter - "Pikko greeter" /var/lib/pikko-greeter /usr/sbin/nologin' /usr/lib/sysusers.d/pikko-greeter.conf || fail "sysusers.conf"
grep -qx 'd /var/lib/pikko-greeter 0750 pikko-greeter pikko-greeter -' /usr/lib/tmpfiles.d/pikko-greeter.conf || fail "tmpfiles.conf (state)"
grep -qx 'd /run/pikko-greeter 1777 root root -' /usr/lib/tmpfiles.d/pikko-greeter.conf || fail "tmpfiles.conf (run)"

# greetd.toml: loads, and has the promised keys.
python3 - <<'PY' || fail "greetd.toml"
import tomllib

with open("/usr/share/pikko/greeter/greetd.toml", "rb") as f:
    c = tomllib.load(f)
assert c["terminal"] == {"vt": 1, "switch": True}, c["terminal"]
d = c["default_session"]
assert d["user"] == "pikko-greeter", d
assert d["command"] == "/usr/libexec/pikko/pikko-greeter-labwc", d
PY
grep -qx 'ExecStart=/usr/sbin/greetd --config /usr/share/pikko/greeter/greetd.toml' \
  /usr/lib/systemd/system/greetd.service.d/pikko.conf || fail "the greetd drop-in ExecStart"
[ "$(grep -c '^ExecStart=$' /usr/lib/systemd/system/greetd.service.d/pikko.conf)" = 1 ] || fail "the drop-in does not clear ExecStart first"
[ "$(md5sum /etc/greetd/config.toml | cut -d' ' -f1)" = "$(dpkg-query -W -f='${Conffiles}\n' greetd | awk '/config.toml/ {print $2}')" ] ||
  fail "greetd's own /etc/greetd/config.toml was touched"

# Labwc's greeter config is XML; the unit files verify.
python3 -c 'import sys, xml.etree.ElementTree as ET; [ET.parse(f) for f in sys.argv[1:]]' \
  /usr/share/pikko/greeter/labwc/rc.xml /usr/share/pikko/greeter/labwc/menu.xml || fail "labwc files are not XML"
grep -qx 'XKB_DEFAULT_OPTIONS=grp:alt_shift_toggle' /usr/share/pikko/greeter/labwc/environment || fail "environment has no alt_shift_toggle"
RUNTIME="$(mktemp -d)"
chmod 700 "$RUNTIME"
out="$(XDG_RUNTIME_DIR="$RUNTIME" systemd-analyze verify --user pikko-lock.service 2>&1)" || fail "verify pikko-lock.service: $out"
[ -z "$out" ] || fail "verify pikko-lock.service is not silent: $out"
out="$(systemd-analyze verify greetd.service 2>&1)" || fail "verify greetd.service with its drop-in: $out"
systemctl cat greetd.service | grep -q -- '--config /usr/share/pikko/greeter/greetd.toml' || fail "systemd does not see the drop-in"

# The PAM decision rule, applied or not as decided.
if [ "$NEED_DIVERT" = yes ]; then
  dpkg-divert --list | grep -q 'pikko-greeter' || fail "the stock PAM file lacks the keyring and the package did not divert it"
  stack_has "$STOCK" auth || fail "the shipped greetd PAM lacks pam_gnome_keyring in auth"
  stack_has "$STOCK" session || fail "the shipped greetd PAM lacks pam_gnome_keyring in session"
  [ -f /etc/pam.d/greetd.distrib ] || fail "the stock file was not moved aside"
else
  ! dpkg-divert --list | grep -q 'pikko-greeter' || fail "the package diverts a PAM file it did not need to"
  [ "$(sha256sum "$STOCK" | cut -d' ' -f1)" = "$STOCK_HASH" ] || fail "the package changed greetd's PAM file"
  dpkg -L pikko-greeter | grep -qx /etc/pam.d/greetd && fail "the package ships /etc/pam.d/greetd without needing it"
  grep -q pam_gnome_keyring.so "$STOCK" || fail "pam_gnome_keyring is not in the stock PAM file"
fi

# The display manager is not touched, and the scripts never mention it.
for s in preinst postinst prerm postrm; do
  f="/var/lib/dpkg/info/pikko-greeter.$s"
  [ ! -e "$f" ] || ! grep -q 'display-manager' "$f" || fail "$f mentions display-manager"
done
[ "$(readlink -f /etc/systemd/system/display-manager.service 2>/dev/null || true)" = "$DM_LINK" ] || fail "the display-manager.service link changed"
[ "$(systemctl is-enabled display-manager.service 2>/dev/null || true)" = "$DM_ENABLED" ] || fail "display-manager.service's enabled state changed"
dpkg-deb -f "$DEB" Depends | grep -qw fonts-noto-core || fail "pikko-greeter does not depend on fonts-noto-core (the sign-in screen's script fallbacks)"
dpkg-deb -f "$DEB" Provides | grep -q x-display-manager && fail "the package provides x-display-manager"
dpkg -L pikko-greeter | grep -q 'display-manager' && fail "the package ships a display-manager file"
echo "display-manager.service before: link=${DM_LINK:-none} enabled=${DM_ENABLED:-none} (greetd's own postinst may enable greetd)"
[ "$(home_hash)" = "$BEFORE" ] || fail "the install changed /home/tester"

# No test hook in a shipped binary.
for b in /usr/libexec/pikko/pikko-greeter /usr/libexec/pikko/pikko-lock; do
  for s in GreeterTest1 LockTest1 PIKKO_GREETER_RUN_DIR PIKKO_GREETER_ORCA PIKKO_LOCK_PAM_SERVICE; do
    n="$(strings "$b" | grep -c -- "$s" || true)"
    [ "$n" = 0 ] || fail "$b contains the test hook string $s ($n times)"
  done
done

# Purge: the package's files and its data folder go; the PAM divert is undone; the home folder
# stays.
FILES="$(dpkg-query -L pikko-greeter | while read -r f; do [ -f "$f" ] && echo "$f"; done)"
apt-get purge -y -qq pikko-greeter >/tmp/purge.log 2>&1 || {
  cat /tmp/purge.log
  fail "purge"
}
while read -r f; do
  [ ! -e "$f" ] || fail "purge left $f"
done <<<"$FILES"
[ ! -e /var/lib/pikko-greeter ] || fail "purge left /var/lib/pikko-greeter"
! dpkg-divert --list | grep -q 'pikko-greeter' || fail "purge left the PAM divert"
[ "$(sha256sum "$STOCK" | cut -d' ' -f1)" = "$STOCK_HASH" ] || fail "after purge greetd's PAM file is not the stock one"
[ -f /etc/greetd/config.toml ] || fail "purge removed greetd's own config"
dpkg -s greetd >/dev/null || fail "purge removed greetd"
[ "$(home_hash)" = "$BEFORE" ] || fail "purge changed /home/tester"

echo "GREETER PACKAGE TEST OK"
