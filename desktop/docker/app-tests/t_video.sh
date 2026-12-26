#!/usr/bin/env bash
# App test: the Video player and films made here, with only the GStreamer plugins its package needs.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=apphost.sh
. desktop/docker/app-tests/apphost.sh
W="$(mktemp -d /tmp/pikko-video-test.XXXXXX)"
trap 'rig_down; rm -rf "$W"' EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/video/index.html" ]; then
  echo "t_video: the UI build has no video page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

film() { # FILE COLOUR: three minutes of one colour and no noise
  gst-launch-1.0 -q videotestsrc num-buffers=1800 pattern=solid-color foreground-color="0xff$2" \
    ! video/x-raw,width=320,height=180,framerate=10/1 ! vp8enc deadline=1 keyframe-max-dist=10 ! queue ! mux. \
    audiotestsrc wave=silence samplesperbuffer=4800 num-buffers=1800 ! audio/x-raw,rate=48000 ! opusenc ! queue ! mux. \
    webmmux name=mux ! filesink location="$1"
}
GOA="$W/Goa trip.webm"
PORT="$W/Harbour.webm"
film "$GOA" 2060C0
BLUE=396FC7 # that, once GTK has turned the film's colours into the screen's
film "$PORT" 20A040
printf '1\n00:00:00,000 --> 00:03:00,000\n<i>Hello</i> from <b>Goa</b>\n' >"$W/Goa trip.en.srt"
gst-launch-1.0 -q videotestsrc num-buffers=20 ! video/x-raw,width=320,height=180 ! openh264enc ! h264parse \
  ! mp4mux ! filesink location="$W/Phone.mp4"
echo "just a page of text" >"$W/Notes.webm"

mkdir "$W/plugins"
for p in libgstreamer1.0-0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pipewire gstreamer1.0-gtk4; do
  dpkg -L "$p" | grep '/gstreamer-1.0/.*\.so$' | xargs -I{} ln -s {} "$W/plugins/"
done
export GST_PLUGIN_SYSTEM_PATH_1_0="$W/plugins" GST_REGISTRY_1_0="$W/registry.bin"
export PIKKO_TEST_PICK="$PORT"

# The launcher entry and the default apps, as the package has them.
export XDG_DATA_HOME="$W/data" PATH="$PWD/desktop/target/debug:$PATH"
mkdir -p "$XDG_DATA_HOME/applications"
cp desktop/apps/data/org.pikkoos.Video.desktop desktop/apps/data/pikko-mimeapps.list "$XDG_DATA_HOME/applications/"
update-desktop-database "$XDG_DATA_HOME/applications"
rig_assert_eq "$(desktop-file-validate desktop/apps/data/org.pikkoos.Video.desktop 2>&1)" "" "the launcher entry is sound"
double_click() { XDG_CURRENT_DESKTOP=Pikko gio open "$1"; } # as Files does

rig_up
PIKKO_IDLE_TEST=8,600 shell_start

names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    yield n["role"] + ":" + (n["name"] or n["text"])
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { names | grep -q -- "$1"; }
state() { app_call_as video '{"id":2,"body":{"call":"video_state"}}'; }
# A Python expression over the player's state `v`.
video() { json_get "$(state)" "(lambda v: ($1))(j[\"ok\"])"; }
is() { [ "$(video "$1")" = "${2:-True}" ]; }
media() { playerctl -p pikko-video "$@"; }
fail() {
  cat "$RIG_OUT/app-video.log" >&2
  names >&2 || true
  state >&2 || true
  rig_shot video-failed || true
  rig_assert_eq "it doesn't" "it does" "$1"
}
expect() { rig_wait "$1" "$2" || fail "$3"; }
# Whether the pixel at X Y of the screen is RRGGBB, give or take a shade.
lit() {
  rig_shot video-now
  python3 -c 'import sys
a, b = (bytes.fromhex(v.lstrip("#")) for v in sys.argv[1:])
sys.exit(any(abs(x - y) > 8 for x, y in zip(a, b)))' "$(rig_pixel video-now "$1" "$2")" "$3"
}

APP_PAGE="" app_start video "$GOA"
expect 'shows "^button:Pause$" && shows "^label:Hello from Goa$"' 60 "a film opens and plays, with its subtitles as plain text"
rig_assert_eq "$(json_get "$(state)" 'j["err"]')" None "the page may ask how the film stands"
rig_assert_eq "$(video 'v["status"], v["name"], v["can_seek"], v["subtitles"], v["track"], v["words"]')" \
  "('playing', 'Goa trip.webm', True, ['English'], 0, None)" "how the film stands"
is '179000 < v["length"] < 181000' || fail "its length"
rig_assert_eq "$(app_title)" "Goa trip.webm" "the window is called after it"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
rig_shot video-window

rig_key f
expect 'is "v[\"full_screen\"]"' 10 "F fills the screen"
# The film is 16:9 and the screen 16:10, so there is black over and under it.
expect 'lit 720 300 "$BLUE" && lit 720 10 000000' 20 "the film's picture is on the screen"
rig_shot video-full
expect 'lit 20 890 000000 && lit 720 850 "$BLUE"' 15 "the controls go, and the subtitles come down on the picture"
expect 'shows "^button:Pause$"' 5 "a screen reader still finds the controls"
expect 'shows "^label:Hello from Goa$"' 5 "the subtitles stay"
rig_shot video-alone
rig_key shift
expect 'lit 20 890 0E1116' 10 "the controls come back on a key"

rig_key XF86AudioPlay
expect 'is "v[\"status\"]" paused' 10 "the play key of a keyboard pauses"
rig_key XF86AudioPlay
expect 'is "v[\"status\"]" playing' 10 "and plays"

touched="$(video 'v["at"]')"
expect "is 'v[\"at\"] > $touched + 11000'" 40 "the film plays on"
rig_assert_eq "$(shell_json 's["idle"]')" active "the screen stays on while a film plays"
rig_key space
expect 'is "v[\"status\"]" paused' 10 "Space pauses"
rig_assert_eq "$(media status)" Paused "the media controls know"
expect '[ "$(shell_json "s[\"idle\"]")" = screen_off ]' 25 "the screen goes off once it is paused"
rig_key shift
expect '[ "$(shell_json "s[\"idle\"]")" = active ]' 10 "a key turns the screen on"

gsettings set org.gnome.desktop.a11y.interface high-contrast true
expect 'lit 68 866 F2F4F8' 10 "high contrast draws a line around the controls"
rig_shot video-contrast
gsettings set org.gnome.desktop.a11y.interface high-contrast false

media position 30
expect 'is "30000 <= v[\"at\"] < 31000"' 10 "the media controls move the film"
rig_key Right
expect 'is "40000 <= v[\"at\"] < 41000"' 10 "the Right key moves it 10 seconds on"
rig_key Left
rig_key m
rig_key Down
rig_key plus
expect 'is "(v[\"volume\"], v[\"muted\"], v[\"speed\"])" "(95, False, 125)"' 10 "volume and speed"
rig_assert_eq "$(media metadata title)" "Goa trip.webm" "its name in the media controls"
media play
expect 'is "v[\"status\"] == \"playing\" and v[\"at\"] > 31000"' 10 "the media controls play it"

app_action hidden true
expect '[ "$(app_json "s[\"windows\"][0][\"has_view\"]")" = False ]' 30 "the page goes when the window is hidden"
rig_assert_eq "$(media status)" Playing "the film plays on without it"
app_action hidden false
expect 'shows "^button:Pause$"' 30 "the page comes back"
rig_key Escape
expect 'is "v[\"full_screen\"]" False' 10 "Esc leaves full screen"

rig_key space
expect 'is "v[\"status\"]" paused' 10 "it pauses again"
stopped="$(video 'v["at"]')"
rig_key ctrl+o
expect 'is "(v[\"status\"], v[\"name\"], v[\"subtitles\"], v[\"resumed\"])" "('"'playing', 'Harbour.webm', [], None"')"' 20 "Open… plays the file that was chosen"
double_click "$GOA"
expect 'is "v[\"name\"] == \"Goa trip.webm\" and v[\"status\"] == \"playing\""' 20 "a double click on a film plays it in the same window"
is "abs(v['resumed'] - $stopped) < 1000" || fail "it carries on where it was stopped"
expect 'shows "Carrying on from 0:"' 10 "it says so"
rig_shot video-resumed
is "v['speed'] == 100 and v['volume'] == 95" || fail "the usual speed, and the volume as it was"
rig_key Home
expect 'is "v[\"resumed\"] is None and v[\"at\"] < 5000"' 10 "Home starts it from the beginning"

media position 30
expect 'is "v[\"at\"] >= 30000"' 10 "on to the middle again"
app_call_as video '{"id":3,"body":{"call":"app_request_close"}}' >/dev/null
rig_wait '! rig_bus_has session org.pikkoos.Video' 20 || fail "it closes"
gsettings set org.gnome.desktop.interface text-scaling-factor 1.5
APP_PAGE="" app_start video "$GOA"
expect 'is "v[\"status\"] == \"playing\" and v[\"resumed\"] >= 30000"' 40 "it is remembered after the app was closed"
expect 'rig_key shift && lit 244 520 0E1116' 20 "larger text makes the controls larger"
rig_shot video-larger
rig_mem "$APP_PID" >"$RIG_OUT/video-memory-kb.txt"

for other in notes files music; do
  reply="$(app_call_as "$other" '{"id":4,"body":{"call":"video_state"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use the player's calls"
done
rig_key shift
python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Pause" --require "push button:Full screen" --require "slider:Place in the video" \
  --require "slider:Volume" --require "combo box:Subtitles" --require "combo box:Speed"

double_click "$W/Phone.mp4"
expect 'shows "This video can.t play here" && ! shows "^button:Get VLC$"' 20 "a film in H.264 says so, and offers no other player"
is '"H.264" in v["words"]["detail"]' || fail "it names the format"
rig_shot video-h264
"$APP_BIN" video "$W/Notes.webm"
expect 'shows "This doesn.t look like a video"' 20 "a text file isn't a video"

echo "video ok"
