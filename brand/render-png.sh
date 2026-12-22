#!/usr/bin/env bash
# Draws every picture of the logo again from brand/*.svg: brand/png, the boot
# menu's, the installer's and the README's. Also the start-up screen's password box. Needs rsvg-convert (librsvg2-bin).
set -euo pipefail
cd "$(dirname "$0")/.."
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cat >"$work/fonts.conf" <<CONF
<?xml version="1.0"?><fontconfig><dir>$PWD/desktop/fonts/unbounded</dir><cachedir>$work/cache</cachedir></fontconfig>
CONF
# PANGOCAIRO_BACKEND=fc makes a Mac look fonts up through fontconfig too.
draw() { # SVG WIDTH HEIGHT PNG
  FONTCONFIG_FILE="$work/fonts.conf" PANGOCAIRO_BACKEND=fc rsvg-convert -w "$2" -h "$3" -o "$4" "brand/$1.svg"
}
# Small, the heart closes up, so it is drawn larger (as Logo.tsx does at 32 px and under).
sed 's/scale(1.5)/scale(1.8)/' brand/plutos-app-icon.svg >"$work/small-icon.svg"
sed 's/scale(1.5)/scale(1.8)/' brand/plutos-mark-on-dark.svg >"$work/small-mark.svg"
for n in 1024 512 256 128 64; do draw plutos-app-icon "$n" "$n" "brand/png/plutos-app-icon-$n.png"; done
for n in 32 16; do rsvg-convert -w "$n" -h "$n" -o "brand/png/plutos-app-icon-$n.png" "$work/small-icon.svg"; done
draw plutos-mark 512 512 brand/png/plutos-mark-512.png
draw plutos-mark-on-dark 512 512 brand/png/plutos-mark-on-dark-512.png
for on in dark light; do
  draw "plutos-lockup-on-$on" 1040 240 "brand/png/plutos-lockup-on-$on.png"
  cp "brand/png/plutos-lockup-on-$on.png" "brand/images/logo-on-$on.png"
done
draw plutos-mark-on-dark 192 192 os/grub/pikko/logo.png
rsvg-convert -w 32 -h 32 -o os/grub/pikko/icons/pikko.png "$work/small-mark.svg"
draw plutos-mark-on-dark 128 128 os/calamares/branding/pikko/logo.png
printf '%s' '<svg xmlns="http://www.w3.org/2000/svg" width="400" height="56"><rect x="1" y="1" width="398" height="54" rx="12" fill="#181C24" stroke="#6B7485" stroke-width="2"/></svg>' |
  rsvg-convert -o os/plymouth/pikko/box.png
