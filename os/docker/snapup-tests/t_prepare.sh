#!/usr/bin/env bash
# Prepare an update in a btrfs snapshot (plan Task 40): the real pikko-snapup binary, real btrfs,
# a real mount namespace and chroot, on a loop IMAGE FILE (never a real disk). Needs
# `os/docker/os-run.sh --privileged` (build role). The running root is a tiny static-busybox tree
# whose `unattended-upgrade` is a recording stub; the stub also tries to run update-grub and
# grub-install, which must be blocked.
set -uo pipefail
BIN="${BIN:-/src/os/target/debug/pikko-snapup}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -x "$BIN" ] || { echo "FAIL t_prepare: $BIN is missing (build pikko-snapup first)"; exit 1; }
[ "${OS_ROLE:-}" = build ] || { echo "FAIL t_prepare: run through os/docker/os-run.sh --privileged (build role)"; exit 1; }
# shellcheck source=../disk.sh
. "$HERE/../disk.sh"
if [ "$(disk_probe)" != docker ]; then
  echo "FAIL t_prepare: this kernel cannot mkfs.btrfs and mount a loop file (DISK_ASSEMBLY=guest); the guest path is not built"
  exit 1
fi
BB=/opt/pikko-test/busybox
[ -x "$BB" ] || { echo "FAIL t_prepare: no static busybox at $BB"; exit 1; }

W="$(mktemp -d)"
M="$W/m"
IMG="$W/disk.img"
FAILS=0
ok() { echo "$1: ok"; }
bad() { echo "FAIL $1: $2"; FAILS=$((FAILS + 1)); }
cleanup() {
  [ -n "${KPID:-}" ] && kill -9 -- "-$KPID" 2>/dev/null
  disk_umount_target "$M" "$IMG" 2>/dev/null
  rm -rf "$W"
}
trap cleanup EXIT

cat >"$W/layout.json" <<'JSON'
{"size":"3G","esp_mib":64,"boot_mib":512,"subvolumes":["@","@home","@log","@flatpak","@snapshots","@roots","@snapd","@varsnap"]}
JSON
disk_make_image "$IMG" "$W/layout.json" || { echo "FAIL t_prepare: could not make the image"; exit 1; }
disk_mount_target "$M" "$IMG" || { echo "FAIL t_prepare: could not mount the image"; exit 1; }

# ---- the running root ---------------------------------------------------------------------------
mkdir -p "$M"/{usr/bin,usr/sbin,usr/lib,etc/apt/apt.conf.d,var/lib/dpkg,var/log,proc,sys,dev,run,tmp,root,home/u}
for d in bin sbin lib; do ln -s "usr/$d" "$M/$d"; done
cp "$BB" "$M/usr/bin/busybox"
for a in sh env sleep cat sed; do ln -s busybox "$M/usr/bin/$a"; done
printf 'Unattended-Upgrade::Origins-Pattern {\n\t"origin=Pikko,codename=stable";\n};\n' >"$M/etc/apt/apt.conf.d/52pikko-auto-updates"
printf 'Package: hello\nStatus: install ok installed\nVersion: 1\nArchitecture: amd64\nMaintainer: t\nDescription: t\n\n' >"$M/var/lib/dpkg/status"
echo running-root >"$M/etc/root-id"
echo mine >"$M/home/u/doc.txt"
cat >"$M/usr/sbin/update-grub" <<'S'
#!/bin/sh
echo ran >/var/log/real-grub-ran
S
cp "$M/usr/sbin/update-grub" "$M/usr/sbin/grub-install"
cat >"$M/usr/sbin/apt-get" <<'S'
#!/bin/sh
exit 0
S
cat >"$M/usr/sbin/unattended-upgrade" <<'S'
#!/bin/sh
{
  echo "args=$*"
  echo "frontend=$DEBIAN_FRONTEND"
  echo "root_id=$(cat /etc/root-id)"
  while read -r l; do case "$l" in *origin=Pikko*) echo "origin_seen=yes" ;; esac; done </etc/apt/apt.conf.d/52pikko-auto-updates
} >/var/log/uu-args
update-grub
grub-install
case "$(cat /etc/uu-mode)" in
  sleep) : >/var/log/uu-started; sleep 300 ;;
  none) exit 0 ;;
  upgrade)
    sed -i 's/^Version: 1$/Version: 2/' /var/lib/dpkg/status
    echo k2 >/boot/vmlinuz-6.8.0-2-generic
    echo i2 >/boot/initrd.img-6.8.0-2-generic ;;
esac
S
chmod 755 "$M"/usr/sbin/*
mkdir -p "$M/boot/roots/@" "$M/boot/grub"
echo k1 >"$M/boot/roots/@/vmlinuz-6.8.0-1-generic"
echo i1 >"$M/boot/roots/@/initrd.img-6.8.0-1-generic"
ln -s vmlinuz-6.8.0-1-generic "$M/boot/roots/@/vmlinuz"
ln -s initrd.img-6.8.0-1-generic "$M/boot/roots/@/initrd.img"
grub-editenv "$M/boot/grub/grubenv" create
grub-editenv "$M/boot/grub/grubenv" set good_root=@
echo "BOOT_IMAGE=/roots/@/vmlinuz root=UUID=x rootflags=subvol=@ rw" >"$W/cmdline"

export PIKKO_ROOT="$M" PIKKO_VAR="$M/var/lib/pikko" PIKKO_CMDLINE="$W/cmdline"
mode() { echo "$1" >"$M/etc/uu-mode"; }
envv() { grub-editenv "$M/boot/grub/grubenv" list; }
subvols() { btrfs subvolume list "$M" | sed -n 's|.* path ||p'; }
# A prepared (or half-made) root: a subvolume under @roots, seen as /.pikko-roots. The layout's own
# @roots subvolume is not one.
roots_made() { subvols | grep -E '(^|/)(\.pikko-roots|@roots)/'; }
# The update gets its own empty /run (os/snapup/src/chroot.rs), so the stub says it has started in
# the snapshot's /var/log, which is visible from here under /.pikko-roots.
uu_started() { compgen -G "$M/.pikko-roots/*/var/log/uu-started" >/dev/null; }

# `/` outside /.pikko-roots, /var/lib/pikko and /boot/grub (plus this root's own kernel folder)
rhash() {
  (
    cd "$M" || exit 1
    # A folder's own size is left out: it grows when a name is added inside, such as the
    # /var/lib/pikko the first prepare makes (pruned here).
    find . -xdev \( -path ./.pikko-roots -o -path ./var/lib/pikko -o -path ./boot \) -prune \
      -o -type d -printf '%p %y %m\n' -o -printf '%p %y %m %s %l\n' | LC_ALL=C sort
    find . -xdev \( -path ./.pikko-roots -o -path ./var/lib/pikko -o -path ./boot \) -prune -o -type f -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum
    find boot/roots/@ -printf '%p %y %l\n' | LC_ALL=C sort
    find boot/roots/@ -type f -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum
  ) | sha256sum | cut -d' ' -f1
}

# ---- pikko_updates_off_stops_prepare --------------------------------------------------------------
mode upgrade
mv "$M/etc/apt/apt.conf.d/52pikko-auto-updates" "$M/etc/apt/apt.conf.d/52pikko-auto-updates.disabled"
H0="$(rhash)"; E0="$(envv)"
out="$("$BIN" prepare 2>&1)"; rc=$?
[ "$rc" != 0 ] && echo "$out" | grep -q "Automatic updates are off" && [ -z "$(roots_made)" ] \
  && [ "$(envv)" = "$E0" ] && [ "$(rhash)" = "$H0" ] \
  && ok pikko_updates_off_stops_prepare || bad pikko_updates_off_stops_prepare "rc=$rc out=$out"
mv "$M/etc/apt/apt.conf.d/52pikko-auto-updates.disabled" "$M/etc/apt/apt.conf.d/52pikko-auto-updates"

# ---- killed_prepare_leaves_no_try_variable_and_next_run_cleans_up ---------------------------------
mode sleep
H0="$(rhash)"; E0="$(envv)"
setsid "$BIN" prepare >"$W/killed.out" 2>&1 &
KPID=$!
for _ in $(seq 1 100); do uu_started && break; sleep 0.3; done
if ! uu_started; then
  bad killed_prepare "the update never started: $(cat "$W/killed.out")"
else
  mapfile -t half < <(ls -A "$M/.pikko-roots" | grep -v incomplete)
  kill -9 -- "-$KPID" 2>/dev/null; wait "$KPID" 2>/dev/null; KPID=""
  sleep 1
  DEAD="${half[0]:-none}"
  if [ -e "$M/.pikko-roots/$DEAD.incomplete" ] && [ -d "$M/.pikko-roots/$DEAD" ] \
     && [ "$(envv)" = "$E0" ] && ! envv | grep -q '^next_root=\|^tries=' \
     && [ "$(rhash)" = "$H0" ] \
     && ! grep -q "$M/.pikko-roots/$DEAD" /proc/mounts; then
    ok "killed_prepare leaves the old root and no try variable"
  else
    bad killed_prepare_leaves_no_try_variable "dead=$DEAD env=$(envv | tr '\n' ' ') mounts=$(grep -c "$DEAD" /proc/mounts)"
  fi
  mode upgrade
  H0="$(rhash)"
  sleep 1
  out="$("$BIN" prepare 2>&1)"; rc=$?
  NEW="$(envv | sed -n 's/^ready_root=//p')"
  if [ "$rc" = 0 ] && [ -n "$NEW" ] && [ ! -e "$M/.pikko-roots/$DEAD" ] && [ ! -e "$M/.pikko-roots/$DEAD.incomplete" ] \
     && ! subvols | grep -q "$DEAD" && [ "$DEAD" != "$NEW" ] \
     && [ ! -e "$M/boot/roots/.stage-$DEAD" ] && [ ! -e "$M/boot/roots/$DEAD" ]; then
    ok killed_prepare_next_run_cleans_up
  else
    bad killed_prepare_next_run_cleans_up "rc=$rc out=$out dead=$DEAD new=$NEW"
  fi
  "$BIN" status --json | grep -q "didn't finish" && ok "status says the last update didn't finish" || bad did_not_finish_words "$("$BIN" status --json)"
fi

# ---- prepare_leaves_running_root_untouched (the good run above), entries, origin, blocked grub ------
# The update waits in ready_root; only an orderly shutdown names it in next_root (#743).
NEW="$(envv | sed -n 's/^ready_root=//p')"
envv | grep -q '^next_root=.' && bad prepare_names_no_next_start "$(envv | tr '\n' ' ')" || ok "prepare leaves the next start to the shutdown"
SNAP="$M/.pikko-roots/$NEW"
[ -n "$NEW" ] && [ -d "$SNAP" ] || bad prepare "no prepared root after the good run"
if [ "$(rhash)" = "$H0" ] && grep -q 'Version: 1' "$M/var/lib/dpkg/status" && grep -q 'Version: 2' "$SNAP/var/lib/dpkg/status"; then
  ok prepare_leaves_running_root_untouched
else
  bad prepare_leaves_running_root_untouched "the running root changed, or the snapshot was not updated"
fi
[ ! -e "$M/var/log/uu-args" ] && [ -f "$SNAP/var/log/uu-args" ] \
  && grep -q '^args=-v$' "$SNAP/var/log/uu-args" && grep -q '^origin_seen=yes$' "$SNAP/var/log/uu-args" \
  && grep -q '^root_id=running-root$' "$SNAP/var/log/uu-args" && grep -q '^frontend=noninteractive$' "$SNAP/var/log/uu-args" \
  && ok unattended_upgrade_runs_inside_snapshot_with_pikko_origin || bad unattended_upgrade_runs_inside_snapshot_with_pikko_origin "$(cat "$SNAP/var/log/uu-args" 2>&1)"
[ ! -e "$SNAP/var/log/real-grub-ran" ] && [ ! -e "$M/var/log/real-grub-ran" ] && [ ! -e "$M/boot/grub/grub.cfg" ] \
  && [ "$(grep -c SNAPUP-BLOCKED /run/pikko-snapup-blocked.log)" -ge 2 ] \
  && ok "update-grub and grub-install were blocked" || bad grub_blocked "$(cat /run/pikko-snapup-blocked.log 2>&1) $(ls "$SNAP/var/log")"
grep -q "$SNAP" /proc/mounts && bad mounts_gone "the snapshot is still mounted somewhere" || ok "no mount of the snapshot is left"

CFG="$M/boot/grub/pikko-entries.cfg"
bad_lines="$(grep -E '^\s*(linux|initrd) ' "$CFG" | awk '{print $2}' | grep -vE '^/roots/[^/]+/(vmlinuz|initrd\.img)-[0-9]' || true)"
[ -f "$CFG" ] && [ -z "$bad_lines" ] && grep -q "/roots/$NEW/vmlinuz-6.8.0-2-generic" "$CFG" \
  && grep -q "rootflags=subvol=@roots/$NEW rw" "$CFG" && grep -q 'rootflags=subvol=@ rw' "$CFG" \
  && ok entries_reference_versioned_kernels_only || bad entries_reference_versioned_kernels_only "$(cat "$CFG" 2>&1)"
[ -f "$M/boot/roots/$NEW/vmlinuz-6.8.0-2-generic" ] && [ -f "$M/boot/roots/$NEW/vmlinuz-6.8.0-1-generic" ] \
  && [ ! -e "$M/boot/roots/.stage-$NEW" ] && ok "the new root has its own kernel folder, the old kernel is still there" || bad kernel_folder "$(ls -R "$M/boot/roots")"

# ---- the rest of the verbs ------------------------------------------------------------------------
"$BIN" list --json | grep -q "\"id\":\"$NEW\"" && ok "list names the new root" || bad list "$("$BIN" list --json)"
"$BIN" status --json | grep -q "\"id\":\"$NEW\"" && ok "status names the prepared root" || bad status "$("$BIN" status --json)"
out="$("$BIN" discard 2>&1)"
[ ! -e "$SNAP" ] && ! envv | grep -q '^next_root=\|^ready_root=.' && [ ! -e "$M/boot/roots/$NEW" ] && ok "discard removes the prepared root" || bad discard "$out"

# ---- #743: a power cut before an orderly shutdown starts the running root; the shutdown step -----
# carries what was saved and names the update, last.
mode upgrade
mkdir -p "$M/opt/bulk"
sleep 1
out="$("$BIN" prepare 2>&1)"; rc=$?
R="$(envv | sed -n 's/^ready_root=//p')"
mkdir -p "$M/opt/mine"; echo saved >"$M/opt/mine/file"
# mail, a crontab and a web site saved after prepare are carried too (plutos-os#749)
mkdir -p "$M/var/mail" "$M/var/spool/cron/crontabs" "$M/var/www/html"
echo mail >"$M/var/mail/u"; echo cron >"$M/var/spool/cron/crontabs/u"; echo site >"$M/var/www/html/index.html"
# 50,000 files saved into a folder that was already there: carried in batches, well inside the
# shutdown step's time limit.
(cd "$M/opt/bulk" && seq -f 'f%.0f' 1 50000 | xargs touch)
if [ "$rc" = 0 ] && [ -n "$R" ] && [ -d "$M/.pikko-roots/$R" ] && ! envv | grep -q '^next_root=.'; then
  ok "after prepare a power cut still starts the running root"
else
  bad power_cut_starts_running_root "rc=$rc out=$out env=$(envv | tr '\n' ' ')"
fi
# The running root starts after the power cut and confirms itself: status.json, which
# `pikko updates status` reads, still names the waiting update (plutos-os#751).
out="$("$BIN" confirm 2>&1)"; rc=$?
if [ "$rc" = 0 ] && [ -n "$R" ] && [ "$(envv | sed -n 's/^ready_root=//p')" = "$R" ] \
   && grep -q "\"id\": \"$R\"" "$M/var/lib/pikko/snapup/status.json"; then
  ok "after a power cut the start's confirm keeps the waiting update in status.json"
else
  bad confirm_keeps_waiting_update "rc=$rc out=$out status=$(tr -d '\n' <"$M/var/lib/pikko/snapup/status.json" 2>&1)"
fi
mkdir -p "$M/var/lib/pikko/snapup"; : >"$M/var/lib/pikko/snapup/enabled"
t0=$(date +%s)
out="$("$BIN" drop-stale 2>&1)"; rc=$?
secs=$(( $(date +%s) - t0 ))
N="$(envv | sed -n 's/^next_root=//p')"
echo "drop-stale with 50,000 new files in an existing folder: ${secs}s"
nbulk=$(find "$M/.pikko-roots/$R/opt/bulk" -type f 2>/dev/null | wc -l)
[ "$nbulk" = 50000 ] && [ "$secs" -lt 60 ] && ok "50,000 files are carried in ${secs}s" || bad bulk_carry "files=$nbulk secs=$secs"
if [ "$rc" = 0 ] && [ -n "$R" ] && [ "$N" = "$R" ] && ! envv | grep -q '^ready_root=.' \
   && [ "$(cat "$M/.pikko-roots/$R/opt/mine/file" 2>/dev/null)" = saved ] && [ ! -e "$M/.pikko-roots/$R.incomplete" ]; then
  ok "the orderly shutdown carries the saved file and names the update"
else
  bad shutdown_names_update "rc=$rc out=$out next=$N ready=$R env=$(envv | tr '\n' ' ')"
fi
if [ "$(cat "$M/.pikko-roots/$R/var/mail/u" 2>/dev/null)" = mail ] \
   && [ "$(cat "$M/.pikko-roots/$R/var/spool/cron/crontabs/u" 2>/dev/null)" = cron ] \
   && [ "$(cat "$M/.pikko-roots/$R/var/www/html/index.html" 2>/dev/null)" = site ]; then
  ok "mail, spool and web files saved after prepare are carried"
else
  bad mail_spool_www_carried "$(ls -R "$M/.pikko-roots/$R/var" 2>&1 | head -20 | tr '\n' ' ')"
fi

[ "$FAILS" = 0 ] && echo "T_PREPARE OK" || { echo "T_PREPARE RED: $FAILS failed"; exit 1; }
