#!/usr/bin/env bash
# Boot report note (plan Task 44): the real pikko-snapup binary against a python-dbusmock
# org.freedesktop.Notifications on a private session bus. Needs: dbus-run-session, python3-dbusmock,
# busctl, jq-free text matching.
set -uo pipefail
BIN="${BIN:-/src/os/target/debug/pikko-snapup}"
[ -x "$BIN" ] || { echo "FAIL t_note: $BIN is missing (build pikko-snapup first)"; exit 1; }
command -v dbus-run-session >/dev/null || { echo "FAIL t_note: dbus-run-session missing in the rig"; exit 1; }
if [ "${T_NOTE_INNER:-}" != 1 ]; then
  exec env T_NOTE_INNER=1 BIN="$BIN" dbus-run-session -- bash "$0"
fi

W="$(mktemp -d)"
trap 'kill "${MOCK:-0}" 2>/dev/null; rm -rf "$W"' EXIT
FAILS=0
ok() { echo "$1: ok"; }
bad() { echo "FAIL $1: $2"; FAILS=$((FAILS + 1)); }

python3 -m dbusmock --template notification_daemon >"$W/mock.log" 2>&1 &
MOCK=$!
for _ in $(seq 1 50); do
  busctl --user status org.freedesktop.Notifications >/dev/null 2>&1 && break
  sleep 0.2
done
busctl --user status org.freedesktop.Notifications >/dev/null 2>&1 || { echo "FAIL t_note: mock daemon did not start"; cat "$W/mock.log"; exit 1; }

calls() { busctl --user --json=short call org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.DBus.Mock GetCalls; }
notify_count() { calls | grep -o '"Notify"' | wc -l | tr -d ' '; }
mentions() { calls | grep -cF -- "$1" || true; }
times() { calls | grep -oF -- "$1" | wc -l | tr -d ' '; }

export PIKKO_VAR="$W/var" PIKKO_BOOT_REPORT="$W/run/boot-report.json"
export XDG_STATE_HOME="$W/state"
mkdir -p "$PIKKO_VAR/snapup"
echo 1 >"$PIKKO_VAR/boot-tracked"   # an earlier boot happened: a missing marker is a power cut

boot() { # one boot: the system step then the user step, with a fresh runtime dir
  rm -rf "$W/xdg"; mkdir -p "$W/xdg"
  XDG_RUNTIME_DIR="$W/xdg" "$BIN" boot-report && XDG_RUNTIME_DIR="$W/xdg" "$BIN" boot-note
}
shutdown_clean() { "$BIN" mark-clean-shutdown; }

# unclean_boot_sends_exact_power_words
n0=$(notify_count)
boot || bad unclean "binary failed"
n1=$(notify_count)
[ "$((n1 - n0))" = 1 ] && ok "unclean_boot sends one note" || bad unclean_boot_sends_exact_power_words "notes sent: $((n1 - n0))"
[ "$(mentions 'Your computer lost power. Everything is fine.')" -ge 1 ] && ok unclean_boot_sends_exact_power_words || bad unclean_boot_sends_exact_power_words "exact words not in the note"
# a second login in the same boot does not repeat it
XDG_RUNTIME_DIR="$W/xdg" "$BIN" boot-note
[ "$(notify_count)" = "$n1" ] && ok "same boot, second login: nothing again" || bad once_per_boot "repeated"

# clean_boot_sends_nothing
shutdown_clean
n0=$(notify_count)
boot || bad clean "binary failed"
[ "$(notify_count)" = "$n0" ] && ok clean_boot_sends_nothing || bad clean_boot_sends_nothing "a note was sent"

# marker_removed_after_read
shutdown_clean
[ -e "$PIKKO_VAR/clean-shutdown" ] || bad marker_removed_after_read "shutdown wrote no marker"
boot
[ ! -e "$PIKKO_VAR/clean-shutdown" ] && ok marker_removed_after_read || bad marker_removed_after_read "marker still there"

# did_not_finish_sentence_sent_once
cat >"$PIKKO_VAR/snapup/status.json" <<'JSON'
{"safety":"FullSnapshots","prepared":null,"stale":false,"last_outcome":"DidNotFinish","last_security_update_unix":null,"words":""}
JSON
SENT="Last night's update didn't finish. You're on the previous version. I'll try again tonight."
shutdown_clean; n0=$(notify_count); boot
shutdown_clean; boot
shutdown_clean; boot
[ "$(( $(notify_count) - n0 ))" = 1 ] && ok "did_not_finish: three boots, one note" || bad did_not_finish_sentence_sent_once "notes: $(( $(notify_count) - n0 ))"
[ "$(mentions "$SENT")" -ge 1 ] && ok "did_not_finish sentence is exact" || bad did_not_finish_sentence_sent_once "sentence not found"

# waiting_update_notice_after_three_days_at_most_once_a_day: an update has waited in
# ready_root (no orderly shutdown made it the next start). The hourly user step says so after
# 3 days, once a day, and not once the update is the next start.
R="$W/root"
mkdir -p "$R/boot/grub" "$R/boot/pikko-snapup"
grub-editenv "$R/boot/grub/grubenv" create
grub-editenv "$R/boot/grub/grubenv" set good_root=@
snap() { # id, created
  printf '{"id":"%s","kind":"Update","created_unix":%s,"kernel":"6.8.0-1-generic","dpkg_status_sha":"x","summary":"test"}' "$1" "$2"
}
now=$(date +%s)
young="u$((now - 86400))" old="u$((now - 4 * 86400))"
hourly() { PIKKO_ROOT="$R" XDG_RUNTIME_DIR="$W/xdg" "$BIN" boot-note; }
WAIT="An update is waiting. Restart your computer to install it."
shutdown_clean; boot   # a clean boot with nothing to say
echo "[$(snap "$young" "$((now - 86400))")]" >"$R/boot/pikko-snapup/snaps.json"
grub-editenv "$R/boot/grub/grubenv" set ready_root="$young"
n0=$(notify_count); hourly
[ "$(notify_count)" = "$n0" ] && ok "waiting one day: no notice" || bad waiting_update_notice "a notice after one day"
echo "[$(snap "$old" "$((now - 4 * 86400))")]" >"$R/boot/pikko-snapup/snaps.json"
grub-editenv "$R/boot/grub/grubenv" set ready_root="$old"
n0=$(notify_count); hourly; hourly
[ "$(( $(notify_count) - n0 ))" = 1 ] && ok "waiting four days: one notice in a day" || bad waiting_update_notice "notices: $(( $(notify_count) - n0 ))"
[ "$(mentions "$WAIT")" -ge 1 ] && ok "waiting notice words are exact" || bad waiting_update_notice "words not found"
# a power cut the same day: the boot note says so, without the waiting words again
n0=$(notify_count); w0=$(times "$WAIT")
rm -rf "$W/xdg"; mkdir -p "$W/xdg"
PIKKO_ROOT="$R" XDG_RUNTIME_DIR="$W/xdg" "$BIN" boot-report && hourly
[ "$(( $(notify_count) - n0 ))" = 1 ] && [ "$(times "$WAIT")" = "$w0" ] && ok "power cut the same day: no second notice" || bad waiting_update_notice "repeated within a day"
# a day later it comes again
echo "$((now - 86400))" >"$XDG_STATE_HOME/pikko/update-waiting-note"
n0=$(notify_count); hourly
[ "$(( $(notify_count) - n0 ))" = 1 ] && ok "a day later: the notice again" || bad waiting_update_notice "no notice a day later"
# an orderly shutdown made it the next start: no notice any more
echo "$((now - 86400))" >"$XDG_STATE_HOME/pikko/update-waiting-note"
grub-editenv "$R/boot/grub/grubenv" set next_root="$old" ready_root=
n0=$(notify_count); hourly
[ "$(notify_count)" = "$n0" ] && ok "named for the next start: no notice" || bad waiting_update_notice "a notice for an update about to start"

[ "$FAILS" = 0 ] && echo "T_NOTE OK" || { echo "T_NOTE RED: $FAILS failed"; exit 1; }
