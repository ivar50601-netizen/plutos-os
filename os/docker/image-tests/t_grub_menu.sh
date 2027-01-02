#!/usr/bin/env bash
# Image test, the live boot menu under Secure Boot (QEMU, image files only):
#   os/docker/os-run.sh --privileged --both os/docker/image-tests/t_grub_menu.sh
# Under Secure Boot, signed GRUB refuses every font file that is not built in ("prohibited by
# secure boot policy": shim_lock allows configs, themes and pictures, not fonts), so the live
# menu's theme cannot load there. The menu must then be plain text, readable, with no error
# text and no wait for a key.
# build phase (build role): the live menu written by build-iso.sh --grub-live-cfg for a theme
# folder (os/grub/pikko's theme.txt and pictures, with GRUB's own unicode.pf2 as its font: the
# rig has no Inter), on a small FAT stick laid out like the ISO's EFI side: Ubuntu's signed
# shim and GRUB as EFI/boot/bootx64.efi and grubx64.efi, the ISO's stub grub.cfg,
# /.disk/info, /boot/grub/grub.cfg and the theme. A second stick carries the same menu with
# the theme lines run as they were before (unguarded): the negative control.
# run phase (run role, QEMU TCG, OVMF; the firmware's console is also on the serial port, so
# GRUB's text menu and its errors are in the serial log; a graphical menu is not):
#   menu_is_plain_text_under_secure_boot   Secure Boot (Microsoft's keys): the menu entries and
#                                          the countdown are on the console, no "error"
#   negative_control_sees_the_refusal      Secure Boot, unguarded theme lines: the serial log
#                                          has "prohibited by secure boot policy", so the check
#                                          above can see a refusal
#   theme_loads_without_secure_boot        UEFI without Secure Boot: no error, and the menu is
#                                          not on the text console (the theme's gfxterm has it)
# Screenshots of each menu are left in /work/grub-menu.
set -uo pipefail
PHASE="${1:?phase: build or run (use os-run.sh --both)}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OS="$(cd "$HERE/../.." && pwd)"
W=/work/grub-menu
log() { echo "[t_grub_menu $(date +%H:%M:%S)] $*" >&2; }

# The theme lines as build-iso.sh wrote them before they were guarded (the negative control).
unguarded_cfg() { # THEME OUT
  local th="$1" out="$2" f tf
  tf="$(mktemp)"
  {
    printf 'insmod all_video\ninsmod gfxterm\ninsmod gfxmenu\ninsmod png\nset gfxmode=auto\nset gfxpayload=keep\n'
    for f in "$th"/*.pf2; do echo "loadfont /boot/grub/themes/pikko/$(basename "$f")"; done
    printf 'terminal_output gfxterm\nset theme=/boot/grub/themes/pikko/theme.txt\n'
  } >"$tf"
  awk -v tf="$tf" '/^@THEME@$/ { while ((getline l < tf) > 0) print l; next } { print }' "$OS/image/grub-live.cfg" >"$out"
  rm -f "$tf"
}

make_stick() { # GRUB_CFG THEME OUT
  local cfg="$1" th="$2" img="$3" sh gr
  sh="$(find /usr/lib/shim -maxdepth 1 -name 'shimx64.efi.signed*' | sort | head -n 1)"
  gr=/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed
  [ -s "$sh" ] && [ -s "$gr" ] || { echo "FAIL: the rig has no signed shim or GRUB" >&2; return 1; }
  printf 'search --no-floppy --set=root --file /.disk/info\nset prefix=($root)/boot/grub\nconfigfile $prefix/grub.cfg\n' >"$W/stub.cfg"
  echo "Plutos OS menu test amd64" >"$W/info"
  rm -f "$img"
  truncate -s 32M "$img"
  mkfs.vfat -n PIKKOTEST "$img" >/dev/null
  mmd -i "$img" ::/EFI ::/EFI/boot ::/.disk ::/boot ::/boot/grub ::/boot/grub/themes
  mcopy -i "$img" "$sh" ::/EFI/boot/bootx64.efi
  mcopy -i "$img" "$gr" ::/EFI/boot/grubx64.efi
  mcopy -i "$img" "$W/stub.cfg" ::/EFI/boot/grub.cfg
  mcopy -i "$img" "$W/info" ::/.disk/info
  mcopy -i "$img" "$cfg" ::/boot/grub/grub.cfg
  mcopy -s -i "$img" "$th" ::/boot/grub/themes/pikko
}

if [ "$PHASE" = build ]; then
  [ "${OS_ROLE:-}" = build ] || { echo "FAIL: build phase runs in the build role (os-run.sh --privileged --both)" >&2; exit 1; }
  rm -rf "$W"
  mkdir -p "$W/theme/icons"
  cp "$OS/grub/pikko/theme.txt" "$OS/grub/pikko"/*.png "$W/theme/"
  cp "$OS/grub/pikko/icons"/*.png "$W/theme/icons/"
  cp /usr/share/grub/unicode.pf2 "$W/theme/inter-regular-16.pf2" || { echo "FAIL: no /usr/share/grub/unicode.pf2 in the rig" >&2; exit 1; }
  bash "$OS/image/build-iso.sh" --grub-live-cfg "$W/theme" "$W/grub.cfg" || { echo "FAIL: build-iso.sh --grub-live-cfg" >&2; exit 1; }
  unguarded_cfg "$W/theme" "$W/grub-unguarded.cfg"
  make_stick "$W/grub.cfg" "$W/theme" "$W/menu.img" || exit 1
  make_stick "$W/grub-unguarded.cfg" "$W/theme" "$W/unguarded.img" || exit 1
  log "sticks ready: menu.img (build-iso.sh's menu), unguarded.img (negative control)"
  exit 0
fi

[ "$PHASE" = run ] || { echo "phase is build or run" >&2; exit 2; }
[ "${OS_ROLE:-}" = run ] || { echo "FAIL: run phase runs in the run role" >&2; exit 1; }
[ -s "$W/menu.img" ] && [ -s "$W/unguarded.img" ] || { echo "FAIL: no sticks (the build phase did not leave them)" >&2; exit 1; }

export QEMU_OUT="$W/qemu" QEMU_USB_SNAPSHOT=1
# shellcheck source=os/docker/qemu.sh
. "$OS/docker/qemu.sh"
rm -rf "$QEMU_OUT"
trap 'qemu_stop' EXIT

key() { _qmp "{\"execute\":\"send-key\",\"arguments\":{\"keys\":[{\"type\":\"qcode\",\"data\":\"$1\"}]}}" >/dev/null; }

# boot NAME FIRMWARE STICK: boots to GRUB and leaves the serial log (escape codes taken out)
# in $W/NAME.txt. The menu counts down 5 s, then GRUB would try a kernel the stick does not
# have; "up" on the first entry changes nothing, so once the firmware has handed over, a key
# every 2 s holds the menu still while it is looked at.
boot() {
  local name="$1" fw="$2" img="$3" t0
  qemu_start --name "$name" "$fw" --mem 1024 --usb-disk "$img" || { echo "FAIL: QEMU did not start ($name)"; return 1; }
  t0="$(date +%s)"
  qemu_serial_wait 'BdsDxe: starting' 300 || true
  # GRUB's countdown line (text menu); a graphical menu writes nothing here.
  qemu_serial_wait 'automatically in' 90 || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do key up; sleep 2; done
  qemu_screenshot "$W/$name.png" || true
  qemu_stop
  sed 's/\x1b\[[0-9;?]*[A-Za-z]//g; s/\r//g' "$QEMU_OUT/serial-$name.log" >"$W/$name.txt"
  log "$name: $(($(date +%s) - t0)) s, serial log in $W/$name.txt"
}

fail=0
# What came after the firmware handed over (all of the log if the firmware does not say).
grub_part() { if grep -q 'BdsDxe: starting' "$W/$1.txt"; then sed -n '/BdsDxe: starting/,$p' "$W/$1.txt"; else cat "$W/$1.txt"; fi; }

boot sb --secureboot "$W/menu.img" || exit 1
s="$(grub_part sb)"
if [ -z "$s" ]; then
  echo "FAIL menu_is_plain_text_under_secure_boot: the firmware never started the stick"; fail=1
elif echo "$s" | grep -qi 'error\|prohibited'; then
  echo "FAIL menu_is_plain_text_under_secure_boot: error text: $(echo "$s" | grep -i 'error\|prohibited' | head -n 3 | tr '\n' ' ')"; fail=1
elif ! echo "$s" | grep -q 'Try Plutos OS' || ! echo "$s" | grep -q 'Install Plutos OS'; then
  echo "FAIL menu_is_plain_text_under_secure_boot: the menu entries are not on the console"; fail=1
elif ! echo "$s" | grep -q 'automatically in'; then
  echo "FAIL menu_is_plain_text_under_secure_boot: no countdown (GRUB is waiting for something)"; fail=1
else
  echo "menu_is_plain_text_under_secure_boot: ok"
fi

boot unguarded --secureboot "$W/unguarded.img" || exit 1
if grub_part unguarded | grep -q 'prohibited by secure boot policy'; then
  echo "negative_control_sees_the_refusal: ok ($(grub_part unguarded | grep -c 'prohibited by secure boot policy') refusals)"
else
  echo "FAIL negative_control_sees_the_refusal: the unguarded theme lines gave no refusal on the serial log; the check above may be blind"; fail=1
  grub_part unguarded | tail -n 20
fi

boot uefi --uefi "$W/menu.img" || exit 1
s="$(grub_part uefi)"
if [ -z "$s" ]; then
  echo "FAIL theme_loads_without_secure_boot: the firmware never started the stick"; fail=1
elif echo "$s" | grep -qi 'error'; then
  echo "FAIL theme_loads_without_secure_boot: error text: $(echo "$s" | grep -i 'error' | head -n 3 | tr '\n' ' ')"; fail=1
elif echo "$s" | grep -q 'Try Plutos OS'; then
  echo "FAIL theme_loads_without_secure_boot: the menu is on the text console, so the theme did not load"; fail=1
else
  echo "theme_loads_without_secure_boot: ok"
fi

if [ "$fail" = 0 ]; then echo "GRUB MENU TEST OK"; else
  for n in sb unguarded uefi; do echo "--- $n (serial, from the firmware's hand-over)"; grub_part "$n" | tail -n 25; done
  echo "GRUB MENU TEST RED"
fi
exit "$fail"
