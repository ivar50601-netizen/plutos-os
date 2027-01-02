#!/usr/bin/env bash
# Image tests, packages (plan Task 17; build role, --privileged; run.sh sets IMG_*).
#   packages_exist_in_resolute, no_snapd_in_the_image, snapd_is_installable_on_demand,
#   firefox_comes_from_mozilla_not_snap, install_lists_match_built_files,
#   packages_have_no_maintainer_scripts_and_installing_changes_nothing,
#   no_ai_model_in_the_image, idle_services_are_lean
# No pipefail: checks pipe into "grep -q", which may close the pipe early (SIGPIPE).
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
OS="$(cd "$HERE/../.." && pwd)"
# shellcheck source=os/docker/image-tests/lib.sh
. "$HERE/lib.sh"

packages_exist_in_resolute() {
  local t=packages_exist_in_resolute names missing="" n
  # The rig is ubuntu:26.04 (resolute); make sure universe is on, then ask apt.
  if ! grep -rqs '^Components:.*universe' /etc/apt/sources.list.d/ubuntu.sources; then
    sed -i 's/^Components: main.*/Components: main universe/' /etc/apt/sources.list.d/ubuntu.sources
  fi
  apt-get -qq update >/dev/null 2>&1 || { bad $t "apt-get update failed"; return; }
  grep -q 'resolute' /etc/os-release || { bad $t "the rig is not resolute"; return; }
  names="$(
    list_names "$OS"/image/packages.list "$OS"/image/floor-extra.list
    for c in "$OS"/packaging/*/control.in; do control_dep_names "$c"; done
  )"
  names="$(echo "$names" | grep -v '^pikko' | sort -u)"
  [ -n "$names" ] || { bad $t "no names found"; return; }
  for n in $names; do
    if ! apt-cache policy "$n" 2>/dev/null | grep -q 'Candidate: [^(]'; then
      # A virtual package with one provider is fine for Depends.
      # The lines after "Reverse Provides:" name the providers; none means not installable.
      apt-cache showpkg "$n" 2>/dev/null | sed -n '/^Reverse Provides:/,$p' | tail -n +2 | grep -q '[^[:space:]]' || missing="$missing $n"
    fi
  done
  if [ -n "$missing" ]; then bad $t "not in resolute (main/universe):$missing"; else ok $t "$(echo "$names" | wc -l) names"; fi
}

no_snapd_in_the_image() {
  local t=no_snapd_in_the_image out
  need_root || { bad $t "no rootfs"; return; }
  if chroot "$IMG_ROOT" dpkg-query -W -f '${Status}' snapd 2>/dev/null | grep -q 'install ok installed'; then
    bad $t "snapd is installed"
    return
  fi
  [ ! -e "$IMG_ROOT/usr/lib/snapd" ] && [ ! -e "$IMG_ROOT/usr/bin/snap" ] || { bad $t "snapd files in the rootfs"; return; }
  in_chroot "$IMG_ROOT" apt-get -qq update >"$IMG_WORK/apt-update.log" 2>&1 || { bad $t "apt-get update in the image failed: $(tail -n 2 "$IMG_WORK/apt-update.log")"; return; }
  out="$(chroot "$IMG_ROOT" apt-get -s install --reinstall firefox 2>&1)"
  if echo "$out" | grep -qi snapd; then bad $t "installing firefox would pull snapd"; return; fi
  ok $t
}

snapd_is_installable_on_demand() {
  local t=snapd_is_installable_on_demand out
  need_root || { bad $t "no rootfs"; return; }
  out="$(chroot "$IMG_ROOT" apt-get -s install snapd 2>&1)" || { bad $t "apt-get -s install snapd failed: $(echo "$out" | tail -n 2)"; return; }
  echo "$out" | grep -q '^Inst snapd ' || { bad $t "snapd would not be installed"; return; }
  if echo "$out" | grep -q '^Remv '; then bad $t "installing snapd would remove: $(echo "$out" | grep '^Remv ' | tr '\n' ' ')"; return; fi
  ok $t "$(echo "$out" | grep -c '^Inst ') packages, nothing removed"
}

firefox_comes_from_mozilla_not_snap() {
  local t=firefox_comes_from_mozilla_not_snap ver pol deps
  need_root || { bad $t "no rootfs"; return; }
  ver="$(chroot "$IMG_ROOT" dpkg-query -W -f '${Version}' firefox 2>/dev/null)" || { bad $t "firefox is not installed"; return; }
  case "$ver" in *snap*) bad $t "installed firefox is Ubuntu's snap shim ($ver)"; return ;; esac
  pol="$(chroot "$IMG_ROOT" apt-cache policy firefox 2>&1)"
  echo "$pol" | grep -A2 -F "*** $ver" | grep -q 'packages.mozilla.org' || { bad $t "installed $ver is not from packages.mozilla.org: $pol"; return; }
  echo "$pol" | grep -q "Candidate: $ver" || { bad $t "candidate is not Mozilla's: $pol"; return; }
  # Ubuntu's shim, if apt sees it, must be pinned out.
  if echo "$pol" | grep -q 'snap'; then
    echo "$pol" | grep -B1 'archive.ubuntu.com' | grep -q -- '-1' || { bad $t "Ubuntu's firefox is not pinned -1: $pol"; return; }
  fi
  deps="$(chroot "$IMG_ROOT" apt-cache show "firefox=$ver" 2>/dev/null | grep -E '^(Pre-)?Depends:')"
  if echo "$deps" | grep -q snapd; then bad $t "Mozilla's firefox depends on snapd"; return; fi
  [ -s "$IMG_ROOT/usr/share/keyrings/packages.mozilla.org.asc" ] || { bad $t "Mozilla's key is not in the image"; return; }
  ok $t "firefox $ver"
}

install_lists_match_built_files() {
  local t=install_lists_match_built_files l src dst mode pkg deb bins b listed missing="" notin=""
  for l in "$OS"/packaging/*/install.list; do
    pkg="$(basename "$(dirname "$l")")"
    deb="$(ls "$IMG_DEBS/${pkg}_"*.deb 2>/dev/null | head -n 1)"
    [ -n "$deb" ] || { missing="$missing $pkg.deb"; continue; }
    while read -r src dst mode; do
      case "$src" in "" | \#*) continue ;; esac
      [ -n "$mode" ] || { missing="$missing $pkg:bad-line($src)"; continue; }
      case "$src" in
        @*) continue ;; # filled in by build-debs.sh when it has a value
        /*) [ "$mode" = link ] || missing="$missing $pkg:$src" ;;
        *) [ -e "$OS/$src" ] || missing="$missing $pkg:$src" ;;
      esac
      # dpkg-deb -c ends a folder's name with "/": a tree is a folder, and it must not be empty.
      if [ "$mode" = tree ]; then
        dpkg-deb -c "$deb" | awk '{ print $6 }' | sed 's|^\./||' | grep -q "^$dst/." || notin="$notin $pkg:$dst/"
      else
        dpkg-deb -c "$deb" | awk '{ print $6 }' | sed 's|^\./||' | grep -qxF "$dst" || notin="$notin $pkg:$dst"
      fi
    done <"$l"
  done
  [ -z "$missing" ] || { bad $t "missing after build-debs.sh:$missing"; return; }
  [ -z "$notin" ] || { bad $t "listed but not in the deb:$notin"; return; }
  # Every binary the workspace builds goes into a package, except the build-time
  # pikko-image-steps (in no package, Global Constraints) and the test harnesses that need
  # a feature (fault-injection), which build-debs.sh's `cargo build --bins` never builds.
  bins="$(cd "$OS" && cargo metadata --no-deps --format-version 1 --offline 2>/dev/null |
    jq -r '.packages[].targets[] | select(.kind | index("bin"))
      | select(((."required-features") // []) | length == 0) | .name' | sort -u)"
  [ -n "$bins" ] || { bad $t "cargo metadata listed no binaries"; return; }
  listed="$(cat "$OS"/packaging/*/install.list; grep -h 'target/release/' "$OS"/*/Cargo.toml)"
  for b in $bins; do
    [ "$b" = pikko-image-steps ] && continue
    echo "$listed" | grep -q "target/release/${b}[\" ]" || missing="$missing $b"
  done
  [ -z "$missing" ] || { bad $t "built but in no package:$missing"; return; }
  ok $t "$(echo "$bins" | wc -w) binaries"
}

# What installing may change: /etc (minus dpkg's own state), enabled units, homes. SHIPPED
# lists the files the packages carry themselves (dpkg-deb -c), which are left out: a file a
# package ships is its content, not a change made by installing it.
state_list() { # ROOT [SHIPPED]
  (cd "$1" && find etc home root -xdev \( -type f -o -type l \) \
    ! -path 'etc/ld.so.cache' ! -path 'etc/apt/*' -print 2>/dev/null | grep -vxFf "${2:-/dev/null}" | sort |
    tr '\n' '\0' | xargs -0 -r sha256sum 2>/dev/null; find etc/systemd -type l -printf '%p -> %l\n' 2>/dev/null | sort)
}

packages_have_no_maintainer_scripts_and_installing_changes_nothing() {
  local t=packages_have_no_maintainer_scripts_and_installing_changes_nothing d p c r s
  for p in pikko-os pikko-convert pikko-system pikko-live; do
    d="$(ls "$IMG_DEBS/${p}_"*.deb 2>/dev/null | head -n 1)"
    [ -n "$d" ] || { bad $t "no $p deb"; return; }
    c="$(dpkg-deb -I "$d" | awk '/^ +[0-9]+ bytes, +[0-9]+ lines/ { print $NF }' | grep -E '^(preinst|postinst|prerm|postrm|config|triggers)$')"
    [ -z "$c" ] || { bad $t "$p has maintainer scripts: $c"; return; }
  done
  # pikko-os-image is image-only; its only scripts are the os-release diversion.
  d="$(ls "$IMG_DEBS"/pikko-os-image_*.deb | head -n 1)"
  s="$(mktemp -d)"
  dpkg-deb -e "$d" "$s"
  for c in preinst postinst prerm postrm; do
    [ -e "$s/$c" ] || continue
    if grep -vE '^(#|set -e$|$|case|esac|  *[a-z|-]+\)$|  *;;$|  *dpkg-divert --package pikko-os-image --rename --divert /usr/lib/os-release.ubuntu (--add|--remove) /usr/lib/os-release$)' "$s/$c" | grep -q .; then
      bad $t "pikko-os-image $c does more than the os-release diversion: $(cat "$s/$c")"
      rm -rf "$s"
      return
    fi
  done
  rm -rf "$s"
  r="$(clean_root)" || { bad $t "could not make a clean root: $(tail -n 3 "$IMG_WORK/clean-root.log")"; return; }
  cp "$IMG_DEBS"/pikko-system_*.deb "$IMG_DEBS"/pikko-live_*.deb "$r/tmp/"
  # Their dependencies (calamares, fwupd, cryptsetup...) set up /etc as Ubuntu's packages do;
  # that is theirs. So: everything installed once, then only the two purged (they have no
  # scripts, so that only removes their files), and the change is measured on installing the
  # two alone again.
  in_chroot "$r" sh -c 'apt-get -qq update && apt-get -y -qq install /tmp/pikko-system_*.deb /tmp/pikko-live_*.deb && dpkg --purge pikko-live pikko-system' >"$IMG_WORK/install-sys-live.log" 2>&1 ||
    { bad $t "installing pikko-system and pikko-live (with their dependencies) failed: $(tail -n 3 "$IMG_WORK/install-sys-live.log")"; return; }
  for p in "$r"/tmp/pikko-system_*.deb "$r"/tmp/pikko-live_*.deb; do
    dpkg-deb -c "$p" | awk '{ print $6 }' | sed 's|^\./||; s|/$||'
  done >"$IMG_WORK/shipped.txt"
  state_list "$r" "$IMG_WORK/shipped.txt" >"$IMG_WORK/state-before.txt"
  in_chroot "$r" sh -c 'dpkg -i /tmp/pikko-system_*.deb /tmp/pikko-live_*.deb' >>"$IMG_WORK/install-sys-live.log" 2>&1 ||
    { bad $t "installing pikko-system and pikko-live failed: $(tail -n 3 "$IMG_WORK/install-sys-live.log")"; return; }
  rm -f "$r"/tmp/*.deb
  state_list "$r" "$IMG_WORK/shipped.txt" >"$IMG_WORK/state-after.txt"
  cmp -s "$IMG_WORK/state-before.txt" "$IMG_WORK/state-after.txt" ||
    { bad $t "installing pikko-system and pikko-live changed /etc, unit links or homes: $(diff "$IMG_WORK/state-before.txt" "$IMG_WORK/state-after.txt" | grep '^[<>]' | head -n 5 | tr '\n' ' ')"; return; }
  ok $t "$(wc -l <"$IMG_WORK/shipped.txt") shipped paths left out"
}

no_ai_model_in_the_image() {
  local t=no_ai_model_in_the_image p f
  need_root || { bad $t "no rootfs"; return; }
  p="$(chroot "$IMG_ROOT" dpkg-query -W -f '${Package}\n' | grep -E 'llama|ollama|onnx|gguf|whisper')"
  [ -z "$p" ] || { bad $t "AI model packages: $p"; return; }
  f="$(find "$IMG_ROOT" -xdev \( -iname '*.gguf' -o -iname '*.onnx' -o -iname 'ggml-*.bin' \) -size +1M 2>/dev/null | head -n 5)"
  [ -z "$f" ] || { bad $t "model files: $f"; return; }
  ok $t
}

idle_services_are_lean() {
  local t=idle_services_are_lean list u p bads=""
  need_root || { bad $t "no rootfs"; return; }
  list="$IMG_WORK/enabled-units.txt"
  {
    echo "# system units enabled in the floor image"
    systemctl --root="$IMG_ROOT" list-unit-files --state=enabled,static,generated --no-legend --no-pager 2>/dev/null | awk '$2 == "enabled" { print $1 }'
    echo "# user units enabled globally"
    systemctl --root="$IMG_ROOT" --global list-unit-files --state=enabled --no-legend --no-pager 2>/dev/null | awk '{ print $1 }'
  } >"$list"
  for u in gdm gdm3 gnome-shell snapd snapd.socket cups-browsed localsearch tracker-miner-fs; do
    grep -Eq "^$u(-3)?\.(service|socket|target)$" "$list" && bads="$bads $u"
  done
  for p in gdm3 gnome-shell snapd cups-browsed localsearch tracker-miner-fs-3 tracker-miner-fs; do
    chroot "$IMG_ROOT" dpkg-query -W -f '${Status}' "$p" 2>/dev/null | grep -q 'install ok installed' && bads="$bads pkg:$p"
  done
  [ -z "$bads" ] || { bad $t "autostarting or installed:$bads"; return; }
  ok $t "$(grep -vc '^#' "$list") enabled units, list in $list"
}

packages_exist_in_resolute
no_snapd_in_the_image
snapd_is_installable_on_demand
firefox_comes_from_mozilla_not_snap
install_lists_match_built_files
packages_have_no_maintainer_scripts_and_installing_changes_nothing
no_ai_model_in_the_image
idle_services_are_lean
img_done t_packages
