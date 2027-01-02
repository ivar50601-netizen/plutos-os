#!/usr/bin/env bash
# App test: Voice recorder, its own page and the real backend, with a test
# tone in place of the microphone (PIKKO_TEST_RECORDER_SOURCE, test builds
# only) and a file in place of the portal's permission store:
#   - the page is up and asks for the microphone first;
#   - nothing records before the yes;
#   - after it, a recording is made through GStreamer: an Ogg Opus file in
#     the Recordings folder, with a length;
#   - it plays, is renamed and goes to the Trash;
#   - killed while recording, the next start names what was recorded
#     "(recovered)", and it is a sound file;
#   - other apps may not use its calls, and it may not use theirs;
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

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/recorder/index.html" ]; then
  echo "t_recorder: the UI build has no recorder page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
# The recordings, the home and the Trash on one file system, as on a computer:
# the Trash only takes a file from the home's own disk.
export HOME="$RIG_RUNTIME/home"
export XDG_DATA_HOME="$HOME/.local/share"
DIR="$HOME/Recordings"
mkdir -p "$DIR" "$XDG_DATA_HOME"
shell_start

export PIKKO_TEST_RECORDER_SOURCE=1
export PIKKO_TEST_RECORDER_DIR="$DIR"
export PIKKO_TEST_RECORDER_CONSENT="$RIG_OUT/recorder-consent"
rm -f "$PIKKO_TEST_RECORDER_CONSENT"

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

say() { app_call_as recorder "{\"id\":$1,\"body\":$2}"; }
err() { json_get "$1" 'j["err"]'; }

APP_PAGE="" app_start recorder
rig_wait 'shows "^button:Allow$" && shows "^button:Record$"' 60 || {
  cat "$RIG_OUT/app-recorder.log"
  names >&2 || true
  rig_assert_eq "no page" "the recorder's page" "the recorder's own page is up, asking first"
}
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

reply="$(say 2 '{"call":"recorder_view"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["consent"]')" "ask" "not asked yet"
rig_assert_eq "$(json_get "$reply" '[m["name"] for m in j["ok"]["microphones"]]')" "['Test sound']" "the test microphone"
rig_assert_eq "$(err "$(say 3 '{"call":"recorder_start"}')")" \
  "Voice recorder may not use the microphone. Allow it here, or in Settings, Apps." "no recording before the yes"
rig_assert_eq "$(find "$DIR" -type f | wc -l)" 0 "nothing written"

rig_assert_eq "$(err "$(say 4 '{"call":"recorder_allow","args":{"allow":true}}')")" None "the yes is kept"
rig_assert_eq "$(cat "$PIKKO_TEST_RECORDER_CONSENT")" yes "where the permission store would keep it"
rig_assert_eq "$(err "$(say 5 '{"call":"recorder_start"}')")" None "recording"
rig_wait '[ -s "$DIR/.Recording 1.ogg.part" ]' 10 || rig_assert_eq "none" "a part file" "pages reach the file while recording"
sleep 3
reply="$(say 6 '{"call":"recorder_stop"}')"
rig_assert_eq "$(err "$reply")" None "stopped"
rig_assert_eq "$(json_get "$reply" '[r["name"] for r in j["ok"]["recordings"]]')" "['Recording 1']" "saved as Recording 1"
# What the file holds, for a failure: its size, the Opus pre-skip and each
# page's granule position (48 kHz samples).
ogg_pages() {
  python3 - "$1" <<'PY'
import struct, sys
d = open(sys.argv[1], "rb").read()
i, out = 0, []
while (i := d.find(b"OggS", i)) >= 0 and i + 27 <= len(d):
    gp, segs = struct.unpack_from("<q", d, i + 6)[0], d[i + 26]
    size = sum(d[i + 27 : i + 27 + segs])
    body = d[i + 27 + segs : i + 27 + segs + size]
    if body.startswith(b"OpusHead"):
        out.append("preskip=%d" % struct.unpack_from("<H", body, 10)[0])
    out.append(str(gp))
    i += 27 + segs + size
print(len(d), "bytes;", " ".join(out[:4]), "...", " ".join(out[-3:]), "(%d pages)" % (len(out) - 1))
PY
}
echo "t_recorder: $(ogg_pages "$DIR/Recording 1.ogg"); the app says $(json_get "$reply" 'j["ok"]["recordings"][0]')" >&2
rig_assert_eq "$(json_get "$reply" 'j["ok"]["recordings"][0]["seconds"] >= 2')" True "it has a length"
rig_assert_eq "$(head -c 4 "$DIR/Recording 1.ogg")" OggS "an Ogg file"
rig_assert_eq "$(grep -c OpusHead "$DIR/Recording 1.ogg" || true)" 1 "with Opus sound"
rig_assert_eq "$([ -e "$DIR/.Recording 1.ogg.part" ] && echo left || echo gone)" gone "no part file left"

rig_assert_eq "$(err "$(say 7 '{"call":"recorder_play","args":{"name":"Recording 1"}}')")" None "it plays"
rig_wait '[ "$(json_get "$(say 8 "{\"call\":\"recorder_view\"}")" "(j[\"ok\"][\"playing\"] or {}).get(\"seconds\", 0) >= 1")" = True ]' 10 ||
  rig_assert_eq "no" "a position" "the player moves on"
rig_assert_eq "$(err "$(say 9 '{"call":"recorder_play_stop"}')")" None "stopped playing"

reply="$(say 10 '{"call":"recorder_rename","args":{"name":"Recording 1","to":"Idea"}}')"
rig_assert_eq "$(json_get "$reply" '[r["name"] for r in j["ok"]["recordings"]]')" "['Idea']" "renamed"
rig_assert_eq "$(err "$(say 11 '{"call":"recorder_rename","args":{"name":"Idea","to":"../Idea"}}')")" \
  "A name can't start with a dot or have / in it." "a name can't leave the folder"
rig_assert_eq "$(err "$(say 12 '{"call":"recorder_delete","args":{"name":"Idea"}}')")" None "deleted"
rig_assert_eq "$([ -e "$DIR/Idea.ogg" ] && echo here || echo gone)" gone "out of the folder"
rig_assert_eq "$(find "$XDG_DATA_HOME/Trash/files" -name 'Idea*.ogg' | wc -l)" 1 "into the Trash"

for other in notes monitor; do
  rig_assert_eq "$(err "$(app_call_as "$other" '{"id":13,"body":{"call":"recorder_view"}}')")" \
    "This app can't do that." "$other may not use the recorder's calls"
done
rig_assert_eq "$(err "$(say 14 '{"call":"agent_ask","args":{"text":"hi"}}')")" "This app can't do that." "the recorder may not call the agent"

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input --require "push button:Record"

# A crash while recording: what reached the file is kept and named.
rig_assert_eq "$(err "$(say 15 '{"call":"recorder_start"}')")" None "recording again"
sleep 3
kill -9 "$APP_PID"
rig_wait '! kill -0 "$APP_PID" 2>/dev/null' 10
rig_assert_eq "$(find "$DIR" -name '.*.part' | wc -l)" 1 "the crash left a part file"
APP_PAGE="" app_start recorder
reply="$(say 16 '{"call":"recorder_view"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["recovered"]')" "['Recording 1 (recovered)']" "named at the next start"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["recordings"][0]["seconds"] >= 1')" True "and it is sound that plays"
rig_assert_eq "$(find "$DIR" -name '.*.part' | wc -l)" 0 "no part file left"

echo "recorder ok"
