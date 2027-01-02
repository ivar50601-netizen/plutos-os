#!/usr/bin/env bash
# Image tests, identity and apt (plan Task 17; build role, --privileged; run.sh sets IMG_*).
#   os_release_has_pikko_identity, converted_machine_os_release_is_untouched,
#   no_trusted_yes_in_final_rootfs, image_has_pikko_apt_source_with_signed_by,
#   mozilla_updates_origin_matches_release_file
# No pipefail: checks pipe into "grep -q", which may close the pipe early (SIGPIPE).
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
OS="$(cd "$HERE/../.." && pwd)"
# shellcheck source=os/docker/image-tests/lib.sh
. "$HERE/lib.sh"

osr() { # FILE KEY -> value without quotes
  sed -n "s/^$2=//p" "$1" | head -n 1 | tr -d '"'
}

os_release_has_pikko_identity() {
  local t=os_release_has_pikko_identity f u
  need_root || { bad $t "no rootfs"; return; }
  f="$IMG_ROOT/usr/lib/os-release"
  u="$IMG_ROOT/usr/lib/os-release.ubuntu"
  [ "$(readlink "$IMG_ROOT/etc/os-release")" = ../usr/lib/os-release ] || { bad $t "/etc/os-release is not the usual link to ../usr/lib/os-release"; return; }
  [ -f "$u" ] || { bad $t "Ubuntu's os-release was not diverted to /usr/lib/os-release.ubuntu"; return; }
  chroot "$IMG_ROOT" dpkg-divert --list /usr/lib/os-release | grep -q 'by pikko-os-image' || { bad $t "no diversion by pikko-os-image"; return; }
  [ "$(osr "$f" ID)" = pikko ] || { bad $t "ID is $(osr "$f" ID)"; return; }
  [ "$(osr "$f" ID_LIKE)" = ubuntu ] || { bad $t "ID_LIKE is $(osr "$f" ID_LIKE)"; return; }
  [ "$(osr "$f" NAME)" = "Plutos OS" ] || { bad $t "NAME is $(osr "$f" NAME)"; return; }
  case "$(osr "$f" PRETTY_NAME)" in "Plutos OS "*) ;; *) bad $t "PRETTY_NAME is $(osr "$f" PRETTY_NAME)"; return ;; esac
  # What people see says Plutos OS; ID and LOGO are names in code (pikko) and stay.
  grep -qi '^[A-Z_]*NAME=.*pikko' "$f" && { bad $t "a NAME line still says Pikko: $(grep -i '^[A-Z_]*NAME=.*pikko' "$f")"; return; }
  [ -n "$(osr "$u" UBUNTU_CODENAME)" ] && [ "$(osr "$f" UBUNTU_CODENAME)" = "$(osr "$u" UBUNTU_CODENAME)" ] ||
    { bad $t "UBUNTU_CODENAME $(osr "$f" UBUNTU_CODENAME) is not Ubuntu's $(osr "$u" UBUNTU_CODENAME)"; return; }
  grep -q '^ID=pikko$' "$f" && grep -q '^ID_LIKE=ubuntu$' "$f" && grep -q '^NAME="Plutos OS"$' "$f" || { bad $t "exact lines missing"; return; }
  # os-release(5): VERSION_ID only has 0-9, a-z, ".", "_" and "-".
  echo "$(osr "$f" VERSION_ID)" | grep -Eq '^[0-9a-z._-]+$' || { bad $t "VERSION_ID '$(osr "$f" VERSION_ID)' has characters os-release(5) does not allow"; return; }
  local logo
  logo="$(osr "$f" LOGO)"
  if [ -n "$logo" ]; then
    ls "$IMG_ROOT"/usr/share/icons/hicolor/*/apps/"$logo".* >/dev/null 2>&1 || { bad $t "LOGO=$logo but no $logo icon in the image"; return; }
  fi
  ok $t "UBUNTU_CODENAME=$(osr "$f" UBUNTU_CODENAME)"
}

converted_machine_os_release_is_untouched() {
  local t=converted_machine_os_release_is_untouched r repo b0 b1 l0 l1
  r="$(clean_root)" || { bad $t "could not make a clean root: $(tail -n 3 "$IMG_WORK/clean-root.log")"; return; }
  b0="$(sha256sum "$r/usr/lib/os-release" | cut -d' ' -f1)"
  l0="$(readlink "$r/etc/os-release")"
  repo="$r/localdebs"
  mkdir -p "$repo"
  cp "$IMG_DEBS"/*.deb "$IMG_STUBS"/*.deb "$repo/"
  rm -f "$repo"/pikko-os-image_*.deb
  (cd "$repo" && apt-ftparchive packages . >Packages)
  echo 'deb [trusted=yes] file:///localdebs ./' >"$r/etc/apt/sources.list.d/img-tests-local.list"
  in_chroot "$r" sh -c 'apt-get -qq update && apt-get -y -qq --no-install-recommends install pikko-os' >"$IMG_WORK/install-pikko-os.log" 2>&1
  local rc=$?
  rm -rf "$repo" "$r/etc/apt/sources.list.d/img-tests-local.list"
  [ "$rc" = 0 ] || { bad $t "installing pikko-os failed: $(tail -n 3 "$IMG_WORK/install-pikko-os.log")"; return; }
  chroot "$r" dpkg-query -W -f '${Status}' pikko-os 2>/dev/null | grep -q 'install ok installed' || { bad $t "pikko-os not installed"; return; }
  if chroot "$r" dpkg-query -W -f '${Status}' pikko-os-image 2>/dev/null | grep -q 'install ok installed'; then
    bad $t "pikko-os pulled pikko-os-image"
    return
  fi
  b1="$(sha256sum "$r/usr/lib/os-release" | cut -d' ' -f1)"
  l1="$(readlink "$r/etc/os-release")"
  [ "$b0" = "$b1" ] && [ "$l0" = "$l1" ] || { bad $t "/etc/os-release changed (link $l0 -> $l1, file $b0 -> $b1)"; return; }
  grep -q '^ID=ubuntu$' "$r/etc/os-release" || { bad $t "not Ubuntu's os-release any more"; return; }
  ok $t
}

# The image's own apt sources are Ubuntu's, whatever mirror the build used.
image_apt_sources_are_ubuntus() {
  local t=image_apt_sources_are_ubuntus s uris
  need_root || { bad $t "no rootfs"; return; }
  s="$IMG_ROOT/etc/apt/sources.list.d/ubuntu.sources"
  [ -f "$s" ] || { bad $t "no ubuntu.sources"; return; }
  [ ! -s "$IMG_ROOT/etc/apt/sources.list" ] || { bad $t "an old-style sources.list is left"; return; }
  uris="$(sed -n 's/^URIs: //p' "$s" | sort -u | tr '\n' ' ')"
  [ "$uris" = "http://archive.ubuntu.com/ubuntu http://security.ubuntu.com/ubuntu " ] || { bad $t "URIs are: $uris"; return; }
  ok $t
}

no_trusted_yes_in_final_rootfs() {
  local t=no_trusted_yes_in_final_rootfs x hits
  [ -s "${IMG_SQUASH:-}" ] || { bad $t "no squashfs"; return; }
  x="$IMG_WORK/sq-etc-apt"
  rm -rf "$x"
  # What went into the ISO, not the kept tree: unpack etc/apt from the squashfs itself.
  unsquashfs -q -n -d "$x" "$IMG_SQUASH" etc/apt >/dev/null 2>&1 || { bad $t "unsquashfs failed"; return; }
  [ -d "$x/etc/apt" ] || { bad $t "no etc/apt in the squashfs"; return; }
  hits="$(grep -rIl -E 'trusted=yes|Trusted:[[:space:]]*yes|file:///localdebs|AllowUnauthenticated' "$x/etc/apt" 2>/dev/null)"
  rm -rf "$x"
  [ -z "$hits" ] || { bad $t "found in: $hits"; return; }
  if unsquashfs -l "$IMG_SQUASH" 2>/dev/null | grep -q '^squashfs-root/localdebs'; then bad $t "/localdebs is in the squashfs"; return; fi
  ok $t
}

image_has_pikko_apt_source_with_signed_by() {
  local t=image_has_pikko_apt_source_with_signed_by s key
  need_root || { bad $t "no rootfs"; return; }
  s="$IMG_ROOT/etc/apt/sources.list.d/pikko.sources"
  [ -f "$s" ] || { bad $t "no /etc/apt/sources.list.d/pikko.sources"; return; }
  grep -qx 'Types: deb' "$s" && grep -qx 'URIs: https://plutos-operating-system.github.io/plutos-os' "$s" &&
    grep -qx 'Suites: stable' "$s" && grep -qx 'Components: main' "$s" ||
    { bad $t "source fields differ from core/packaging/apt and the README: $(cat "$s")"; return; }
  key="$(sed -n 's/^Signed-By: //p' "$s")"
  # One path everywhere: the README's install steps use /etc/apt/keyrings/pikko.gpg too.
  [ "$key" = /etc/apt/keyrings/pikko.gpg ] || { bad $t "Signed-By is '$key', not the README's /etc/apt/keyrings/pikko.gpg"; return; }
  grep -q "Signed-By: $key" "$OS/../README.md" || { bad $t "README.md does not use $key"; return; }
  chroot "$IMG_ROOT" dpkg -S /etc/apt/sources.list.d/pikko.sources 2>/dev/null | grep -q '^pikko-os-image:' || { bad $t "pikko.sources is not shipped by pikko-os-image"; return; }
  if [ -s "$IMG_ROOT$key" ]; then
    grep -q '^Enabled: no' "$s" && { bad $t "the key is there but the source is disabled"; return; }
    GNUPGHOME="$(mktemp -d)" gpg --batch --show-keys "$IMG_ROOT$key" >/dev/null 2>&1 || { bad $t "$key is not a keyring"; return; }
    ok $t "key present"
  else
    grep -qx 'Enabled: no' "$s" || { bad $t "no key at $key, yet the source is enabled"; return; }
    if [ "${IMAGE_REQUIRE_SITE_KEY:-0}" = 1 ]; then
      bad $t "built without the Plutos site key (PIKKO_APT_KEYRING); a release image must carry it"
      return
    fi
    ok $t "NOTE: dev build without the site key: source shipped disabled; IMAGE_REQUIRE_SITE_KEY=1 makes this fail"
  fi
}

mozilla_updates_origin_matches_release_file() {
  local t=mozilla_updates_origin_matches_release_file rel o c dropin
  dropin="$OS/image/apt/52pikko-firefox-from-mozilla"
  rel="$(curl -fsSL --max-time 60 https://packages.mozilla.org/apt/dists/mozilla/Release)" || { bad $t "could not read Mozilla's Release file"; return; }
  o="$(echo "$rel" | sed -n 's/^Origin: //p')"
  c="$(echo "$rel" | sed -n 's/^Codename: //p')"
  # Recorded here (Dec 2026): Origin namespaces/moz-fx-productdelivery-pr-38b5/repositories/mozilla, Codename mozilla.
  [ "$o" = namespaces/moz-fx-productdelivery-pr-38b5/repositories/mozilla ] && [ "$c" = mozilla ] ||
    { bad $t "Mozilla's Release now says Origin '$o' Codename '$c': update $dropin"; return; }
  grep -qF "\"origin=$o,codename=$c\";" "$dropin" || { bad $t "$dropin does not name origin=$o,codename=$c"; return; }
  if need_root; then
    cmp -s "$dropin" "$IMG_ROOT/etc/apt/apt.conf.d/52pikko-firefox-from-mozilla" || { bad $t "the image's drop-in differs from $dropin"; return; }
  fi
  ok $t
}

os_release_has_pikko_identity
converted_machine_os_release_is_untouched
no_trusted_yes_in_final_rootfs
image_apt_sources_are_ubuntus
image_has_pikko_apt_source_with_signed_by
mozilla_updates_origin_matches_release_file
img_done t_identity
