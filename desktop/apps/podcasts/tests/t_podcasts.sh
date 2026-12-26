#!/usr/bin/env bash
# App test: Podcasts, its own page and the real backend, against a local
# server that answers for https://podcasts.test (PIKKO_TEST_PODCASTS_SERVER,
# test builds only), playing into a silent clocked sink
# (PIKKO_TEST_PODCASTS_SINK=fake):
#   - the page is up, and opening it with no shows asks the server nothing;
#   - following an http address fetches it as https, and reads the show;
#     an address that isn't one is refused without going online;
#   - Play downloads the episode first, then plays it from the file, and the
#     position moves; with the server gone it still plays (offline);
#   - a list of shows comes in and goes out through the file chooser (a
#     test path in its place), and the list's file:// line is skipped;
#   - Podcasts may not call the agent, and other apps may not use its calls;
#   - atspi_check: every focusable node has a name and a role.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../../.."
# shellcheck source=../../../docker/rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../../../docker/session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../../../docker/app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/podcasts/index.html" ]; then
  echo "t_podcasts: the UI build has no podcasts page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
shell_start

SRV="$RIG_OUT/podcasts-server"
mkdir -p "$SRV"
python3 - "$SRV" <<'PY'
import struct, sys, wave
d = sys.argv[1]
with wave.open(f"{d}/ep1.wav", "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(8000)
    w.writeframes(b"".join(struct.pack("<h", (i % 40) * 200 - 4000) for i in range(8000 * 6)))
open(f"{d}/feed.xml", "w").write("""<?xml version="1.0"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel>
<title>Rig Radio</title><itunes:author>The rig</itunes:author><description>Test sounds.</description>
<item><guid>rig-1</guid><title>A short hum</title><pubDate>Wed, 24 Dec 2025 08:00:00 GMT</pubDate>
<itunes:duration>6</itunes:duration>
<enclosure url="https://podcasts.test/ep1.wav" type="audio/x-wav" length="96044"/></item>
</channel></rss>""")
open(f"{d}/list.opml", "w").write("""<?xml version="1.0"?><opml version="2.0"><body>
<outline text="Second show" type="rss" xmlUrl="https://podcasts.test/second.xml"/>
<outline text="Local" type="rss" xmlUrl="file:///etc/passwd"/>
</body></opml>""")
PY
PORT="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
rig_spawn python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$SRV" 2>"$RIG_OUT/podcasts-server.log"
SERVER_PID="$RIG_LAST_PID"
up() { python3 -c 'import sys, urllib.request; urllib.request.urlopen(sys.argv[1])' "http://127.0.0.1:$PORT/feed.xml" >/dev/null 2>&1; }
rig_wait 'up' 20 || rig_assert_eq "no server" "a server" "the test server is up"
: >"$RIG_OUT/podcasts-server.log"
asked() { grep -c '"GET ' "$RIG_OUT/podcasts-server.log" || true; }

export PIKKO_TEST_PODCASTS_SERVER="http://127.0.0.1:$PORT"
export PIKKO_TEST_PODCASTS_SINK=fake
export PIKKO_TEST_PODCASTS_LIST="$SRV/list.opml"
export PIKKO_TEST_PODCASTS_EXPORT="$RIG_OUT/exported.opml"
export XDG_DATA_HOME="$RIG_RUNTIME/podcasts-data"
mkdir -p "$XDG_DATA_HOME"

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

APP_PAGE="" app_start podcasts
rig_wait 'shows "^button:Follow a show…$" && shows "^button:Check now$"' 60 || {
  cat "$RIG_OUT/app-podcasts.log"
  names >&2 || true
  rig_assert_eq "no page" "the podcasts page" "the Podcasts page is up"
}
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
sleep 1
rig_assert_eq "$(asked)" 0 "opening with no shows asks nobody"

pc() { app_call_as podcasts "{\"id\":2,\"body\":$1}"; }

reply="$(pc '{"call":"podcasts_follow","args":{"address":"ftp://podcasts.test/feed.xml"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"].startswith("This address isn'"'"'t secure")')" True "a non-web address is refused"
rig_assert_eq "$(asked)" 0 "and nothing went online"

reply="$(pc '{"call":"podcasts_follow","args":{"address":"http://podcasts.test/feed.xml"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "following works"
SHOW="$(json_get "$reply" 'j["ok"]["show"]')"
rig_assert_eq "$(grep -c 'GET /feed.xml' "$RIG_OUT/podcasts-server.log")" 1 "the feed was fetched once"

view="$(pc '{"call":"podcasts_view"}')"
rig_assert_eq "$(json_get "$view" 'j["ok"]["shows"][0]["name"], j["ok"]["shows"][0]["author"]')" "('Rig Radio', 'The rig')" "the show was read"

reply="$(pc '{"call":"podcasts_check"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["checked"]')" 0 "a show just checked isn't asked again"

reply="$(pc "{\"call\":\"podcasts_play\",\"args\":{\"show\":\"$SHOW\",\"episode\":\"rig-1\"}}")"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["downloading"]')" True "Play downloads first"
rig_assert_eq "$(grep -c 'GET /ep1.wav' "$RIG_OUT/podcasts-server.log")" 1 "the episode was downloaded"
rig_assert_eq "$(find "$XDG_DATA_HOME/plutos/podcasts/downloads" -name '*.wav' | wc -l)" 1 "into the downloads folder"
now() { pc '{"call":"podcasts_now"}'; }
playing() { json_get "$(now)" '(j["ok"]["playing"] or {}).get("title")'; }
moved() { [ "$(json_get "$(now)" '(j["ok"]["playing"] or {}).get("position", 0) >= 1')" = True ]; }
rig_wait '[ "$(playing)" = "A short hum" ]' 20 || rig_assert_eq "$(now)" "playing A short hum" "it plays"
rig_wait 'moved' 20 || rig_assert_eq "$(now)" "a position past 1 s" "the position moves"
pc '{"call":"podcasts_pause"}' >/dev/null

kill "$SERVER_PID" 2>/dev/null || true
reply="$(pc "{\"call\":\"podcasts_play\",\"args\":{\"show\":\"$SHOW\",\"episode\":\"rig-1\"}}")"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["downloading"]')" False "offline, it plays the download"
rig_assert_eq "$(playing)" "A short hum" "and it is playing"
pc '{"call":"podcasts_pause"}' >/dev/null

reply="$(pc '{"call":"podcasts_import"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]')" "{'added': 1, 'already': 0, 'skipped': 1}" "a list comes in, without its file:// line"
reply="$(pc '{"call":"podcasts_export"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]')" True "the list goes out"
rig_assert_eq "$(grep -c 'https://podcasts.test/second.xml' "$RIG_OUT/exported.opml")" 1 "with the shows' addresses"

reply="$(pc '{"call":"agent_ask","args":{"text":"hi"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Podcasts"
for other in notes files monitor; do
  reply="$(app_call_as "$other" '{"id":4,"body":{"call":"podcasts_view"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use Podcasts' calls"
done

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Follow a show…"

echo "podcasts ok"
