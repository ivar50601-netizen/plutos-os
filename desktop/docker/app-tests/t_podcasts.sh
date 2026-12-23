#!/usr/bin/env bash
# App test: Podcasts' own page and backend, with a made-up show on a server of the rig.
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
WEB="$(mktemp -d /tmp/pikko-podcasts-test.XXXXXX)"
trap 'rig_down; rm -rf "$WEB"' EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/podcasts/index.html" ]; then
  echo "t_podcasts: the UI build has no podcasts page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
shell_start
export XDG_DATA_HOME="$RIG_RUNTIME/data" XDG_CACHE_HOME="$RIG_RUNTIME/cache" PIKKO_MUSIC_SINK=fake
export PIKKO_TEST_METERED="$RIG_RUNTIME/metered"

# ---- a show, and its server

gst-launch-1.0 -q audiotestsrc num-buffers=5200 ! audio/x-raw,rate=44100 ! lamemp3enc ! filesink location="$WEB/rye.mp3"
cp desktop/session/data/wallpapers/sunrise.jpg "$WEB/show.jpg"
rig_spawn python3 desktop/docker/rig/podcast_server.py "$WEB"
SERVER=$RIG_LAST_PID
rig_wait '[ -s "$WEB/port" ]' 10 || rig_assert_eq "no port" "a port" "the show's server is up"
SHOW="http://127.0.0.1:$(cat "$WEB/port")"
asked() { grep -c -- "$1" "$WEB/asked" || true; }

names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    if n["name"]:
        yield n["role"] + ":" + n["name"]
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { names | grep -q -- "$1"; }
page() { # NAME SECONDS WHY
  rig_wait "shows '$1'" "$2" || {
    cat "$RIG_OUT/app-podcasts.log" "$WEB/asked" >&2
    names >&2 || true
    rig_assert_eq "not there" "$1" "$3"
  }
}
call() { # NAME [ARGS]
  app_call_as podcasts "{\"id\":2,\"body\":{\"call\":\"podcasts_$1\"${2:+,\"args\":$2}}}"
}
got() { # REPLY EXPR WANT WHY
  rig_assert_eq "$(json_get "$1" 'j["err"]')" None "$4, without an error"
  rig_assert_eq "$(json_get "$1" "$2")" "$3" "$4"
}
player() { json_get "$(call state)" "j[\"ok\"][\"player\"][\"$1\"]"; }

# ---- following it

APP_PAGE="" app_start podcasts
page "^heading:Add a show$" 60 "the page asks for a show"
reply="$(call follow "{\"address\":\"$SHOW/nothing\"}")"
[[ "$(json_get "$reply" 'j["err"]')" == *"nothing at that address"* ]] ||
  rig_assert_eq "$reply" "nothing at that address" "an address with no show is said"
follow() {
  rig_key ctrl+n
  rig_key ctrl+a
  rig_type "$1"
  rig_key Return
}
# The page may not hear the first keys yet.
rig_wait 'follow "$SHOW/feed"; rig_wait "shows \"^heading:Bread at home$\"" 5' 40 ||
  page "^heading:Bread at home$" 1 "the show is followed"
page "^button:All about rye$" 10 "a title is shown without its markup"

state="$(call state)"
got "$state" '[s["name"] for s in j["ok"]["shows"]]' "['Bread at home']" "one show"
ID="$(json_get "$state" 'j["ok"]["shows"][0]["id"]')"
got "$(call list "{\"which\":{\"show\":\"$ID\"},\"many\":10}")" '[(e["title"], e["length_s"]) for e in j["ok"]["episodes"]]' \
  "[('All about rye', 120), ('A cold oven', None), ('A slow loaf', None)]" "its episodes, newest first"
rig_wait 'ls "$XDG_CACHE_HOME"/pikko/podcasts/art/*.jpg' 20 || rig_assert_eq "none" "a picture" "the show's picture is kept"
rig_assert_eq "$(python3 -c 'import sys; from PIL import Image; print(max(Image.open(sys.argv[1]).size))' "$XDG_CACHE_HOME"/pikko/podcasts/art/*.jpg)" 320 "the picture is made small"

# ---- playing

keys() { playerctl -p pikko-podcasts "$@"; }
is() { [ "$(keys status)" = "$1" ]; }
got "$(call play "{\"show\":\"$ID\",\"episode\":\"rye\"}")" 'j["ok"]' None "an episode is played"
rig_wait 'is Playing && [ "$(player play)" = playing ]' 30 || {
  cat "$RIG_OUT/app-podcasts.log" "$WEB/asked" >&2
  rig_assert_eq "$(player problem)" "it plays" "the episode is heard"
}
rig_assert_eq "$(keys metadata title)" "All about rye" "the media keys know its title"
rig_assert_eq "$(keys metadata artist)" "Bread at home" "and its show"
keys pause
rig_wait 'is Paused' 5 || rig_assert_eq "$(keys status)" Paused "a media key holds it"
rig_assert_eq "$(player play)" paused "the page knows it is held"
keys play
rig_wait 'is Playing' 5 || rig_assert_eq "$(keys status)" Playing "a media key goes on"
keys position 60
rig_wait '[ "$(player position_s)" -ge 60 ]' 20 || rig_assert_eq "$(player position_s)" "60 or more" "it goes to a place"
got "$(call speed '{"percent":200}')" 'j["ok"]' None "twice as fast"
rig_wait '[ "$(player position_s)" -ge 64 ]' 20 || rig_assert_eq "$(player position_s)" "64 or more" "it goes on from there"
rig_assert_eq "$(busctl --user get-property org.mpris.MediaPlayer2.pikko-podcasts /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player Rate)" "d 2" "its speed on the bus"

# ---- the place is kept

page "^button:Pause$" 10 "the page's player is there"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Add a show" --require "push button:Pause" --require "push button:Forward 30 seconds"
app_call_as podcasts '{"id":3,"body":{"call":"app_request_close"}}' >/dev/null
rig_wait '! kill -0 "$APP_PID"' 15 || rig_assert_eq "alive" "gone" "closing the only window ends Podcasts"
rig_assert_eq "$(asked "GET /feed")" 1 "the show was asked for once"

APP_PAGE="" app_start podcasts
page "^button:Play$" 60 "the page is back with its player"
rig_assert_eq "$(player play)" paused "the episode waits"
rig_assert_eq "$(player speed)" 200 "at the speed that was set"
[ "$(player position_s)" -ge 64 ] || rig_assert_eq "$(player position_s)" "64 or more" "at the place where it was left"
rig_assert_eq "$(asked "GET /feed")" 1 "the show isn't asked again so soon"
got "$(call resume)" 'j["ok"]' None "play goes on"
rig_wait '[ "$(player play)" = playing ] && [ "$(player position_s)" -ge 64 ]' 30 || rig_assert_eq "$(player problem)" "it plays" "it goes on where it was"

got "$(call play "{\"show\":\"$ID\",\"episode\":\"oven\"}")" 'j["ok"]' None "an episode that is gone is tried"
rig_wait 'player problem | grep -q "couldn.t be reached"' 20 || rig_assert_eq "$(player problem)" "couldn't be reached" "it says why it isn't heard"

# ---- episodes that lead elsewhere

reply="$(call follow "{\"address\":\"$SHOW/odd-feed\"}")"
got "$reply" 'j["ok"]["already"]' False "a show that moved is followed"
ODD="$(json_get "$reply" 'j["ok"]["show"]')"
got "$(call follow "{\"address\":\"$SHOW/odd\"}")" '(j["ok"]["show"], j["ok"]["already"])' "('$ODD', True)" "at the address where it is now"
odd() { # EPISODE WORDS WHY
  got "$(call play "{\"show\":\"$ODD\",\"episode\":\"$1\"}")" 'j["ok"]' None "$1 is tried"
  rig_wait "player problem | grep -q \"$2\"" 20 || rig_assert_eq "$(call state)" "$2" "$3"
}
got "$(call play "{\"show\":\"$ODD\",\"episode\":\"moved\"}")" 'j["ok"]' None "an episode that is elsewhere is played"
rig_wait '[ "$(player play)" = playing ]' 20 || rig_assert_eq "$(player problem)" "it plays" "it is found and heard"
odd away "isn.t secure" "one that leads out of https isn't opened"
odd list "can.t play this kind" "a list of addresses is no episode"
rig_assert_eq "$(asked stolen)" 0 "and none of them is asked for"

# ---- downloads

FILES="$XDG_DATA_HOME/pikko/podcasts/downloads"
SLOW="{\"show\":\"$ID\",\"episode\":\"slow\"}"
download() { json_get "$(call state)" "j[\"ok\"][\"downloads\"][0][\"$1\"]"; }
some() { # WHY
  rig_wait '[ "$(download done)" -gt 100000 ]' 20 || rig_assert_eq "$(call state)" "a part of it" "$1"
}
open_downloads() {
  rig_wait 'rig_key ctrl+f; rig_key Tab; rig_key Tab; rig_key Return; rig_wait "shows \"^heading:Downloads$\"" 3' 30 ||
    page "^heading:Downloads$" 1 "the list of downloads opens"
}
parts() { find "$FILES" -name '*.part' 2>/dev/null | wc -l; }

got "$(call download "$SLOW")" 'j["ok"]' None "an episode is downloaded"
some "a part of it is here"
open_downloads
page "^button:Cancel the download of A slow loaf$" 10 "the page shows the download"
got "$(call remove_download "$SLOW")" 'j["ok"]' None "the download is cancelled"
rig_assert_eq "$(json_get "$(call state)" 'j["ok"]["downloads"]')" "[]" "nothing waits any more"
rig_assert_eq "$(parts)" 0 "and nothing of it is left"

got "$(call download "$SLOW")" 'j["ok"]' None "it is downloaded again"
some "a part of it is here again"
app_call_as podcasts '{"id":3,"body":{"call":"app_request_close"}}' >/dev/null
rig_wait '! kill -0 "$APP_PID"' 15 || rig_assert_eq "alive" "gone" "Podcasts closes during a download"
rig_assert_eq "$(parts)" 1 "what came so far is kept"
before="$(asked "GET /slow.mp3")"
touch "$PIKKO_TEST_METERED"
APP_PAGE="" app_start podcasts
page "^button:Downloads$" 60 "the page is back"
open_downloads
page "^button:Download A slow loaf now$" 10 "the download waits, as it may cost money"
rig_assert_eq "$(download held)" True "and the app knows why"
rig_assert_eq "$(asked "GET /slow.mp3")" "$before" "nothing was fetched"
got "$(call download "$SLOW")" 'j["ok"]' None "the person wants it anyway"
page "^button:Cancel the download of A slow loaf$" 10 "it is fetched"
rig_wait 'asked "GET /slow.mp3 HTTP/1.1 bytes=[1-9]" | grep -qx 1' 20 || {
  cat "$WEB/asked" >&2
  rig_assert_eq "from the start" "from where it was" "the download goes on"
}
touch "$WEB/go"
rig_wait 'cmp "$WEB/rye.mp3" "$FILES"/*/*.mp3' 20 || rig_assert_eq "$(call state)" "whole" "the download is whole"
page "^button:Delete the download of A slow loaf$" 20 "the page knows it is here"
got "$(call state)" 'j["ok"]["space"]' "$(stat -c %s "$WEB/rye.mp3")" "the space it uses"
for episode in away list; do
  got "$(call download "{\"show\":\"$ODD\",\"episode\":\"$episode\"}")" 'j["ok"]' None "$episode is downloaded"
done
rig_wait '[[ "$(download problem)" == *"t secure"* ]]' 20 || rig_assert_eq "$(call state)" "isn't secure" "one that leads out of https isn't downloaded"
rig_wait '[ "$(json_get "$(call state)" "len(j[\"ok\"][\"downloads\"])")" = 1 ]' 20 || rig_assert_eq "$(call state)" "one" "the list is here"
odd list "can.t play this kind" "nor is it one when it is here"
rig_assert_eq "$(asked stolen)" 0 "and nothing in it is asked for"
for episode in away list; do
  got "$(call remove_download "{\"show\":\"$ODD\",\"episode\":\"$episode\"}")" 'j["ok"]' None "$episode is removed"
done
kill "$SERVER"
got "$(call play "$SLOW")" 'j["ok"]' None "the download is played"
rig_wait '[ "$(player play)" = playing ]' 20 || rig_assert_eq "$(player problem)" "it plays" "it is heard without the server"
got "$(call remove_download "$SLOW")" 'j["ok"]' None "the download is deleted"
rig_assert_eq "$(find "$FILES" -type f | wc -l)" 0 "its file is gone"

# ---- who may ask what

reply="$(app_call_as podcasts '{"id":4,"body":{"call":"agent_ask","args":{"text":"hi"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Podcasts"
for other in notes files calculator; do
  reply="$(app_call_as "$other" '{"id":5,"body":{"call":"podcasts_state"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use Podcasts' calls"
done

echo "podcasts ok"
