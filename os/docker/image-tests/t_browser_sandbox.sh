#!/usr/bin/env bash
# Image test, Plutos Browser's sandbox and codecs (browser plan Task 45l): boots the ISO in QEMU,
# signs in on the serial console as the live user and checks what WebKit's page sandbox and
# video need from the image itself. WebKit's sandbox (bubblewrap) needs a user namespace for
# every page. Ubuntu limits unprivileged user namespaces with AppArmor once the apparmor package
# turns the limit on; pikko-apps ships /etc/apparmor.d/pikko-browser, which gives that permission
# to /usr/bin/pikko-browser only. The image may have the limit on or off; either way the browser
# must get its sandbox, and nothing may lift the limit for the whole system.
#   os/docker/os-run.sh --privileged --both os/docker/image-tests/t_browser_sandbox.sh [ISO]
#   libav_is_in_the_package_list   os/image/packages.list names gstreamer1.0-libav (D3)
#   apparmor_state                 reports kernel.apparmor_restrict_unprivileged_userns, whether
#                                  the kernel's AppArmor is on and whether apparmor_parser is there
#   userns_limit_is_not_lifted     no sysctl file and no boot option turns the limit off
#   sandbox_tools_are_there        bwrap and xdg-dbus-proxy
#   With the limit on:
#   plain_bwrap_is_refused         the live user's bwrap, outside the profile, gets no user
#                                  namespace (so the next checks prove the profile, not luck)
#   profile_is_loaded              the browser's profile is in the kernel: the one the image
#                                  ships, loaded at boot; with the stub pikko-apps (the floor
#                                  build), the repository's copy, loaded as postinst does
#   Always:
#   browser_path_gets_the_sandbox  a program started as /usr/bin/pikko-browser (in that profile
#                                  when the limit is on) makes the page sandbox's namespaces with
#                                  bwrap; with the real browser, `pikko-browser --doctor --json`
#                                  under a headless labwc says the sandbox is on
#   video_decoders_are_there       the libav plugin is installed and its libavcodec has the
#                                  H.264 and AAC decoders (avdec_h264, avdec_aac)
# build phase: the boot test's (t_boot.sh build: the given ISO, the newest image-tests ISO, or a
#   floor ISO built with --stub-pikko). run phase: QEMU TCG, UEFI + Secure Boot, the ISO as a
#   snapshot-mode USB stick, so nothing done in the live session is ever written anywhere.
# Never touches a real disk: image files only.
set -uo pipefail
PHASE="${1:?phase: build or run (use os-run.sh --both)}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OS="$(cd "$HERE/../.." && pwd)"
REPO="$(cd "$OS/.." && pwd)"
W=/work/boot-tests
log() { echo "[t_browser_sandbox $(date +%H:%M:%S)] $*" >&2; }

if [ "$PHASE" = build ]; then
  bash "$HERE/t_boot.sh" build "${2:-}"
  exit $?
fi

[ "$PHASE" = run ] || { echo "phase is build or run" >&2; exit 2; }
[ "${OS_ROLE:-}" = run ] || { echo "FAIL: run phase runs in the run role" >&2; exit 1; }
# shellcheck source=os/docker/image-tests/lib.sh
. "$HERE/lib.sh"

t=libav_is_in_the_package_list
if list_names "$OS/image/packages.list" | grep -qx gstreamer1.0-libav; then ok $t; else bad $t "os/image/packages.list does not name gstreamer1.0-libav"; fi

PROFILE="$REPO/desktop/apps/data/apparmor/pikko-browser"
[ -s "$PROFILE" ] || { bad profile_is_loaded "the repository has no $PROFILE"; img_done t_browser_sandbox; exit 1; }
ISO="$(cat "$W/iso-path" 2>/dev/null || true)"
[ -s "$ISO" ] || { echo "FAIL: no ISO (the build phase did not leave one)" >&2; exit 1; }

# What runs inside the live session, as the live user (whose sudo needs no password there,
# os/live/sudoers-live). Every result is one "SANDBOXTEST name ok|bad detail" line; the
# prefix is put together at run time, and only base64 crosses the console, so nothing the
# console echoes can match.
vm_script() {
  cat <<'EOF'
P=SANDBOX
echo
R() { printf '%sTEST %s %s %s\n' "$P" "$1" "$2" "$(printf '%s' "${3:-}" | tr '\n' ' ' | cut -c1-300)"; }
SBX=(--unshare-all --die-with-parent --ro-bind / / /bin/true)

v="$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null || echo missing)"
e="$(cat /sys/module/apparmor/parameters/enabled 2>/dev/null || echo missing)"
parser=missing; [ -x /usr/sbin/apparmor_parser ] && parser=there
R apparmor_state ok "userns limit $v, AppArmor enabled $e, apparmor_parser $parser"

lifted="$(grep -rlsE '^[[:space:]]*kernel[./]apparmor_restrict_unprivileged_userns[[:space:]]*=[[:space:]]*0' \
  /etc/sysctl.conf /etc/sysctl.d /run/sysctl.d /usr/local/lib/sysctl.d /usr/lib/sysctl.d /lib/sysctl.d 2>/dev/null | tr '\n' ' ')"
grep -qwE 'apparmor=0|security=none' /proc/cmdline && lifted="$lifted /proc/cmdline"
if [ -z "$lifted" ]; then R userns_limit_is_not_lifted ok; else R userns_limit_is_not_lifted bad "turned off by: $lifted"; fi

miss=""
for b in bwrap xdg-dbus-proxy; do command -v "$b" >/dev/null || miss="$miss $b"; done
if [ -z "$miss" ]; then R sandbox_tools_are_there ok "$(bwrap --version 2>&1)"; else R sandbox_tools_are_there bad "missing:$miss"; fi

want_label=""
if [ "$v" = 1 ]; then
  want_label=pikko-browser
  if bwrap "${SBX[@]}" 2>/tmp/plain.err; then R plain_bwrap_is_refused bad "the live user's bwrap made a user namespace without the profile"
  else R plain_bwrap_is_refused ok "$(head -n 1 /tmp/plain.err)"; fi
  loaded() { sudo grep -q '^pikko-browser ' /sys/kernel/security/apparmor/profiles; }
  if [ "$parser" != there ]; then R profile_is_loaded bad "the limit is on but the image has no apparmor_parser"
  elif [ -e /etc/apparmor.d/pikko-browser ]; then
    if loaded; then R profile_is_loaded ok "shipped, loaded at boot"; else R profile_is_loaded bad "shipped, but not loaded at boot"; fi
  else
    base64 -d /tmp/pikko-browser.profile.b64 | sudo tee /etc/apparmor.d/pikko-browser >/dev/null
    if sudo apparmor_parser -r -T -W /etc/apparmor.d/pikko-browser 2>/tmp/aa.err && loaded; then
      R profile_is_loaded ok "repository copy (stub pikko-apps), loaded as postinst does"
    else R profile_is_loaded bad "the image's apparmor_parser: $(cat /tmp/aa.err)"; fi
  fi
else
  R plain_bwrap_is_refused ok "not checked: the limit is off in this image"
  R profile_is_loaded ok "not checked: the limit is off in this image$([ "$parser" = missing ] && echo ', which has no AppArmor userspace to load profiles')"
fi

if [ -e /usr/bin/pikko-browser ] && dpkg-query -L pikko-apps 2>/dev/null | grep -qx /usr/bin/pikko-browser; then
  # The real browser: its own check, as an ordinary user under a headless labwc.
  export XDG_RUNTIME_DIR="$(mktemp -d)" WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 GDK_BACKEND=wayland
  labwc >"$XDG_RUNTIME_DIR/labwc.log" 2>&1 &
  lpid=$!
  i=0; while [ ! -S "$XDG_RUNTIME_DIR/wayland-0" ] && [ "$i" -lt 300 ]; do sleep 0.2; i=$((i + 1)); done
  out="$(WAYLAND_DISPLAY=wayland-0 timeout 300 dbus-run-session -- pikko-browser --doctor --json 2>/tmp/doctor.err)"; rc=$?
  kill "$lpid" 2>/dev/null
  if [ "$rc" = 0 ] && printf '%s' "$out" | grep -q '"sandbox":"on"'; then R browser_path_gets_the_sandbox ok "--doctor: $out"
  else R browser_path_gets_the_sandbox bad "--doctor exit $rc: $out $(tail -n 3 /tmp/doctor.err)"; fi
else
  # The stub pikko-apps has no browser: a shell started as /usr/bin/pikko-browser stands in for
  # it (in the live session's memory only). The profile attaches by that path, and WebKit
  # starts bwrap from the browser's own process just as this shell does.
  sudo cp /bin/bash /usr/bin/pikko-browser
  out="$(/usr/bin/pikko-browser -c 'f=/proc/self/attr/apparmor/current; [ -r $f ] || f=/proc/self/attr/current; read -r l <$f; echo "label=$l"; bwrap "$@" && echo bwrap=ok' sh "${SBX[@]}" 2>&1)"
  sudo rm -f /usr/bin/pikko-browser
  if printf '%s' "$out" | grep -q "^label=$want_label" && printf '%s' "$out" | grep -qx 'bwrap=ok'; then
    R browser_path_gets_the_sandbox ok "$out"
  else R browser_path_gets_the_sandbox bad "$out"; fi
fi

plugin="$(ls /usr/lib/*/gstreamer-1.0/libgstlibav.so 2>/dev/null | head -n 1)"
dec="$(python3 - <<'PY' 2>&1
import ctypes, ctypes.util, sys
n = ctypes.util.find_library("avcodec")
if not n:
    print("no libavcodec"); sys.exit(1)
lib = ctypes.CDLL(n)
f = lib.avcodec_find_decoder_by_name
f.restype, f.argtypes = ctypes.c_void_p, [ctypes.c_char_p]
miss = [c for c in ("h264", "aac") if not f(c.encode())]
print(n + (" lacks " + ",".join(miss) if miss else ": h264 and aac"))
sys.exit(1 if miss else 0)
PY
)"; drc=$?
ver="$(dpkg-query -W -f '${Version}' gstreamer1.0-libav 2>/dev/null || echo none)"
if [ -n "$plugin" ] && [ "$drc" = 0 ]; then R video_decoders_are_there ok "gstreamer1.0-libav $ver, $plugin, $dec"
else R video_decoders_are_there bad "gstreamer1.0-libav $ver, plugin '${plugin:-none}', $dec"; fi
printf '%sTEST-END\n' "$P"
EOF
}

export QEMU_OUT="$W/qemu-sandbox" QEMU_SMP="${QEMU_SMP:-2}" QEMU_USB_SNAPSHOT=1
# shellcheck source=os/docker/qemu.sh
. "$OS/docker/qemu.sh"
rm -rf "$QEMU_OUT"
trap 'qemu_stop' EXIT
SERIAL="$QEMU_OUT/serial-sandbox.log"

key() { _qmp "{\"execute\":\"send-key\",\"arguments\":{\"keys\":[{\"type\":\"qcode\",\"data\":\"$1\"}]}}" >/dev/null; }
serial_tail() { tr -d '\r' <"$SERIAL" 2>/dev/null | tail -c 400; }

qemu_start --name sandbox --secureboot --mem 4096 --usb-disk "$ISO" || { bad boot "QEMU did not start"; img_done t_browser_sandbox; exit 1; }
t0="$(date +%s)"
# The boot test's way through GRUB to the serial-console entry (t_boot.sh says why).
GRACE="${T_BOOT_GRUB_WAIT:-90}"
while [ $(($(date +%s) - t0)) -lt "$GRACE" ]; do key up; sleep 2; done
for k in end ret end ret; do key "$k"; sleep 2; done

qemu_serial_wait 'PIKKO LIVE READY' "${T_BOOT_TIMEOUT:-1500}" || {
  tail -n 40 "$SERIAL" >&2
  bad boot "PIKKO LIVE READY never appeared on serial"
  img_done t_browser_sandbox
  exit 1
}
log "live after $(($(date +%s) - t0)) s; signing in on the serial console as the live user"
# The live user has no password (t_memory.sh does the same); an empty answer covers a prompt.
sleep 20
qemu_serial_send ""
sleep 2
if serial_tail | grep -q 'login: *$'; then
  qemu_serial_send "pikko"
  for _ in $(seq 1 20); do
    serial_tail | grep -qiE 'password: *$' && { qemu_serial_send ""; break; }
    serial_tail | grep -qE '[$#] *$' && break
    sleep 1
  done
fi
for _ in $(seq 1 30); do serial_tail | grep -qE '[$#] *$' && break; sleep 1; done
serial_tail | grep -qE '[$#] *$' || { tail -n 20 "$SERIAL" >&2; bad boot "no shell prompt on the serial console"; img_done t_browser_sandbox; exit 1; }

# Short lines only (a console line holds about 4 KB): the script and the profile go over in
# base64 pieces, then run once.
send_file() { # NAME (stdin: the file)
  local b64 i
  b64="$(base64 -w0)"
  qemu_serial_send "rm -f /tmp/$1"
  for ((i = 0; i < ${#b64}; i += 400)); do
    qemu_serial_send "printf %s '${b64:i:400}' >>/tmp/$1"
    sleep 0.3
  done
}
qemu_serial_send "stty -echo"
sleep 1
send_file pikko-browser.profile.b64 <"$PROFILE"
vm_script | send_file sandbox-test.sh.b64
qemu_serial_send "base64 -d /tmp/sandbox-test.sh.b64 >/tmp/sandbox-test.sh && bash /tmp/sandbox-test.sh"

qemu_serial_wait 'SANDBOXTEST-END' "${T_SANDBOX_TIMEOUT:-600}" || { tail -n 30 "$SERIAL" >&2; bad run "the checks in the live session never finished"; }
while read -r _ name verdict detail; do
  case "$verdict" in
    ok) ok "$name" "$detail" ;;
    *) bad "$name" "$detail" ;;
  esac
done < <(tr -d '\r' <"$SERIAL" | grep -ao 'SANDBOXTEST [a-z_]* .*')
for name in apparmor_state userns_limit_is_not_lifted sandbox_tools_are_there plain_bwrap_is_refused profile_is_loaded \
  browser_path_gets_the_sandbox video_decoders_are_there; do
  tr -d '\r' <"$SERIAL" | grep -aq "SANDBOXTEST $name " || bad "$name" "no result from the live session"
done
img_done t_browser_sandbox
