#!/usr/bin/env bash
# Image tests, size and layout (plan Task 17; build role; run.sh sets IMG_*).
#   iso_fits_github_asset_limit, iso_has_task3_layout
# The floor build (real archive set of packages.list + floor-extra.list, real SP6
# debs, stubs for SP1-5) must be under 1,900,000,000 bytes, leaving 100 MB for
# Pikko's own SP1-5 debs; any build must be under 2,000,000,000 (GitHub asset).
# No pipefail: checks pipe into "grep -q", which may close the pipe early (SIGPIPE).
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=os/docker/image-tests/lib.sh
. "$HERE/lib.sh"

FLOOR_LIMIT=1900000000
ASSET_LIMIT=2000000000

iso_path() { echo "$IMG_OUT/pikko-os-$IMG_VERSION-amd64.iso"; }

iso_fits_github_asset_limit() {
  local t=iso_fits_github_asset_limit iso sz k
  iso="$(iso_path)"
  [ -s "$iso" ] || { bad $t "no ISO at $iso"; return; }
  sz="$(stat -c %s "$iso")"
  k="$(sed -n 's/^TRIM_UPTO=//p' "$IMG_OUT/build-info.txt" 2>/dev/null)"
  (cd "$IMG_OUT" && sha256sum -c --status SHA256SUMS) || { bad $t "SHA256SUMS does not match"; return; }
  [ "$sz" -lt "$ASSET_LIMIT" ] || { bad $t "$sz bytes is not under $ASSET_LIMIT (trim steps 1..${k:-?} applied)"; return; }
  [ "$sz" -lt "$FLOOR_LIMIT" ] || { bad $t "floor build is $sz bytes, not under $FLOOR_LIMIT (trim steps 1..${k:-?} applied)"; return; }
  ok $t "$sz bytes with trim steps 1..${k:-0}; $((FLOOR_LIMIT - sz)) under the floor limit"
}

iso_has_task3_layout() {
  local t=iso_has_task3_layout iso l f
  iso="$(iso_path)"
  [ -s "$iso" ] || { bad $t "no ISO"; return; }
  l="$(xorriso -indev "$iso" -find / -type f 2>/dev/null)"
  for f in /casper/vmlinuz /casper/initrd /casper/filesystem.squashfs /casper/filesystem.size /casper/filesystem.manifest /.disk/info /boot/grub/grub.cfg /boot/grub/i386-pc/eltorito.img /EFI/boot/grub.cfg; do
    echo "$l" | grep -qx "'$f'" || { bad $t "missing $f"; return; }
  done
  xorriso -indev "$iso" -report_el_torito plain 2>/dev/null | grep -q 'El Torito boot img' || { bad $t "no El Torito boot images"; return; }
  # UEFI finds a USB stick through the GPT's EFI system partition (Task 3 ISO_LAYOUT).
  # xorriso prints the type GUID in on-disk byte order: C12A7328-F81F-11D2-BA4B-00A0C93EC93B.
  xorriso -indev "$iso" -report_system_area plain 2>/dev/null | grep -Eqi '^GPT type GUID +: +[0-9]+ +28732ac11ff8d211ba4b00a0c93ec93b' ||
    { bad $t "no EFI system partition in the GPT"; return; }
  osirrox -indev "$iso" -extract /.disk/info "$IMG_WORK/disk-info" >/dev/null 2>&1
  grep -q '^Plutos OS' "$IMG_WORK/disk-info" || { bad $t ".disk/info does not name Plutos OS"; return; }
  osirrox -indev "$iso" -extract /boot/grub/grub.cfg "$IMG_WORK/grub.cfg" >/dev/null 2>&1
  grep -q 'boot=casper quiet splash panic=10' "$IMG_WORK/grub.cfg" || { bad $t "grub.cfg lacks Task 3's production command line"; return; }
  ok $t
}

# Casper must look for its medium only where the stick is, never on the computer's own
# disks (a read-only mount of a dirty ext4 or btrfs still writes), and the live system
# must not take swap or a hibernation image from them.
boot_lines_pin_the_live_medium() {
  local t=boot_lines_pin_the_live_medium iso vol n bad_lines
  iso="$(iso_path)"
  [ -s "$iso" ] || { bad $t "no ISO"; return; }
  vol="$(xorriso -indev "$iso" -pvd_info 2>/dev/null | sed -n "s/^Volume Id *: *//p" | tr -d "'" | head -n 1)"
  [ -n "$vol" ] || { bad $t "no volume id"; return; }
  osirrox -indev "$iso" -extract /boot/grub/grub.cfg "$IMG_WORK/grub.cfg" >/dev/null 2>&1
  n="$(grep -c '^[[:space:]]*linux ' "$IMG_WORK/grub.cfg")"
  [ "$n" -ge 1 ] || { bad $t "no boot lines"; return; }
  bad_lines="$(grep '^[[:space:]]*linux ' "$IMG_WORK/grub.cfg" | grep -v -- " live-media=/dev/disk/by-label/$vol " ;
    grep '^[[:space:]]*linux ' "$IMG_WORK/grub.cfg" | grep -v -- ' systemd.swap=0 ' ;
    grep '^[[:space:]]*linux ' "$IMG_WORK/grub.cfg" | grep -v -- ' noresume ')"
  [ -z "$bad_lines" ] || { bad $t "boot lines without live-media=/dev/disk/by-label/$vol, systemd.swap=0 and noresume: $bad_lines"; return; }
  ok $t "$n boot lines, volume $vol"
}

# The boot menu is "Try Plutos OS" (the default), then "Install Plutos OS", which differs only by
# pikko.install=1 (the live session then opens the installer at once).
menu_offers_try_then_install() {
  local t=menu_offers_try_then_install iso titles install
  iso="$(iso_path)"
  [ -s "$iso" ] || { bad $t "no ISO"; return; }
  osirrox -indev "$iso" -extract /boot/grub/grub.cfg "$IMG_WORK/grub.cfg" >/dev/null 2>&1
  titles="$(sed -n 's/^menuentry "\([^"]*\)".*/\1/p' "$IMG_WORK/grub.cfg" | head -n 2 | tr '\n' '|')"
  [ "$titles" = 'Try Plutos OS|Install Plutos OS|' ] || { bad $t "first entries are: $titles"; return; }
  grep -q '^set default=0$' "$IMG_WORK/grub.cfg" || { bad $t "default is not the first entry"; return; }
  # Boot lines only: the menu's comments name the argument too.
  [ "$(grep -c '^[[:space:]]*linux .*pikko.install=1' "$IMG_WORK/grub.cfg")" = 1 ] || { bad $t "pikko.install=1 is not on exactly one boot line"; return; }
  install="$(awk '/^menuentry "Install Plutos OS"/{f=1} f&&/^[[:space:]]*linux /{print; exit}' "$IMG_WORK/grub.cfg")"
  case "$install" in *' boot=casper '*' pikko.install=1 '*) ;; *) bad $t "install entry: $install"; return ;; esac
  grep -qi 'pikko os' <(sed -n 's/^menuentry "\([^"]*\)".*/\1/p' "$IMG_WORK/grub.cfg") && { bad $t "a menu title still says Pikko OS"; return; }
  ok $t
}

iso_fits_github_asset_limit
iso_has_task3_layout
boot_lines_pin_the_live_medium
menu_offers_try_then_install
img_done t_size
