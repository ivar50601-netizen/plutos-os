#!/usr/bin/env bash
# Session test: a "song" that only holds web addresses never makes Music go online, and is skipped.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
W="$(mktemp -d /tmp/pikko-music-offline.XXXXXX)"
trap 'rig_down; rm -rf "$W"' EXIT

cargo build -q --manifest-path desktop/Cargo.toml -p pikko-music-core --features engine --bin music-probe
rig_up
export PIKKO_MUSIC_SINK=fake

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

mkdir -p "$W"/{HLS,Master,DASH,QuickTime,plugins}
printf '#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n%s/hls.ts\n#EXT-X-ENDLIST\n' "$SITE" >"$W/HLS/a.mp3"
printf '#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100000\n%s/master.m3u8\n' "$SITE" >"$W/Master/a.mp3"
cat >"$W/DASH/a.m4a" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT30S" minBufferTime="PT1S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011">
<Period><AdaptationSet contentType="audio" mimeType="audio/mp4"><Representation id="1" bandwidth="100000" codecs="opus" audioSamplingRate="48000">
<BaseURL>$SITE/dash.mp4</BaseURL><SegmentBase indexRange="0-100"/>
</Representation></AdaptationSet></Period></MPD>
XML
# A QuickTime file that only says where the song is.
python3 - "$SITE/song.mov" "$W/QuickTime/a.m4a" <<'PY'
import struct
import sys


def box(kind, inside):
    return struct.pack(">I", 8 + len(inside)) + kind + inside


url = sys.argv[1].encode() + b"\0"
where = box(b"rdrf", b"\0\0\0\0url " + struct.pack(">I", len(url)) + url)
with open(sys.argv[2], "wb") as f:
    f.write(box(b"ftyp", b"qt  \0\0\0\0qt  ") + box(b"moov", box(b"rmra", box(b"rmda", where))))
PY
gst-launch-1.0 -q audiotestsrc num-buffers=2000 ! taginject tags='title="Evening"' \
  ! lamemp3enc ! id3v2mux ! filesink location="$W/song.mp3"
# Music plays them by title, so the real song comes second.
for kind in HLS Master DASH QuickTime; do cp "$W/song.mp3" "$W/$kind/"; done

for p in libgstreamer1.0-0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-pipewire gstreamer1.0-gtk4; do
  dpkg -L "$p" | grep '/gstreamer-1.0/.*\.so$' | xargs -I{} ln -s {} "$W/plugins/"
done
on() { # the song that is heard
  playerctl -p pikko-music position 2>/dev/null | grep -q '[1-9]' && playerctl -p pikko-music metadata title
}
for plugins in packaged every; do
  export GST_REGISTRY_1_0="$W/$plugins.bin"
  if [ "$plugins" = packaged ]; then export GST_PLUGIN_SYSTEM_PATH_1_0="$W/plugins"; else unset GST_PLUGIN_SYSTEM_PATH_1_0; fi
  for kind in HLS Master DASH QuickTime; do
    : >"$W/asked"
    rig_spawn "$PWD/desktop/target/debug/music-probe" "$W/$kind"
    PROBE_PID="$RIG_LAST_PID"
    rig_wait '[ "$(on)" = Evening ]' 20 || true
    echo "$plugins $kind: on [$(on || true)] asked [$(paste -sd, "$W/asked")]" >>"$W/said"
    kill "$PROBE_PID"
    wait "$PROBE_PID" 2>/dev/null || true
    rig_wait '! playerctl -l | grep -qx pikko-music' 10
  done
done
rig_assert_eq "$(cat "$W/said")" "$(for plugins in packaged every; do for kind in HLS Master DASH QuickTime; do
  echo "$plugins $kind: on [Evening] asked []"
done; done)" "nothing is fetched, and the real song plays"
echo "MUSIC OFFLINE OK"
