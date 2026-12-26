#!/usr/bin/env bash
# Builds the Pikko OS live ISO (plan Task 17). Build role only, --privileged:
#   os/docker/os-run.sh --privileged os/image/build-iso.sh (--stub-pikko | --local-debs DIR) \
#       --out DIR --version V [--trim-upto K]
# writes DIR/pikko-os-V-amd64.iso, DIR/SHA256SUMS and DIR/build-info.txt.
# Order: (1) Task 3's recipe makes an amd64 rootfs (mmdebstrap minbase + ubuntu-minimal);
# (2) the packages come from a flat local file repository (apt-ftparchive) used as
# "deb [trusted=yes] file:///localdebs ./" only during the build and removed before
# squashing; (3) pikko-image-steps apply --root <rootfs> (Task 9); (4) trim steps 1..K
# (trim-steps.list); (5) squashfs and xorriso (Task 3's ISO_LAYOUT).
#   --stub-pikko      Task 1's stubs for the SP1-5 debs plus the real SP6 debs from
#                     build-debs.sh; installs packages.list + floor-extra.list (the floor build)
#   --local-debs DIR  a flat directory of the real amd64 debs (the release's deb-amd64
#                     artifact); installs packages.list. The apt site is never used here.
# Test and helper modes (no ISO):
#   --prepare-rig                     container-only rig fixes (bash as /bin/sh, tar shim)
#   --trim-plan K                     prints the names of trim steps 1..K
#   --trim-apply-step NAME ROOT       applies one trim step to ROOT
#   --trim-report ROOT                measures each trim step on ROOT, read-only
#   --grub-live-cfg THEME OUT         writes the live menu (grub.cfg) for a theme folder, or "" for
#                                     none (os/docker/image-tests/t_grub_menu.sh boots it)
# Extra build options: --sp6-debs DIR, --stub-debs DIR (use these instead of building),
# --keep-rootfs PATH, --keep-squashfs PATH (keep them for the image tests).
# TEMPORARY, until the sign-in track's greeter (SP3 M2) and Task 19 Part B land:
#   --preview  (with --local-debs) the live preview from milestone 1's real packages:
#              preview/preview-extra.list instead of pikko-os, greetd's initial_session
#              signs the live user into the Pikko session, the computer's own disks are
#              never mounted or used for swap, and an ISO over the asset limit is a
#              warning, not a failure (see os/image/preview/README).
# Image files only; never a real disk.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OS="$(cd "$HERE/.." && pwd)"
SUITE="${PIKKO_SUITE:-resolute}"
MIRROR="${PIKKO_MIRROR:-http://archive.ubuntu.com/ubuntu}"
SECURITY_MIRROR="${PIKKO_SECURITY_MIRROR:-http://security.ubuntu.com/ubuntu}"
CMDLINE="boot=casper quiet splash panic=10" # Task 3 CMDLINE (production)
VOLID=PIKKO_OS # the ISO's volume id; casper finds its medium by this label only
LIVE_GUARDS="live-media=/dev/disk/by-label/$VOLID systemd.swap=0 noresume"
IMAGE_MIRROR=http://archive.ubuntu.com/ubuntu # what the image's own apt sources say
IMAGE_SECURITY_MIRROR=http://security.ubuntu.com/ubuntu
RECIPE_BASE="ubuntu-minimal,ca-certificates" # Task 3 BUILD_TOOL recipe base
SQUASH_DEFAULT=() # mksquashfs defaults (gzip, 128K) until trim step 1
SQUASH_TUNED=(-comp xz -b 1M) # Task 3 SQUASHFS_COMP
ASSET_LIMIT=2000000000
BUILD="${PIKKO_IMAGE_BUILD_DIR:-/src/os/target/image-build}" # per-role docker volume
log() { echo "[build-iso $(date +%H:%M:%S)] $*" >&2; }
die() { echo "build-iso: $*" >&2; exit 1; }

# ---- rig ----------------------------------------------------------------------------
# mmdebstrap hands apt a "cat >&16" hook; dash rejects fd 16, so /bin/sh is bash inside
# this throwaway container. Under amd64 emulation on an Apple-silicon host GNU tar
# cannot create nested directories; then mmdebstrap's one extract call goes through a
# python tarfile shim (Task 3 RESULT.md, os/spikes/a-casper/build.sh). Native amd64
# hosts never install the shim.
rig_prepare() {
  [ "$(readlink -f /bin/sh)" = /usr/bin/bash ] || ln -sf /usr/bin/bash /bin/sh
  local d rc=0
  d="$(mktemp -d)"
  { mkdir -p "$d/x/y" && tar -cf "$d/x.tar" -C "$d" x && mkdir "$d/z" && tar -C "$d/z" -xf "$d/x.tar"; } 2>/dev/null || rc=$?
  rm -rf "$d"
  [ "$rc" = 0 ] && return 0
  [ -x /usr/local/bin/tar ] && return 0
  cat >/usr/local/bin/tar <<'PY'
#!/usr/bin/python3
import os, sys, tarfile
a = sys.argv[1:]
if len(a) == 6 and a[0] == "-C" and a[2:] == ["--keep-directory-symlink", "--extract", "--file", "-"]:
    root = a[1]
    with tarfile.open(fileobj=sys.stdin.buffer, mode="r|") as tf:
        for m in tf:
            p = os.path.join(root, m.name)
            if m.isdir() and os.path.islink(p) and os.path.isdir(p):
                continue  # --keep-directory-symlink
            tf.extract(m, root, numeric_owner=True, filter="fully_trusted")
    sys.exit(0)
os.execv("/usr/bin/tar", ["tar"] + a)
PY
  chmod 755 /usr/local/bin/tar
  log "tar shim installed (amd64 emulation)"
}

# ---- trim steps ------------------------------------------------------------------------
TRIM_LIST="$HERE/trim-steps.list"
trim_names() { sed 's/#.*//' "$TRIM_LIST" | awk 'NF { print $2 }'; }
trim_task3() { sed 's/#.*//' "$TRIM_LIST" | awk -v n="$1" 'NF && $2 == n { print $3 }'; }
trim_plan() { # K
  local k="$1" max
  max="$(trim_names | wc -l)"
  case "$k" in '' | *[!0-9]*) die "trim step count must be 0..$max" ;; esac
  [ "$k" -le "$max" ] || die "there are only $max trim steps (asked for $k)"
  [ "$k" = 0 ] || trim_names | head -n "$k"
}

DPKG_TRIM_CFG=etc/dpkg/dpkg.cfg.d/90-pikko-trim
trim_apply_step() { # NAME ROOT
  local name="$1" r="$2"
  case "$name" in
    squashfs-tuning) : ;; # changes the mksquashfs options only
    exclude-docs-man-locales)
      mkdir -p "$r/etc/dpkg/dpkg.cfg.d"
      cat >"$r/$DPKG_TRIM_CFG" <<'EOF'
# Pikko OS image trim step 2 (os/image/trim-steps.list): no docs, man or info pages,
# and only English locales until the installer's language list exists. Copyright
# files stay.
path-exclude=/usr/share/doc/*
path-include=/usr/share/doc/*/copyright
path-exclude=/usr/share/man/*
path-exclude=/usr/share/info/*
path-exclude=/usr/share/locale/*
path-include=/usr/share/locale/en*
path-include=/usr/share/locale/locale.alias
EOF
      [ -d "$r/usr/share/doc" ] && find "$r/usr/share/doc" -mindepth 1 \( -type f -o -type l \) ! -name copyright -delete
      [ -d "$r/usr/share/man" ] && find "$r/usr/share/man" -mindepth 1 \( -type f -o -type l \) -delete
      [ -d "$r/usr/share/info" ] && find "$r/usr/share/info" -mindepth 1 \( -type f -o -type l \) -delete
      if [ -d "$r/usr/share/locale" ]; then
        find "$r/usr/share/locale" -mindepth 1 -maxdepth 1 ! -name 'en*' ! -name locale.alias -exec rm -rf {} +
      fi
      ;;
    kernel-generic-not-hwe)
      # Task 3 chose linux-generic; this step only makes sure no HWE kernel got in.
      local hwe
      hwe="$(chroot "$r" dpkg-query -W -f '${Package} ${Status}\n' 'linux-*hwe*' 2>/dev/null || true)"
      if echo "$hwe" | grep -q 'install ok installed'; then
        die "an HWE kernel is installed; packages.list must name linux-generic (trim step 3)"
      fi
      ;;
    drop-fwupd)
      in_chroot "$r" apt-get -y -qq purge --autoremove fwupd >&2
      ;;
    *) die "unknown trim step: $name" ;;
  esac
}

trim_report() { # ROOT (read-only)
  local r="$1" k=0 name here note
  for name in $(trim_names); do
    k=$((k + 1))
    case "$name" in
      squashfs-tuning)
        here=0
        note="compressor only: measured when squashing, see SQUASHFS_BYTES in build-info.txt"
        ;;
      exclude-docs-man-locales)
        here="$( { find "$r/usr/share/doc" \( -type f -o -type l \) ! -name copyright -printf '%s\n' 2>/dev/null
          find "$r/usr/share/man" "$r/usr/share/info" \( -type f -o -type l \) -printf '%s\n' 2>/dev/null
          find "$r/usr/share/locale" -mindepth 1 -maxdepth 1 ! -name 'en*' ! -name locale.alias -exec find {} \( -type f -o -type l \) -printf '%s\n' \; 2>/dev/null
        } | awk '{ s += $1 } END { print s + 0 }')"
        note="bytes before compression"
        ;;
      kernel-generic-not-hwe)
        here=0
        note="linux-generic already ($(chroot "$r" dpkg-query -W -f '${Package} ' 'linux-image-[0-9]*' 2>/dev/null))"
        ;;
      drop-fwupd)
        here="$(chroot "$r" apt-get -s -o Debug::NoLocking=1 purge --autoremove fwupd 2>/dev/null | awk '/^Purg / { print $2 }' |
          xargs -r chroot "$r" dpkg-query -W -f '${Installed-Size}\n' 2>/dev/null | awk '{ s += $1 * 1024 } END { print s + 0 }')"
        note="bytes before compression, fwupd and what only it needed"
        ;;
    esac
    echo "TRIM $k $name task3_saved=$(trim_task3 "$name") here=$here ($note)"
  done
}

# ---- chroot helpers --------------------------------------------------------------------
mount_chroot() {
  local r="$1"
  mount -t proc proc "$r/proc"
  mount -t sysfs sysfs "$r/sys"
  mount --rbind /dev "$r/dev"
  mount --make-rslave "$r/dev" 2>/dev/null || true
}
umount_chroot() {
  local r="$1"
  umount -R "$r/dev" 2>/dev/null || umount -l "$r/dev" 2>/dev/null || true
  umount "$r/sys" 2>/dev/null || umount -l "$r/sys" 2>/dev/null || true
  umount "$r/proc" 2>/dev/null || umount -l "$r/proc" 2>/dev/null || true
}
in_chroot() { # ROOT cmd...
  local r="$1" rc=0
  shift
  mount_chroot "$r"
  chroot "$r" "$@" || rc=$?
  umount_chroot "$r"
  return "$rc"
}
# Never squash a tree with /proc, /sys or /dev mounted in it (Task 3, problem 1).
assert_unmounted() {
  local r m
  r="$(readlink -f "$1")"
  m="$(awk -v r="$r/" 'index($2 "/", r) == 1 { print $2 }' /proc/self/mounts)"
  [ -z "$m" ] || die "still mounted inside the rootfs: $m"
}

list_names() { sed -e 's/#.*//' "$@" | awk 'NF { print $1 }'; }

# ---- build ---------------------------------------------------------------------------
MODE=""
DEBS_DIR=""
OUT_DIR=""
VERSION=""
TRIM_UPTO=0
SP6_DEBS=""
STUB_DEBS=""
KEEP_ROOTFS=""
KEEP_SQUASHFS=""
PREVIEW=0 # TEMPORARY (live preview)

usage() {
  echo "usage: build-iso.sh (--stub-pikko | --local-debs DIR) --out DIR --version V [--trim-upto K]" >&2
  exit 2
}

stage_rootfs() {
  local r="$1"
  rm -rf "$r"
  mkdir -p "$(dirname "$r")"
  log "rootfs: mmdebstrap $SUITE (Task 3 recipe)"
  mmdebstrap --mode=root --variant=minbase --arch=amd64 --components=main,universe \
    --include="$RECIPE_BASE" "$SUITE" "$r" "$MIRROR" >&2
  # During the build: the build's mirrors (PIKKO_MIRROR may point at a nearby one).
  rm -f "$r/etc/apt/sources.list"
  ubuntu_sources "$MIRROR" "$SECURITY_MIRROR" >"$r/etc/apt/sources.list.d/ubuntu.sources"
}

# deb822 sources: release, updates, backports and security.
ubuntu_sources() { # MIRROR SECURITY_MIRROR
  cat <<EOF
Types: deb
URIs: $1
Suites: $SUITE $SUITE-updates $SUITE-backports
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: $2
Suites: $SUITE-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
EOF
}

stage_packages() { # ROOT DEBDIR NAMES...
  local r="$1" debs="$2"
  shift 2
  local repo="$r/localdebs"
  log "packages: local file repository with $(ls "$debs"/*.deb | wc -l) debs"
  rm -rf "$repo"
  mkdir -p "$repo"
  cp "$debs"/*.deb "$repo/"
  (cd "$repo" && apt-ftparchive packages . >Packages)
  # Only during the build; removed before squashing (no_trusted_yes_in_final_rootfs).
  echo 'deb [trusted=yes] file:///localdebs ./' >"$r/etc/apt/sources.list.d/pikko-localdebs.list"
  # Mozilla's source, key and pin, exactly as pikko-os-image ships them (it takes
  # these paths over when it is installed).
  install -m 644 "$HERE/apt/mozilla.sources" "$r/etc/apt/sources.list.d/mozilla.sources"
  install -D -m 644 "$HERE/apt/packages.mozilla.org.asc" "$r/usr/share/keyrings/packages.mozilla.org.asc"
  install -m 644 "$HERE/apt/pikko-firefox-from-mozilla.pref" "$r/etc/apt/preferences.d/pikko-firefox-from-mozilla"
  # No services start inside the chroot; one initramfs at the end instead of one per package.
  printf '#!/bin/sh\nexit 101\n' >"$r/usr/sbin/policy-rc.d"
  chmod 755 "$r/usr/sbin/policy-rc.d"
  mkdir -p "$r/etc/initramfs-tools"
  [ -f "$r/etc/initramfs-tools/update-initramfs.conf" ] && cp "$r/etc/initramfs-tools/update-initramfs.conf" "$BUILD/update-initramfs.conf.orig"
  echo 'update_initramfs=no' >"$r/etc/initramfs-tools/update-initramfs.conf"
  cp /etc/resolv.conf "$BUILD/resolv.conf"
  rm -f "$r/etc/resolv.conf"
  cp "$BUILD/resolv.conf" "$r/etc/resolv.conf"
  mount_chroot "$r"
  local rc=0
  {
    chroot "$r" apt-get -qq update &&
      DEBIAN_FRONTEND=noninteractive chroot "$r" apt-get -y -q --no-install-recommends \
        -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold install "$@"
  } >"$BUILD/apt-install.log" 2>&1 || rc=$?
  umount_chroot "$r"
  if [ "$rc" != 0 ]; then
    tail -n 40 "$BUILD/apt-install.log" >&2
    die "installing the package set failed (log: $BUILD/apt-install.log)"
  fi
  log "packages: $(chroot "$r" dpkg-query -W | wc -l) installed"
}

stage_image_steps() {
  local r="$1" bin="$OS/target/release/pikko-image-steps"
  if [ ! -x "$bin" ]; then
    log "building pikko-image-steps"
    (cd "$OS" && cargo build --release --locked -p pikko-os-core --bin pikko-image-steps) >&2
  fi
  log "pikko-image-steps apply --root (Task 9 image profile)"
  # The initramfs and the menu are made below (the ISO has its own grub.cfg).
  PIKKO_BOOT_THEME_NO_REGEN=1 "$bin" apply --root "$r" >&2
  umount_chroot "$r"
  # The image profile's journal has nothing to undo on an image (Task 9 concern).
  rm -f "$r/var/lib/pikko/conversion.json"
}

stage_finish() {
  local r="$1"
  log "finishing the rootfs"
  rm -rf "$r/localdebs" "$r/etc/apt/sources.list.d/pikko-localdebs.list"
  if [ -f "$BUILD/update-initramfs.conf.orig" ]; then
    cp "$BUILD/update-initramfs.conf.orig" "$r/etc/initramfs-tools/update-initramfs.conf"
  else
    rm -f "$r/etc/initramfs-tools/update-initramfs.conf"
  fi
  rm -f "$r/usr/sbin/policy-rc.d"
  in_chroot "$r" update-initramfs -c -k all >"$BUILD/initramfs.log" 2>&1 ||
    in_chroot "$r" update-initramfs -u -k all >>"$BUILD/initramfs.log" 2>&1 ||
    { tail -n 20 "$BUILD/initramfs.log" >&2; die "update-initramfs failed"; }
  chroot "$r" apt-get -qq clean
  # The image's own sources are Ubuntu's, never the build's mirror.
  ubuntu_sources "$IMAGE_MIRROR" "$IMAGE_SECURITY_MIRROR" >"$r/etc/apt/sources.list.d/ubuntu.sources"
  rm -rf "$r"/var/lib/apt/lists/* "$r"/var/cache/apt/*.bin "$r"/var/log/apt/* "$r"/var/log/dpkg.log
  rm -f "$r/etc/resolv.conf"
  ln -s ../run/systemd/resolve/stub-resolv.conf "$r/etc/resolv.conf"
  # Ubuntu's network-manager manages only Wi-Fi and modems by default
  # (/usr/lib/NetworkManager/conf.d/10-globally-managed-devices.conf); Ubuntu Desktop hands every
  # device to it through netplan, as here. Without this a cable does nothing ("unmanaged").
  install -d -m 0755 "$r/etc/netplan"
  printf 'network:\n  version: 2\n  renderer: NetworkManager\n' >"$r/etc/netplan/01-network-manager-all.yaml"
  chmod 0600 "$r/etc/netplan/01-network-manager-all.yaml"
  : >"$r/etc/machine-id"
  : >"$r/etc/fstab"
  rm -f "$r/var/lib/dbus/machine-id"
  assert_unmounted "$r"
}

# The kernel stays in the squashfs (the installer copies the squashfs, never /casper, so the
# installed system needs /boot/vmlinuz-VER and the /boot/vmlinuz symlink from here). Only the
# versioned initrd images are left out: they are the live one, and the installer builds the
# installed system's own (update-initramfs -c); the /boot/initrd.img symlink stays and points at
# it once it exists.
stage_squash() { # ROOT SQUASHFS
  local r="$1" sq="$2" opts=("${SQUASH_DEFAULT[@]}")
  if [ "$TRIM_UPTO" -ge 1 ]; then opts=("${SQUASH_TUNED[@]}"); fi
  assert_unmounted "$r"
  log "squashfs ${opts[*]:-(defaults)}"
  rm -f "$sq"
  mksquashfs "$r" "$sq" -noappend -quiet -no-progress ${opts[@]+"${opts[@]}"} -e 'boot/initrd.img-*' >&2
}

# The live menu: grub-live.cfg with Task 3's command line, the live guards and, for THEME (a
# theme folder with theme.txt and its .pf2 fonts, copied to /boot/grub/themes/pikko on the
# medium; "" for none), the lines that load it. Under Secure Boot, signed GRUB refuses every
# font file that is not built in ("prohibited by secure boot policy": shim_lock allows
# configs, themes and pictures, not fonts) and sets shim_lock=y (lockdown=y too): the theme
# is then left out, so the menu is plain text with no error. Elsewhere it is used only when
# its fonts load. t_grub_menu.sh boots this on Ubuntu's signed shim and GRUB.
grub_live_cfg() { # THEME OUT
  local th="$1" out="$2" tf f
  tf="$(mktemp)"
  if [ -n "$th" ]; then
    {
      printf '# The theme, but not under Secure Boot (GRUB refuses its fonts there).\n'
      printf 'set pikko_theme=y\n'
      printf 'if [ "${shim_lock}" = y ]; then set pikko_theme=n; fi\n'
      printf 'if [ "${lockdown}" = y ]; then set pikko_theme=n; fi\n'
      printf 'if [ "${pikko_theme}" = y ]; then\n'
      # No all_video: signed EFI GRUB has its video drivers built in and no module folder on
      # the medium ("all_video.mod not found"); the BIOS core image (below) has it built in.
      printf '  insmod gfxterm\n  insmod gfxmenu\n  insmod png\n'
      for f in "$th"/*.pf2; do
        printf '  if loadfont /boot/grub/themes/pikko/%s; then set pikko_font=y; else set pikko_theme=n; fi\n' "$(basename "$f")"
      done
      printf 'fi\n'
      printf 'if [ "${pikko_theme}" = y ]; then\n'
      printf '  set gfxmode=auto\n  set gfxpayload=keep\n  terminal_output gfxterm\n  set theme=/boot/grub/themes/pikko/theme.txt\n'
      printf 'fi\n'
    } >"$tf"
  fi
  awk -v cmd="$CMDLINE" -v live="$LIVE_GUARDS" -v tf="$tf" '
    /^@THEME@$/ { while ((getline l < tf) > 0) print l; next }
    /^[[:space:]]*linux / { gsub(/@CMDLINE@/, cmd); gsub(/@LIVE@/, live) }
    { print }' "$HERE/grub-live.cfg" >"$out"
  rm -f "$tf"
}

stage_iso() { # ROOT SQUASHFS ISO
  local r="$1" sq="$2" iso="$3" isodir="$BUILD/iso" efi="$BUILD/efi.img" sh gr mm
  log "ISO (Task 3 ISO_LAYOUT)"
  rm -rf "$isodir" "$efi"
  mkdir -p "$isodir"/{casper,.disk,boot/grub/i386-pc,EFI/boot}
  cp -L "$r/boot/vmlinuz" "$isodir/casper/vmlinuz"
  cp -L "$r/boot/initrd.img" "$isodir/casper/initrd"
  ln "$sq" "$isodir/casper/filesystem.squashfs" 2>/dev/null || cp "$sq" "$isodir/casper/filesystem.squashfs"
  du -sxb --exclude=boot "$r" | cut -f1 >"$isodir/casper/filesystem.size"
  chroot "$r" dpkg-query -W >"$isodir/casper/filesystem.manifest"
  # What the medium is called. casper would take the live user's name from its first word;
  # pikko-live's casper.conf sets FLAVOUR, so the live user stays pikko (Task 3 CMDLINE).
  echo "Plutos OS $VERSION amd64" >"$isodir/.disk/info"
  # SP3's GRUB theme, when the image has it with its fonts (a stub has no fonts).
  local th="$r/usr/share/grub/themes/pikko"
  if [ -f "$th/theme.txt" ] && ls "$th"/*.pf2 >/dev/null 2>&1; then
    mkdir -p "$isodir/boot/grub/themes"
    cp -r "$th" "$isodir/boot/grub/themes/pikko"
  else
    th=""
  fi
  grub_live_cfg "$th" "$isodir/boot/grub/grub.cfg"
  cat >"$BUILD/stub.cfg" <<'G'
search --no-floppy --set=root --file /.disk/info
set prefix=($root)/boot/grub
configfile $prefix/grub.cfg
G
  cp "$BUILD/stub.cfg" "$isodir/EFI/boot/grub.cfg"
  # UEFI: the signed chain (shim, grub, Canonical's kernel) in an appended FAT partition.
  sh="$(find "$r/usr/lib/shim" -maxdepth 1 -name 'shimx64.efi.signed*' | sort | head -n 1)"
  gr="$r/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed"
  mm="$(find "$r/usr/lib/shim" -maxdepth 1 -name 'mmx64.efi*' | sort | head -n 1)"
  [ -s "$sh" ] && [ -s "$gr" ] || die "signed shim or grub not found in the rootfs"
  truncate -s 16M "$efi"
  mkfs.vfat -n PIKKOEFI "$efi" >/dev/null
  mmd -i "$efi" ::/EFI ::/EFI/boot ::/EFI/ubuntu ::/boot ::/boot/grub
  mcopy -i "$efi" "$sh" ::/EFI/boot/bootx64.efi
  mcopy -i "$efi" "$gr" ::/EFI/boot/grubx64.efi
  if [ -n "$mm" ]; then mcopy -i "$efi" "$mm" ::/EFI/boot/mmx64.efi; fi
  local d
  for d in EFI/boot EFI/ubuntu boot/grub; do mcopy -i "$efi" "$BUILD/stub.cfg" "::/$d/grub.cfg"; done
  # BIOS: eltorito core image + hybrid MBR (grub-pc-bin of the rig).
  grub-mkimage -O i386-pc-eltorito -d /usr/lib/grub/i386-pc -p /boot/grub \
    -o "$isodir/boot/grub/i386-pc/eltorito.img" \
    biosdisk iso9660 part_msdos part_gpt normal configfile linux search search_fs_file echo test \
    all_video gfxterm gfxmenu png font
  cp /usr/lib/grub/i386-pc/*.mod /usr/lib/grub/i386-pc/*.lst "$isodir/boot/grub/i386-pc/"
  mkdir -p "$(dirname "$iso")"
  rm -f "$iso"
  xorriso -as mkisofs -r -V "$VOLID" -J -joliet-long -o "$iso" \
    --grub2-mbr /usr/lib/grub/i386-pc/boot_hybrid.img \
    -partition_offset 16 \
    -append_partition 2 0xef "$efi" \
    -appended_part_as_gpt \
    -c boot.catalog \
    -b boot/grub/i386-pc/eltorito.img -no-emul-boot -boot-load-size 4 -boot-info-table --grub2-boot-info \
    -eltorito-alt-boot -e --interval:appended_partition_2:all:: -no-emul-boot \
    "$isodir" >"$BUILD/xorriso.log" 2>&1 || { tail -n 20 "$BUILD/xorriso.log" >&2; die "xorriso failed"; }
  rm -rf "$isodir" "$efi"
}

main_build() {
  [ "${OS_ROLE:-}" = build ] || die "run through os/docker/os-run.sh --privileged (build role)"
  [ "$(dpkg --print-architecture)" = amd64 ] || die "the image is always built amd64 (build role)"
  [ -n "$MODE" ] && [ -n "$OUT_DIR" ] && [ -n "$VERSION" ] || usage
  case "$VERSION" in *[!A-Za-z0-9.+~-]* | [!0-9]*) die "bad version: $VERSION" ;; esac
  trim_plan "$TRIM_UPTO" >/dev/null
  rig_prepare
  mkdir -p "$BUILD" "$OUT_DIR"
  OUT_DIR="$(cd "$OUT_DIR" && pwd)"
  local root="$BUILD/rootfs" sq="$BUILD/filesystem.squashfs" debs="$BUILD/debs" names iso t0 sz name
  iso="$OUT_DIR/pikko-os-$VERSION-amd64.iso"
  t0="$(date +%s)"
  rm -rf "$debs"
  mkdir -p "$debs"
  case "$MODE" in
    stub)
      if [ -z "$STUB_DEBS" ]; then
        STUB_DEBS="$BUILD/stubs"
        STUB_VERSION="$VERSION" bash "$OS/docker/stubs/build-stubs.sh" "$STUB_DEBS" >&2
      fi
      if [ -z "$SP6_DEBS" ]; then
        SP6_DEBS="$BUILD/sp6-debs"
        PIKKO_VERSION="$VERSION" bash "$OS/packaging/build-debs.sh" --arch amd64 "$SP6_DEBS" >&2
      fi
      cp "$STUB_DEBS"/*.deb "$SP6_DEBS"/*.deb "$debs/"
      names="$(list_names "$HERE/packages.list" "$HERE/floor-extra.list")"
      ;;
    local)
      [ -d "$DEBS_DIR" ] && ls "$DEBS_DIR"/*.deb >/dev/null 2>&1 || die "no .deb files in $DEBS_DIR"
      cp "$DEBS_DIR"/*.deb "$debs/"
      names="$(list_names "$HERE/packages.list")"
      if [ "$PREVIEW" = 1 ]; then preview_select "$debs"; fi
      ;;
  esac
  [ "$PREVIEW" = 0 ] || [ "$MODE" = local ] || die "--preview needs --local-debs"
  for f in "$debs"/*.deb; do
    case "$(dpkg-deb -f "$f" Architecture)" in amd64 | all) ;; *) die "$(basename "$f") is not amd64 or all" ;; esac
  done
  stage_rootfs "$root"
  # shellcheck disable=SC2086
  stage_packages "$root" "$debs" $names
  stage_image_steps "$root"
  if [ "$PREVIEW" = 1 ]; then preview_customize "$root"; fi
  for name in $(trim_plan "$TRIM_UPTO"); do
    log "trim step: $name"
    trim_apply_step "$name" "$root"
  done
  stage_finish "$root"
  stage_squash "$root" "$sq"
  stage_iso "$root" "$sq" "$iso"
  sz="$(stat -c %s "$iso")"
  (cd "$OUT_DIR" && sha256sum "$(basename "$iso")" >SHA256SUMS)
  {
    echo "VERSION=$VERSION"
    echo "MODE=$MODE"
    echo "TRIM_UPTO=$TRIM_UPTO"
    echo "TRIM_STEPS=$(trim_plan "$TRIM_UPTO" | tr '\n' ' ')"
    echo "SQUASHFS_BYTES=$(stat -c %s "$sq")"
    echo "ISO_BYTES=$sz"
    echo "BUILD_SECONDS=$(($(date +%s) - t0))"
  } >"$OUT_DIR/build-info.txt"
  if [ -n "$KEEP_SQUASHFS" ]; then mv "$sq" "$KEEP_SQUASHFS"; else rm -f "$sq"; fi
  if [ -n "$KEEP_ROOTFS" ]; then
    rm -rf "$KEEP_ROOTFS"
    mv "$root" "$KEEP_ROOTFS"
  else
    rm -rf "$root"
  fi
  rm -rf "$debs" "$BUILD/stubs" "$BUILD/sp6-debs"
  log "done: $iso ($sz bytes, trim steps 1..$TRIM_UPTO)"
  if [ "$sz" -ge "$ASSET_LIMIT" ] && [ "$PREVIEW" = 1 ]; then
    log "WARNING: the preview ISO is $sz bytes, over $ASSET_LIMIT (trim steps 1..$TRIM_UPTO); kept, as a preview is not a release asset"
  elif [ "$sz" -ge "$ASSET_LIMIT" ]; then
    if [ "$TRIM_UPTO" -lt "$(trim_names | wc -l)" ]; then
      die "the ISO is $sz bytes, not under $ASSET_LIMIT: build again with --trim-upto $((TRIM_UPTO + 1))"
    fi
    die "the ISO is $sz bytes, still not under $ASSET_LIMIT after every trim step. How to host it (a split asset or another host) is the founder's choice; stopping here."
  fi
}

# ---- live preview (TEMPORARY) -----------------------------------------------------------
# Until the sign-in track's greeter (SP3 M2) and Task 19 Part B (pikko-live-config.service,
# greetd-live.toml) land. Task 19 Part A takes over the untouched-disk rules with its test.
PREVIEW_DIR="$HERE/preview"

# Package names: packages.list without pikko-os (milestone 1's packages carry their own
# versions, pikko-os wants one for all), plus preview-extra.list. A missing pikko-branding
# deb is replaced by Task 1's stub so the image steps still find pikko-boot-theme.
preview_select() { # DEBDIR
  local debs="$1"
  if ! ls "$debs"/pikko-branding_*.deb >/dev/null 2>&1; then
    log "preview: no pikko-branding deb; using Task 1's stub (plain boot look)"
    STUB_VERSION="0.0.0~stub1" bash "$OS/docker/stubs/build-stubs.sh" "$BUILD/stubs" >&2
    cp "$BUILD/stubs"/pikko-branding_*.deb "$debs/"
  fi
  names="$(list_names "$HERE/packages.list" "$PREVIEW_DIR/preview-extra.list" | grep -vx pikko-os)"
}

preview_customize() { # ROOT
  local r="$1" bottom=usr/share/initramfs-tools/scripts/casper-bottom keep=usr/lib/pikko/live-preview
  log "preview: live-only sign-in, no automount, no swap and no medium search on the computer's disks"
  mkdir -p "$r/$keep"
  install -m 644 "$PREVIEW_DIR/greetd-live-preview.toml" "$r/$keep/greetd-live-preview.toml"
  install -m 755 "$PREVIEW_DIR/26pikko_live_signin" "$r/$bottom/26pikko_live_signin"
  install -D -m 644 "$PREVIEW_DIR/90-pikko-live-no-automount.rules" "$r/etc/udev/rules.d/90-pikko-live-no-automount.rules"
  # casper's 13swap runs swapon on every swap partition of /dev/[hsv]d*. initramfs-tools runs
  # every script in casper-bottom, whatever its name, so it is diverted out of scripts/
  # altogether; the initramfs made by stage_finish then has no swap step.
  if [ -e "$r/$bottom/13swap" ]; then
    chroot "$r" dpkg-divert --local --rename --divert "/$keep/casper-13swap.diverted" --add "/$bottom/13swap" >&2
  fi
  # casper only scans other disks for its medium after LIVEMEDIA_TIMEOUT seconds; it waits
  # 60 at most, so with this it only ever looks at the live-media= device (the stick).
  # casper reads the value from /etc/casper.conf (copied into the initramfs), not from
  # the kernel command line.
  cat >>"$r/etc/casper.conf" <<'EOF'

# Pikko OS live preview: look for the live medium only where live-media= points (the
# stick, by its label); never scan the computer's own disks for it.
export LIVEMEDIA_TIMEOUT=3600
EOF
}

main() {
  [ "$#" -gt 0 ] || usage
  case "$1" in
    --prepare-rig) rig_prepare; return ;;
    --trim-plan) [ "$#" -eq 2 ] || usage; trim_plan "$2"; return ;;
    --trim-apply-step) [ "$#" -eq 3 ] || usage; trim_apply_step "$2" "$3"; return ;;
    --trim-report) [ "$#" -eq 2 ] || usage; trim_report "$2"; return ;;
    --grub-live-cfg) [ "$#" -eq 3 ] || usage; grub_live_cfg "$2" "$3"; return ;;
  esac
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --stub-pikko) [ -z "$MODE" ] || usage; MODE=stub; shift ;;
      --local-debs) [ -z "$MODE" ] && [ "$#" -ge 2 ] || usage; MODE=local; DEBS_DIR="$2"; shift 2 ;;
      --out) [ "$#" -ge 2 ] || usage; OUT_DIR="$2"; shift 2 ;;
      --version) [ "$#" -ge 2 ] || usage; VERSION="$2"; shift 2 ;;
      --trim-upto) [ "$#" -ge 2 ] || usage; TRIM_UPTO="$2"; shift 2 ;;
      --sp6-debs) [ "$#" -ge 2 ] || usage; SP6_DEBS="$2"; shift 2 ;;
      --stub-debs) [ "$#" -ge 2 ] || usage; STUB_DEBS="$2"; shift 2 ;;
      --keep-rootfs) [ "$#" -ge 2 ] || usage; KEEP_ROOTFS="$2"; shift 2 ;;
      --keep-squashfs) [ "$#" -ge 2 ] || usage; KEEP_SQUASHFS="$2"; shift 2 ;;
      --preview) PREVIEW=1; shift ;; # TEMPORARY (live preview)
      *) usage ;;
    esac
  done
  main_build
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi
