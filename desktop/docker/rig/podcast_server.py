"""A made-up show's server, for the files of a folder. Its port and what it is asked are kept there."""

import http.server
import os
import re
import sys

ROOT = sys.argv[1]
TAG = '"one"'
FEED = """<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel>
<title>Bread at home</title><description>Loaves for every day.</description>
<itunes:author>Ana Baker</itunes:author><itunes:image href="{at}/show.jpg"/>
<item><guid>rye</guid><title>All about &lt;b&gt;rye&lt;/b&gt;</title><pubDate>Tue, 03 Mar 2026 08:00:00 GMT</pubDate>
<itunes:duration>2:00</itunes:duration><enclosure url="{at}/rye.mp3" type="audio/mpeg" length="{size}"/></item>
<item><guid>oven</guid><title>A cold oven</title><pubDate>Tue, 24 Feb 2026 08:00:00 GMT</pubDate>
<enclosure url="{at}/gone.mp3" type="audio/mpeg" length="1"/></item>
</channel></rss>"""
# Episodes that lead elsewhere: to one that is there, out of https, and a list of addresses.
ODD = """<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel><title>Odd ones</title>
<item><guid>moved</guid><title>Moved</title><enclosure url="{at}/moved.mp3" type="audio/mpeg"/></item>
<item><guid>away</guid><title>Away</title><enclosure url="{at}/away.mp3" type="audio/mpeg"/></item>
<item><guid>list</guid><title>A list</title><enclosure url="{at}/list.mp3" type="audio/mpeg"/></item>
</channel></rss>"""
LIST = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n{at}/stolen.ts\n#EXT-X-ENDLIST\n"
LEADS = {"moved.mp3": "/rye.mp3", "away.mp3": "http://example.org/stolen.mp3", "odd-feed": "/odd"}
KINDS = {".mp3": "audio/mpeg", ".jpg": "image/jpeg"}


class Show(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        with open(os.path.join(ROOT, "asked"), "a") as f:
            f.write(f"{self.requestline} {self.headers.get('Range', '')}\n")
        name = self.path.lstrip("/")
        if name == "feed":
            if self.headers.get("If-None-Match") == TAG:
                return self.give(304, "", b"")
            size = os.path.getsize(os.path.join(ROOT, "rye.mp3"))
            feed = FEED.format(at=f"http://127.0.0.1:{PORT}", size=size)
            return self.give(200, "application/rss+xml", feed.encode(), {"ETag": TAG})
        at = f"http://127.0.0.1:{PORT}"
        if name in LEADS:
            return self.give(301, "", b"", {"Location": LEADS[name]})
        if name == "odd":
            return self.give(200, "application/rss+xml", ODD.format(at=at).encode())
        if name == "list.mp3":
            return self.give(200, "audio/mpeg", LIST.format(at=at).encode())
        kind = KINDS.get(os.path.splitext(name)[1])
        path = os.path.join(ROOT, os.path.basename(name))
        if kind is None or not os.path.isfile(path):
            return self.give(404, "text/plain", b"nothing here")
        with open(path, "rb") as f:
            body = f.read()
        part = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        if part is None:
            return self.give(200, kind, body, {"Accept-Ranges": "bytes"})
        start, end = int(part[1]), min(int(part[2] or len(body)), len(body) - 1)
        self.give(206, kind, body[start : end + 1], {"Content-Range": f"bytes {start}-{end}/{len(body)}"})

    def give(self, status, kind, body, more=None):
        self.send_response(status)
        for name, value in {"Content-Type": kind, "Content-Length": str(len(body)), **(more or {})}.items():
            self.send_header(name, value)
        self.end_headers()
        try:
            self.wfile.write(body)
        except OSError:  # it was heard enough
            self.close_connection = True

    def log_message(self, *args):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Show)
PORT = server.server_address[1]
with open(os.path.join(ROOT, "port.new"), "w") as f:
    f.write(str(PORT))
os.rename(os.path.join(ROOT, "port.new"), os.path.join(ROOT, "port"))
server.serve_forever()
