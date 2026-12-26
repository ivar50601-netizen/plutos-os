#!/usr/bin/env bash
# Image tests, live medium rules (plan Task 19 Part A, static half; build role, run.sh sets IMG_*).
# The booted proof that the computer's disks stay untouched is t_live_untouched.sh.
#   live_files_are_in_install_list     Part A's files exist and pikko-live's install.list ships them
#   udev_rule_is_live_only_and_valid   the rule parses (udevadm verify), acts only on boot=casper,
#                                      hides non-USB disks from udisks, keeps swap from becoming ready
#   hook_keeps_installed_system_as_is  the initramfs hook changes nothing without casper's scripts
#   initrd_runs_no_swapon              the ISO's initrd has no casper-bottom script that calls swapon
#   initrd_never_scans_other_disks     casper.conf in the initrd sets LIVEMEDIA_TIMEOUT past casper's 60 s
#                                      wait, so casper only looks at live-media= (the stick), never at
#                                      the computer's disks
#   initrd_keeps_the_live_user         casper.conf in the initrd sets FLAVOUR, so casper keeps the
#                                      live user and host name pikko although the medium's
#                                      /.disk/info says "Plutos OS" (casper takes its first word)
#   rootfs_has_the_live_files          the built rootfs carries the rule, the hook and the conf
# (Boot lines carrying live-media=, systemd.swap=0 and noresume: t_size.sh.)
#   t_live_medium.sh --files-only      just the first check (runs anywhere, needs no build)
# No pipefail: checks pipe into "grep -q", which may close the pipe early (SIGPIPE).
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
OSDIR="$(cd "$HERE/../.." && pwd)"
# shellcheck source=os/docker/image-tests/lib.sh
. "$HERE/lib.sh"

RULE=live/udev/90-pikko-live-no-automount.rules
CONF=live/pikko-live-no-swap.conf
HOOK=live/initramfs/pikko-live-no-swap
LIST="$OSDIR/packaging/pikko-live/install.list"

live_files_are_in_install_list() {
  local t=live_files_are_in_install_list f want missing=""
  for f in "$RULE:usr/lib/udev/rules.d/90-pikko-live-no-automount.rules:644" \
    "$CONF:usr/share/pikko-live/pikko-live-no-swap.conf:644" \
    "$HOOK:usr/share/initramfs-tools/hooks/pikko-live-no-swap:755"; do
    want="${f%%:*} ${f#*:}"
    want="${want//:/ }"
    [ -f "$OSDIR/${f%%:*}" ] || { missing="$missing ${f%%:*}(file)"; continue; }
    grep -Fqx "$want" "$LIST" || missing="$missing ${f%%:*}(install.list: $want)"
  done
  [ -z "$missing" ] || { bad $t "missing:$missing"; return; }
  ok $t "3 files shipped by pikko-live"
}

iso_path() { echo "$IMG_OUT/pikko-os-$IMG_VERSION-amd64.iso"; }

udev_rule_is_live_only_and_valid() {
  local t=udev_rule_is_live_only_and_valid rule="$OSDIR/$RULE" body
  [ -f "$rule" ] || { bad $t "no $RULE"; return; }
  body="$(sed -e 's/#.*//' "$rule" | awk 'NF')"
  # The first rule that does anything must be the live-only gate: the installed system never
  # hides its own disks.
  echo "$body" | sed -n 1p | grep -q 'IMPORT{cmdline}="boot"' || { bad $t "first rule must import boot= from the kernel command line"; return; }
  echo "$body" | sed -n 2p | grep -q 'ENV{boot}!="casper".*GOTO' || { bad $t "second rule must leave unless boot=casper"; return; }
  echo "$body" | grep -q 'ENV{UDISKS_IGNORE}="1"' || { bad $t "no UDISKS_IGNORE"; return; }
  echo "$body" | grep -q 'ENV{UDISKS_AUTO}="0"' || { bad $t "no UDISKS_AUTO=0"; return; }
  echo "$body" | grep -q 'ID_FS_TYPE}=="swap".*SYSTEMD_READY}="0"' || { bad $t "swap partitions can still become ready"; return; }
  echo "$body" | grep -q 'ID_BUS}=="usb", GOTO' || { bad $t "USB disks (the stick) must stay visible"; return; }
  if command -v udevadm >/dev/null 2>&1; then
    udevadm verify "$rule" >"$IMG_WORK/udev-verify.log" 2>&1 || { bad $t "udevadm verify: $(tail -n 3 "$IMG_WORK/udev-verify.log")"; return; }
  fi
  ok $t "gated on boot=casper"
}

hook_keeps_installed_system_as_is() {
  local t=hook_keeps_installed_system_as_is hook="$OSDIR/$HOOK" d before after
  [ -f "$hook" ] || { bad $t "no $HOOK"; return; }
  d="$(mktemp -d)"
  mkdir -p "$d/etc" "$d/scripts/local-bottom"
  echo 'export FOO=1' >"$d/etc/casper.conf.keep"
  before="$(cd "$d" && find . -type f -exec sha256sum {} + | sort)"
  # An installed system has no casper scripts in its initramfs: nothing must change.
  DESTDIR="$d" PIKKO_LIVE_CONF="$OSDIR/$CONF" sh "$hook" >/dev/null 2>&1
  after="$(cd "$d" && find . -type f -exec sha256sum {} + | sort)"
  rm -rf "$d"
  [ "$before" = "$after" ] || { bad $t "the hook wrote files into an initramfs without casper"; return; }
  # A casper initramfs: 13swap goes, casper.conf gets the medium timeout, the rest stays.
  d="$(mktemp -d)"
  mkdir -p "$d/etc" "$d/scripts/casper-bottom"
  : >"$d/scripts/casper"
  echo 'swapon' >"$d/scripts/casper-bottom/13swap"
  echo 'keep' >"$d/scripts/casper-bottom/14locales"
  echo 'export LIVEMEDIA="x"' >"$d/etc/casper.conf"
  DESTDIR="$d" PIKKO_LIVE_CONF="$OSDIR/$CONF" sh "$hook" >/dev/null 2>&1
  if [ -e "$d/scripts/casper-bottom/13swap" ] || [ ! -e "$d/scripts/casper-bottom/14locales" ] ||
    ! grep -q '^export LIVEMEDIA_TIMEOUT=' "$d/etc/casper.conf" || ! grep -q '^export LIVEMEDIA="x"' "$d/etc/casper.conf"; then
    rm -rf "$d"
    bad $t "on a casper initramfs the hook must remove only 13swap and append the timeout"
    return
  fi
  rm -rf "$d"
  ok $t "no change without casper; removes 13swap and sets the timeout with it"
}

unpack_initrd() { # INITRD DIR
  if ! command -v unmkinitramfs >/dev/null; then
    apt-get -qq update >/dev/null 2>&1
    apt-get -qq install -y --no-install-recommends initramfs-tools-core zstd cpio >/dev/null 2>&1
  fi
  rm -rf "$2"
  mkdir -p "$2"
  unmkinitramfs "$1" "$2" >/dev/null 2>&1 || return 1
  [ -d "$2/main" ] && { cp -a "$2/main/." "$2/"; rm -rf "$2/main"; }
  return 0
}

initrd_checks() {
  local iso d="$IMG_WORK/live-initrd" ord s p offenders="" v
  iso="$(iso_path)"
  [ -s "$iso" ] || { bad initrd_runs_no_swapon "no ISO at $iso"; bad initrd_never_scans_other_disks "no ISO"; bad initrd_keeps_the_live_user "no ISO"; return; }
  osirrox -indev "$iso" -extract /casper/initrd "$IMG_WORK/live-initrd.img" >/dev/null 2>&1 || { bad initrd_runs_no_swapon "cannot read the initrd"; return; }
  unpack_initrd "$IMG_WORK/live-initrd.img" "$d" || { bad initrd_runs_no_swapon "cannot unpack the initrd"; return; }
  rm -f "$IMG_WORK/live-initrd.img"

  ord="$d/scripts/casper-bottom/ORDER"
  if [ ! -f "$ord" ]; then
    bad initrd_runs_no_swapon "no scripts/casper-bottom/ORDER in the initrd"
  else
    for s in $(sed -n 's|^/scripts/casper-bottom/\([^ ]*\) .*|\1|p' "$ord"); do
      p="$d/scripts/casper-bottom/$s"
      [ -f "$p" ] || { offenders="$offenders $s(listed,missing)"; continue; }
      grep -Eq '^[^#]*swapon' "$p" && offenders="$offenders $s"
    done
    for p in "$d"/scripts/casper-bottom/*; do # ORDER is rebuilt from the folder
      [ "$(basename "$p")" = ORDER ] && continue
      if grep -Eq '^[^#]*swapon' "$p"; then
        case " $offenders " in *" $(basename "$p") "*) ;; *) offenders="$offenders $(basename "$p")" ;; esac
      fi
    done
    [ -z "$offenders" ] && ok initrd_runs_no_swapon "$(grep -c '^/scripts' "$ord") scripts in ORDER" ||
      bad initrd_runs_no_swapon "casper-bottom scripts that call swapon:$offenders"
  fi

  if ! grep -q 'LIVEMEDIA_TIMEOUT' "$d/scripts/casper"; then
    bad initrd_never_scans_other_disks "this casper has no LIVEMEDIA_TIMEOUT; check find_livefs again"
  elif ! grep -q '"\$i" -lt 60' "$d/scripts/casper"; then
    bad initrd_never_scans_other_disks "casper's wait loop is no longer 60 tries; check the timeout"
  else
    v="$(sh -c ". '$d/etc/casper.conf' >/dev/null 2>&1; echo \"\${LIVEMEDIA_TIMEOUT:-}\"")"
    if [ -n "$v" ] && [ "$v" -ge 60 ] 2>/dev/null; then ok initrd_never_scans_other_disks "LIVEMEDIA_TIMEOUT=$v"
    else bad initrd_never_scans_other_disks "etc/casper.conf in the initrd sets LIVEMEDIA_TIMEOUT='$v' (need >= 60)"; fi
  fi

  # casper names the live user and the computer after the first word of /.disk/info, unless
  # casper.conf sets FLAVOUR. The medium says "Plutos OS"; the user and host stay pikko.
  if ! grep -q 'if \[ -f /cdrom/.disk/info \] && \[ -z "\$FLAVOUR" \]' "$d/scripts/casper"; then
    bad initrd_keeps_the_live_user "this casper no longer takes the user from /.disk/info as it did; check scripts/casper again"
  else
    v="$(sh -c ". '$d/etc/casper.conf' >/dev/null 2>&1; echo \"\${FLAVOUR:-}|\${USERNAME:-}|\${HOST:-}\"")"
    case "$v" in
      ?*'|pikko|pikko') ok initrd_keeps_the_live_user "FLAVOUR|USERNAME|HOST=$v" ;;
      *) bad initrd_keeps_the_live_user "etc/casper.conf in the initrd gives FLAVOUR|USERNAME|HOST='$v' (want a FLAVOUR, pikko, pikko)" ;;
    esac
  fi
  rm -rf "$d"
}

rootfs_has_the_live_files() {
  local t=rootfs_has_the_live_files f missing=""
  need_root || { bad $t "no rootfs"; return; }
  for f in usr/lib/udev/rules.d/90-pikko-live-no-automount.rules usr/share/pikko-live/pikko-live-no-swap.conf \
    usr/share/initramfs-tools/hooks/pikko-live-no-swap; do
    [ -f "$IMG_ROOT/$f" ] || missing="$missing $f"
  done
  [ -x "$IMG_ROOT/usr/share/initramfs-tools/hooks/pikko-live-no-swap" ] || missing="$missing (hook not executable)"
  # The old preview leftovers must not be in the product image.
  [ ! -e "$IMG_ROOT/etc/udev/rules.d/90-pikko-live-no-automount.rules" ] || missing="$missing (preview rule copy)"
  [ -z "$missing" ] || { bad $t "missing:$missing"; return; }
  ok $t "rule, hook and conf are in the rootfs"
}

live_files_are_in_install_list
if [ "${1:-}" = --files-only ]; then img_done t_live_medium; exit; fi
udev_rule_is_live_only_and_valid
hook_keeps_installed_system_as_is
initrd_checks
rootfs_has_the_live_files
img_done t_live_medium
