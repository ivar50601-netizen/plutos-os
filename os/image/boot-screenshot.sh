#!/usr/bin/env bash
# Boots an ISO as a USB stick under QEMU (TCG, UEFI with Secure Boot, snapshot mode so the
# ISO is never written) with its own default menu entry, and saves screenshots of what the
# screen shows (the greeter, when the image's session is up). Run role only:
#   os/docker/os-run.sh --role run bash os/image/boot-screenshot.sh ISO OUT_DIR
# OUT_DIR gets shot-<seconds>.png every SHOT_EVERY seconds (default 60) up to SHOT_MAX
# (default 900), and greeter.png, a copy of the last one. It never fails the build because a
# screenshot is missing from the first minutes; it fails if there is no screenshot at all.
# OUT_DIR also gets shell-journal.txt: the desktop's journal (pikko-shell and the safe desktop,
# with what systemd says about them, and their core dumps), which a test-only unit (handed in
# by SMBIOS credentials; nothing is added to the image) writes to the serial port every
# JOURNAL_EVERY seconds (default 20). QEMU_SMP (default 2) and QEMU_MEM (MB, default 4096) set
# the machine: QEMU_SMP=1 with TCG is a slow computer.
set -euo pipefail
[ "${OS_ROLE:-}" = run ] || { echo "boot-screenshot: run role only" >&2; exit 1; }
ISO="${1:?usage: boot-screenshot.sh ISO OUT_DIR}"
OUT="${2:?usage: boot-screenshot.sh ISO OUT_DIR}"
[ -s "$ISO" ] || { echo "boot-screenshot: no ISO at $ISO" >&2; exit 1; }
mkdir -p "$OUT"
export QEMU_OUT="$OUT/qemu" QEMU_SMP="${QEMU_SMP:-2}" QEMU_USB_SNAPSHOT=1
# shellcheck source=os/docker/qemu.sh
. "$(cd "$(dirname "$0")/.." && pwd)/docker/qemu.sh"
rm -rf "$QEMU_OUT"
rm -f "$OUT"/shot-*.png "$OUT/greeter.png" "$OUT/shell-journal.txt"
# The journal unit. As root, journalctl --user-unit= would only match root's own units, so the
# fields are named. It reads from a cursor, so each round prints only what is new.
JOURNAL_SCRIPT="c=/run/pikko-boot-journal.cursor
while :; do
  journalctl -b --no-pager -o short-monotonic --cursor-file=\$c \\
    _SYSTEMD_USER_UNIT=pikko-shell.service + USER_UNIT=pikko-shell.service + COREDUMP_USER_UNIT=pikko-shell.service + \\
    _SYSTEMD_USER_UNIT=pikko-safe.service + USER_UNIT=pikko-safe.service + COREDUMP_USER_UNIT=pikko-safe.service \\
    2>&1 | sed 's/^/PIKKO-JOURNAL /' >>/dev/ttyS0
  sleep ${JOURNAL_EVERY:-20}
done"
JOURNAL_UNIT='[Unit]
Description=Plutos boot test: the desktop journal on the serial port (test only, handed in by the QEMU command line)
After=multi-user.target
[Service]
ExecStart=/bin/sh /run/credentials/@system/pikko.test.journal
'
b64() { printf '%s' "$1" | base64 -w0; }
trap 'qemu_stop' EXIT
qemu_start --name shots --secureboot --mem "${QEMU_MEM:-4096}" --usb-disk "$ISO" \
  --smbios "type=11,value=io.systemd.credential.binary:systemd.extra-unit.pikko-boot-journal.service=$(b64 "$JOURNAL_UNIT")" \
  --smbios "type=11,value=io.systemd.credential.binary:systemd.unit-dropin.multi-user.target=$(b64 $'[Unit]\nWants=pikko-boot-journal.service\n')" \
  --smbios "type=11,value=io.systemd.credential.binary:pikko.test.journal=$(b64 "$JOURNAL_SCRIPT")"
t0="$(date +%s)"
every="${SHOT_EVERY:-60}" max="${SHOT_MAX:-900}" n=0
while [ $(($(date +%s) - t0)) -lt "$max" ]; do
  sleep "$every"
  kill -0 "$_QEMU_PID" 2>/dev/null || { echo "boot-screenshot: qemu exited"; break; }
  f="$OUT/shot-$(printf '%05d' $(($(date +%s) - t0))).png"
  if qemu_screenshot "$f"; then n=$((n + 1)); cp "$f" "$OUT/greeter.png"; fi
done
qemu_stop
tr -d '\r' <"$QEMU_OUT/serial-shots.log" | sed -n 's/^PIKKO-JOURNAL //p' >"$OUT/shell-journal.txt"
# A summary of what systemd did to the shell (the journal is the evidence; this never fails).
jc() { grep -c -- "$1" "$OUT/shell-journal.txt" || true; }
echo "boot-screenshot: desktop journal: $(wc -l <"$OUT/shell-journal.txt") lines in $OUT/shell-journal.txt;" \
  "watchdog kills $(jc 'Watchdog timeout'), start timeouts $(jc 'start operation timed out')," \
  "failures $(jc 'Failed with result'), start limit hit $(jc 'Start request repeated too quickly')," \
  "safe desktop started $(grep -c 'Started.*afe desktop' "$OUT/shell-journal.txt" || true)"
[ "$n" -gt 0 ] || { echo "boot-screenshot: no screenshot was taken" >&2; exit 1; }
echo "boot-screenshot: $n screenshots in $OUT"
