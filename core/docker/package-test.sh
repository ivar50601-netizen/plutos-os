#!/bin/sh
# Installs the pikko .deb into a clean Ubuntu and checks what it promises.
set -eu
fail() { echo "FAIL: $*"; exit 1; }
DEB=$(ls /debs/pikko_*.deb | head -1)
apt-get update -qq >/dev/null
apt-get install -y -qq "$DEB" >/tmp/install.log 2>&1 || { cat /tmp/install.log; fail "install"; }

[ -x /usr/bin/agentd ] || fail "agentd missing"
[ -x /usr/bin/pikko ] || fail "pikko missing"
pikko --help >/dev/null || fail "pikko --help"
# Tab completion for the shells pikko completions knows.
for f in usr/share/bash-completion/completions/pikko usr/share/zsh/vendor-completions/_pikko usr/share/fish/vendor_completions.d/pikko.fish; do
    [ -s "/$f" ] || fail "the completion file /$f is missing or empty"
done

# The computer-control helper ships beside agentd, with no service, no socket
# and no file under /home.
[ -x /usr/bin/pikko-input-helper ] || fail "pikko-input-helper missing"
CODE=0
HOUT=$(env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE pikko-input-helper --selftest 2>&1) || CODE=$?
[ "$CODE" = 1 ] || fail "pikko-input-helper --selftest exited $CODE, not 1: $HOUT"
echo "$HOUT" | grep -q "I need the Plutos desktop session" || fail "selftest without a display did not say what it needs: $HOUT"
[ "$(ls /lib/systemd/system /usr/lib/systemd/user | grep -c input-helper)" = 0 ] || fail "the helper shipped a unit or socket"
[ "$(dpkg-deb -c "$DEB" | grep -c -E ' \./home/| home/')" = 0 ] || fail "the deb has a file under /home"
# R25: no test seam in a shipped binary.
for bin in /usr/bin/pikko-input-helper /usr/bin/agentd; do
    for s in fake-guard PIKKO_HELPER_DELAY_BEFORE_COPY_MS PIKKO_HELPER_TEST_INVOKE_IN_NEXT_WAIT_MS fake-vision-dump fake-vision-script PIKKO_CC_IDLE_CLOSE_MS; do
        ! strings -a "$bin" | grep -q -- "$s" || fail "$bin contains the test seam $s"
    done
done
[ "$(systemctl --global is-enabled pikko-agentd.service 2>/dev/null)" = "enabled" ] || fail "user service not enabled"

# The phone link ships off: a unit that is not enabled and does nothing until
# phone control is switched on, and no test seam in its binary.
[ -x /usr/bin/pikko-linkd ] || fail "pikko-linkd missing"
[ -f /usr/lib/systemd/user/pikko-linkd.service ] || fail "the phone link unit is missing"
[ "$(systemctl --global is-enabled pikko-linkd.service 2>/dev/null || true)" != "enabled" ] || fail "the phone link is enabled by default"
grep -q "^ConditionPathExists=%E/pikko/phone-control-on" /usr/lib/systemd/user/pikko-linkd.service || fail "the phone link unit has no switch"
! strings -a /usr/bin/pikko-linkd | grep -q -- "PIKKO_LINK_SECRET_FILE" || fail "pikko-linkd contains the test seam PIKKO_LINK_SECRET_FILE"
LOUT=$(env XDG_CONFIG_HOME=/nonexistent pikko-linkd 2>&1) || fail "pikko-linkd with the switch off did not exit cleanly: $LOUT"
echo "$LOUT" | grep -q "Phone control is off" || fail "pikko-linkd with the switch off did not say so: $LOUT"

useradd -m tester
as_tester() { su tester -c "$1"; }

# Automatic updates: a conffile adds Pikko's origin to unattended-upgrades.
DROPIN=/etc/apt/apt.conf.d/52pikko-auto-updates
[ -f "$DROPIN" ] || fail "auto-updates drop-in missing"
dpkg-query -W -f='${Conffiles}\n' pikko | grep -q "$DROPIN" || fail "the drop-in is not a conffile"
apt-config dump | grep -q 'origin=Pikko' || fail "unattended-upgrades does not include Pikko"
[ -x /usr/bin/unattended-upgrade ] || fail "unattended-upgrades was not installed (Recommends)"
pikko updates status | grep -q "Automatic updates: on" || fail "updates status"
OUT=$(as_tester 'pikko updates off' 2>&1) && fail "a normal user turned updates off"
echo "$OUT" | grep -q "sudo pikko updates off" || fail "no sudo hint: $OUT"
sudo pikko updates off >/dev/null || fail "sudo pikko updates off"
[ ! -e "$DROPIN" ] && [ -f "$DROPIN.disabled" ] || fail "updates off left the drop-in active"
apt-config dump | grep -q 'origin=Pikko' && fail "Pikko still in unattended-upgrades after off"
pikko updates status | grep -q "Automatic updates: off" || fail "status after off"
sudo pikko updates on >/dev/null || fail "sudo pikko updates on"
apt-config dump | grep -q 'origin=Pikko' || fail "updates on did not restore Pikko"
sudo pikko updates off >/dev/null
as_tester 'mkdir -p /tmp/pk && (agentd --socket /tmp/pk/a.sock --fake-system >/tmp/pk/log 2>&1 &) ; sleep 2'
as_tester 'pikko --socket /tmp/pk/a.sock ask "brightness up"' | grep -q "Set brightness" || fail "brightness"
ID=$(as_tester 'pikko --socket /tmp/pk/a.sock ask "free up space"' | grep -o -E "[0-9a-f]{8}-[0-9a-f-]{27}" | head -1)
[ -n "$ID" ] || fail "no approval id"
as_tester "pikko --socket /tmp/pk/a.sock approve $ID" >/dev/null || fail "approve"
PID=$(pgrep -u tester -x agentd)
# The pretend cloud exists in test builds only: the packaged agentd refuses it.
CODE=0
as_tester 'mkdir -p /tmp/pf && agentd --socket /tmp/pf/a.sock --fake-system --fake-cloud' >/tmp/pf.log 2>&1 || CODE=$?
[ "$CODE" = 2 ] || fail "the packaged agentd accepted --fake-cloud (exit $CODE): $(cat /tmp/pf.log)"
grep -q "only available in test builds" /tmp/pf.log || fail "no plain refusal of --fake-cloud: $(cat /tmp/pf.log)"
[ ! -e /tmp/pf/a.sock ] || fail "a refused agentd still opened its socket"

# Upgrade/reinstall while running must not kill the daemon.
apt-get install -y -qq --reinstall "$DEB" >/dev/null 2>&1 || fail "reinstall"
kill -0 "$PID" 2>/dev/null || fail "reinstall killed the running agentd"
[ ! -e "$DROPIN" ] || fail "reinstall turned automatic updates back on"
# An administrator who turned the assistant off for everyone keeps it off.
systemctl --global disable pikko-agentd.service >/dev/null 2>&1 || fail "disable the service"
apt-get install -y -qq --reinstall "$DEB" >/dev/null 2>&1 || fail "second reinstall"
[ "$(systemctl --global is-enabled pikko-agentd.service 2>/dev/null || true)" != "enabled" ] || fail "an upgrade turned the assistant back on"
systemctl --global enable pikko-agentd.service >/dev/null 2>&1 || fail "re-enable the service"

# ...but once idle, it exits cleanly so systemd starts the new version.
# (PID 1 here is this script, which never reaps, so a zombie counts as exited.)
running() { [ "$(ps -o stat= -p "$1" 2>/dev/null | cut -c1)" ] && [ "$(ps -o stat= -p "$1" | cut -c1)" != Z ]; }
i=0
while running "$PID"; do
    i=$((i + 1)); [ "$i" -le 90 ] || fail "agentd did not restart after being replaced"
    sleep 1
done
grep -q "A new version of agentd was installed" /tmp/pk/log || fail "no restart log line"
grep -q "^Restart=always" /usr/lib/systemd/user/pikko-agentd.service || fail "unit does not restart after an update"
grep -q "^SuccessExitStatus=75" /usr/lib/systemd/user/pikko-agentd.service || fail "unit logs the update restart as a failure"

# Purge must leave the user's data untouched.
BEFORE=$(cd /home/tester && find .local/share/pikko .config/pikko -type f 2>/dev/null -exec sha256sum {} + | sort)
apt-get purge -y -qq pikko >/dev/null 2>&1 || fail "purge"
AFTER=$(cd /home/tester && find .local/share/pikko .config/pikko -type f 2>/dev/null -exec sha256sum {} + | sort)
[ "$BEFORE" = "$AFTER" ] || fail "purge changed user data"
[ ! -e /usr/bin/agentd ] && [ ! -e /usr/bin/pikko ] && [ ! -e /usr/bin/pikko-input-helper ] && [ ! -e /usr/bin/pikko-linkd ] || fail "binaries left after purge"
[ ! -e "$DROPIN" ] && [ ! -e "$DROPIN.disabled" ] || fail "purge left the auto-updates drop-in"

# Without brightnessctl and with real tools, the answer is plain words, not a crash.
apt-get install -y -qq "$DEB" >/dev/null 2>&1
[ -f "$DROPIN" ] || fail "a fresh install after purge did not turn updates on"
as_tester 'mkdir -p /tmp/pr && (XDG_RUNTIME_DIR=/tmp/pr agentd --socket /tmp/pr/a.sock >/tmp/pr/log 2>&1 &) ; sleep 2'
OUT=$(as_tester 'pikko --socket /tmp/pr/a.sock ask "brightness up"' 2>&1 || true)
echo "$OUT" | grep -q -i "panicked" && fail "panic: $OUT"
[ -n "$OUT" ] || fail "no message without brightnessctl"
echo "without brightnessctl: $OUT"

echo "PACKAGE TEST OK"
