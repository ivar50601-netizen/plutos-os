#!/usr/bin/env bash
# App test: a file that only holds web addresses never makes the Video player go online.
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
W="$(mktemp -d /tmp/pikko-video-offline.XXXXXX)"
trap 'rig_down; rm -rf "$W"' EXIT
app_build
rig_up

touch "$W/asked"
rig_spawn python3 -c '
import socket, sys

server = socket.create_server(("127.0.0.1", 0))
with open(sys.argv[1], "w") as port:
    port.write(str(server.getsockname()[1]))
while True:
    guest, _ = server.accept()
    guest.settimeout(5)
    try:
        line = guest.recv(4096).split(b"\r\n")[0].decode("latin-1")
    except OSError:
        line = "nothing"
    with open(sys.argv[2], "a") as asked:
        asked.write((line or "nothing") + "\n")
    guest.sendall(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    guest.close()
' "$W/port" "$W/asked"
rig_wait '[ -s "$W/port" ]' 10
SITE="http://127.0.0.1:$(cat "$W/port")"
curl -s "$SITE/probe" >/dev/null || true
rig_assert_eq "$(cat "$W/asked")" "GET /probe HTTP/1.1" "the server notes who asks"

printf '#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n%s/hls.ts\n#EXT-X-ENDLIST\n' "$SITE" >"$W/HLS.webm"
printf '#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100000\n%s/master.m3u8\n' "$SITE" >"$W/Master.webm"
cat >"$W/DASH.webm" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT30S" minBufferTime="PT1S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011">
<Period><AdaptationSet contentType="video" mimeType="video/mp4"><Representation id="1" bandwidth="100000" codecs="vp09.00.10.08" width="320" height="180">
<BaseURL>$SITE/dash.mp4</BaseURL><SegmentBase indexRange="0-100"/>
</Representation></AdaptationSet></Period></MPD>
XML
# A QuickTime file that only says where the film is.
python3 - "$SITE/movie.mov" "$W/Movie.webm" <<'PY'
import struct
import sys


def box(kind, inside):
    return struct.pack(">I", 8 + len(inside)) + kind + inside


url = sys.argv[1].encode() + b"\0"
where = box(b"rdrf", b"\0\0\0\0url " + struct.pack(">I", len(url)) + url)
with open(sys.argv[2], "wb") as f:
    f.write(box(b"ftyp", b"qt  \0\0\0\0qt  ") + box(b"moov", box(b"rmra", box(b"rmda", where))))
PY

state() { app_call_as video '{"id":2,"body":{"call":"video_state"}}'; }
settled() { # NAME: it failed, or something was asked for
  json_get "$(state)" "(lambda v: (v['name'], v['status']))(j['ok'])" | grep -qx "('$1.webm', 'failed')" || [ -s "$W/asked" ]
}

mkdir "$W/plugins"
for p in libgstreamer1.0-0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pipewire gstreamer1.0-gtk4; do
  dpkg -L "$p" | grep '/gstreamer-1.0/.*\.so$' | xargs -I{} ln -s {} "$W/plugins/"
done
for plugins in packaged every; do
  export GST_REGISTRY_1_0="$W/$plugins.bin"
  if [ "$plugins" = packaged ]; then export GST_PLUGIN_SYSTEM_PATH_1_0="$W/plugins"; else unset GST_PLUGIN_SYSTEM_PATH_1_0; fi
  APP_PAGE="" app_start video
  # shellcheck disable=SC2034 # settled reads it
  for film in HLS Master DASH Movie; do
    : >"$W/asked"
    "$APP_BIN" video "$W/$film.webm"
    rig_wait 'settled "$film"' 30 || { cat "$RIG_OUT/app-video.log" >&2; state >&2; }
    echo "$plugins $film: $(json_get "$(state)" 'j["ok"]["status"], (j["ok"]["words"] or {}).get("title")') asked: $(tr '\n' ' ' <"$W/asked")" >>"$W/said"
  done
  app_call_as video '{"id":3,"body":{"call":"app_request_close"}}' >/dev/null
  rig_wait '! rig_bus_has session org.pikkoos.Video' 20
done
rig_assert_eq "$(cat "$W/said")" "$(for plugins in packaged every; do for film in HLS Master DASH Movie; do
  echo "$plugins $film: ('failed', \"This doesn't look like a video\") asked: "
done; done)" "nothing is fetched, and each is said not to be a video"

echo "video offline ok"
