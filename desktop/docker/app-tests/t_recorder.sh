#!/usr/bin/env bash
# App test: Voice recorder, its own page and the real backend, with a tone for a microphone.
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
trap rig_down EXIT
export PIKKO_HIDE_AFTER_S=2

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/recorder/index.html" ]; then
  echo "t_recorder: the UI build has no recorder page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

# labwc with the keys that are shipped.
LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
cp -R desktop/session/data/labwc/. "$LABWC_DIR/"
rig_up --labwc-config "$LABWC_DIR"
export HOME="$RIG_RUNTIME/home"
export XDG_DATA_HOME="$HOME/.local/share"
BIN="$XDG_DATA_HOME/Trash/files"
FOLDER="$HOME/Music/Recordings"
mkdir -p "$BIN" "$XDG_DATA_HOME/Trash/info"
# The bus starts gvfs, which must see the same Bin.
gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus \
  -m org.freedesktop.DBus.UpdateActivationEnvironment \
  "{'HOME': '$HOME', 'XDG_DATA_HOME': '$XDG_DATA_HOME'}" >/dev/null
shell_start
rig_mock_start_file "$PWD/desktop/docker/rig/logind_mock.py" org.freedesktop.login1

export RIG_OUT PIKKO_TEST_RECORDER_TONE=1 PIKKO_TEST_AUDIO_BIN="$PWD/desktop/docker/rig/audio"
cat >"$RIG_OUT/pw-extra.json" <<'JSON'
[{"id": 71, "type": "PipeWire:Interface:Node", "info": {"props": {
  "media.class": "Audio/Source", "node.name": "alsa_input.usb", "node.description": "USB headset"}}}]
JSON

says() { # one line for each node: its role, and its name or text
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    yield n["role"] + ":" + (n["name"] or n["text"])
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { says | grep -q -- "$1"; }
soon() { # CONDITION WHAT [SECONDS]
  rig_wait "$1" "${3:-10}" && return
  tail -20 "$RIG_OUT/app-recorder.log" >&2
  says >&2 || true
  rig_shot recorder-failed || true
  rig_assert_eq "not so" "$1" "$2"
}
call() { app_call_as recorder "{\"id\":1,\"body\":$1}"; }
ok() { # CALL
  rig_assert_eq "$(json_get "$(call "$1")" 'j["err"]')" None "$1"
}
view() { json_get "$(call '{"call":"recorder_state"}')" "(lambda v: ($1))(j['ok'])"; }
is() { [ "$(view 'v["now"]')" = "$1" ]; }
opens() {
  APP_PAGE="" app_start recorder
  soon 'shows "^button:Record$"' "the recorder's own page is up" 60
}
presses() { # BUTTON STATE
  atspi_press "$1"
  soon "is $2" "$1 is pressed"
}
window() { # Minimise | Unminimise | Activate
  shell_test Window "$1" "$(shell_json '[t["id"] for t in s["toplevels"] if t["app_id"] == "org.pikkoos.Recorder"][0]')"
}
away() { shell_json '[t["minimised"] for t in s["toplevels"]][0]'; }
closes() { soon '! kill -0 "$APP_PID" 2>/dev/null' "$1"; }
newest() { find "$FOLDER" -name '*.ogg' -printf '%T@ %p\n' | sort -n | tail -1 | cut -d' ' -f2-; }
bytes() { stat -c %s "$FILE"; }
grows() { # by more than a page, so by what is heard now
  local from
  from="$(bytes)"
  soon "[ \"\$(bytes)\" -gt $((from + 6000)) ]" "$1"
}

# ---------------------------------------------------------------- nothing before Record
opens
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
soon '[ "$(view "len(v[\"mics\"] or [])")" = 2 ]' "the microphones are listed"
ok '{"call":"recorder_choose_mic","args":{"mic":71}}'
rig_assert_eq "$(view '[m["name"] for m in v["mics"] if m["id"] == v["mic"]]')" "['USB headset']" "the chosen one is used"
[ ! -e "$HOME/Music" ] || rig_assert_eq "$(ls -R "$HOME/Music")" "" "no folder is made before Record is pressed"

# -------------------------------------------------- it goes on when nobody looks at it
presses Record recording
FILE="$(newest)"
[[ "${FILE##*/}" =~ ^Recording\ 20[0-9]{2}(-[0-9]{2}){2}\ [0-9]{2}(\.[0-9]{2}){2}\.ogg$ ]] ||
  rig_assert_eq "$FILE" "Recording, the date and the time" "what the file is called"
grows "it is written while it records"
soon 'shows "Recording. The microphone is on."' "the window says so"
rig_shot recorder-recording

heard() { app_json 's["event_counts"].get("recorder_sound", 0)'; }
moves() { # the meter
  local from
  from="$(heard)"
  sleep 0.5
  [ "$(heard)" -gt "$from" ]
}
soon moves "the meter moves"
window Minimise
soon '[ "$(app_json "s[\"windows\"][0][\"has_view\"]")" = False ]' "a minimised window gives its page's memory back"
grows "it records without a page"
soon '! moves' "and nothing wakes up to move a meter"
window Unminimise
window Activate
soon 'shows "^button:Pause$"' "the page is back, and knows" 20
soon moves "the meter moves again"

presses Pause paused
before="$(bytes) $(view 'v["ms"]')"
sleep 1
rig_assert_eq "$(bytes) $(view 'v["ms"]')" "$before" "nothing is recorded while it is paused"
presses Resume recording
grows "it goes on in the same file"
sleeps() { # true: it is about to | false: it woke
  gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1 \
    -m org.freedesktop.DBus.Mock.Emit /org/freedesktop/login1 PrepareForSleep b "[<$1>]" >/dev/null
}
sleeps true
soon 'is paused && shows "The computer went to sleep, so the recording is paused."' "it is paused when the computer goes to sleep"
sleeps false
sleep 1
rig_assert_eq "$(view 'v["now"]')" paused "and doesn't start by itself when it wakes"
presses Resume recording
presses "Stop and save" idle

# ----------------------------------------------- another program plays it, all of it
gst-launch-1.0 -q filesrc location="$FILE" ! oggdemux ! opusdec ! \
  audio/x-raw,format=S16LE,rate=48000,channels=1 ! filesink location="$RIG_OUT/sound.raw"
ms="$(view 'v["list"][0]["ms"]')"
off=$(($(stat -c %s "$RIG_OUT/sound.raw") / 96 - ms))
[ "${off#-}" -le 30 ] || rig_assert_eq "$off ms" "0" "the list says how long it is ($ms ms)"

id="$(view 'v["list"][0]["id"]')"
ok "{\"call\":\"recorder_rename\",\"args\":{\"id\":$id,\"name\":\"Interview\"}}"
rig_assert_eq "$(ls "$FOLDER")" "Interview.ogg" "the file has the new name"
ok "{\"call\":\"recorder_play\",\"args\":{\"id\":$id,\"at\":$((ms / 1000 - 1))}}"
soon '[ "$(app_json "s[\"event_counts\"].get(\"recorder_played\", 0)")" -gt 0 ]' "it plays"
soon '[ "$(view "v[\"playing\"]")" = None ]' "and comes to its end"

reply="$(call "{\"call\":\"recorder_delete\",\"args\":{\"id\":$id}}")"
rig_assert_eq "$(json_get "$reply" 'j["ok"]')" "{'undo': True}" "deleting can be undone"
rig_assert_eq "$(ls "$FOLDER") $(ls "$BIN")" " Interview.ogg" "it is in the Bin"
ok '{"call":"recorder_undo"}'
rig_assert_eq "$(ls "$FOLDER") $(ls "$BIN")" "Interview.ogg " "Undo brings it back"

# ----------------------------------------------------------------- closing asks first
presses Record recording
rig_key alt+F4
soon 'shows "Stop recording and close?"' "closing asks first"
rig_shot recorder-question
rig_key Escape
soon '! shows "Stop recording and close?"' "Escape leaves it open"
is recording || rig_assert_eq "$(view 'v["now"]')" recording "it still records"
window Minimise
soon '[ "$(app_json "s[\"windows\"][0][\"has_view\"]")" = False ]' "it is put away, and has no page"
window Close
soon 'shows "Stop recording and close?" && [ "$(away)" = False ]' "it comes to the front to ask" 20
rig_key Return
closes "Stop and save closes it"
rig_assert_eq "$(find "$FOLDER" -name '*.ogg' | wc -l)" 2 "what it recorded is saved"

# ------------------------------------------------------------- a page that is stuck
opens
presses Record recording
soon '[ "$(view "v[\"ms\"]")" -gt 1000 ]' "it records"
stuck="$(app_json 's["web_process_pids"][0]')"
kill -STOP "$stuck"
window Close
sleep 5
kill -0 "$APP_PID" 2>/dev/null || rig_assert_eq closed open "it gives the page time to ask"
window Close
closes "a page that doesn't answer keeps no window open"
kill -KILL "$stuck" 2>/dev/null || true
rig_assert_eq "$(find "$FOLDER" -name '*.ogg' | wc -l)" 3 "what it recorded is saved"

# ------------------------------------------------------------- it survives being killed
opens
rig_assert_eq "$(view '[r["rescued"] for r in v["list"]]')" "[False, False, False]" "nothing was cut short"
presses Record recording
soon '[ "$(view "v[\"ms\"]")" -gt 3000 ]' "it records"
ms="$(view 'v["ms"]')"
kill -KILL "$APP_PID"
closes "it is killed"
opens
soon 'shows "^landmark:Cut short$"' "what was recorded is offered"
left="$(view '[r["ms"] for r in v["list"] if r["rescued"]][0]')"
[ "$left" -ge $((ms - 2000)) ] || rig_assert_eq "$left of $ms ms" "all but the last 2 s" "what is left of it"
atspi_press Keep
soon '! shows "^landmark:Cut short$"' "it is kept"

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Record" --require "combo box:Microphone"
for other in notes files music; do
  reply="$(app_call_as "$other" '{"id":4,"body":{"call":"recorder_start"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not record"
done
rig_key alt+F4
closes "it closes at once when nothing is recorded"

# ------------------ put away, while the disk fills up and nobody touches the computer
kill "$SHELL_PID"
wait "$SHELL_PID" 2>/dev/null || true
PIKKO_IDLE_TEST=6,600 shell_start
idle() { shell_json 's["idle"]'; }
cat >"$RIG_OUT/on-a-small-disk" <<SH
#!/bin/sh
exec unshare --map-root-user --mount sh -c '
  mount -t tmpfs -o size=80k tmpfs "$FOLDER" &&
    exec unshare --map-user=$(id -u) --map-group=$(id -g) "$APP_BIN" "\$@"' - "\$@"
SH
chmod +x "$RIG_OUT/on-a-small-disk"
APP_BIN="$RIG_OUT/on-a-small-disk"
opens
presses Record recording
window Minimise
soon '[ "$(shell_json "s[\"banners\"]")" = 1 ] && shows "The disk is full, so the recording stopped."' "a notification says so" 40
rig_assert_eq "$(idle)" active "the computer stays awake while it records"
rig_shot recorder-full
rig_assert_eq "$(view 'v["now"], len(v["list"]), v["list"][0]["ms"] > 7000')" "('idle', 1, True)" "what was recorded is saved"
soon '[ "$(idle)" = screen_off ]' "and not any longer"

echo "recorder ok"
