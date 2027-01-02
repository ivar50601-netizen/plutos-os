#!/usr/bin/env bash
# Plutos Browser's window as a PAP provider (Task 45g), on a live pikko-labwc
# session with the real helper reading it (drive's pap-dump), and a local
# site, http://localhost:PORT.
#   page_is_read_in_test_hooks_build  the test-hooks build, with the site
#     named in PIKKO_BROWSER_TEST_SITES: the window is read from its own
#     tree, the chrome with its keys (browser.address, browser.back,
#     browser.forward, browser.reload, browser.tab.0) and the page's words
#     under a Document node of the browser's
#   page_cannot_see_pap_world  the page's own scripts find none of the
#     page-world script's globals, nor its message handler
#   release_build_fails_closed  the build without test hooks, with the same
#     variable set and no list from the shell: the chrome is read, but the
#     page is one Document node with no name and nothing under it, and none
#     of its words is read
# Every read is as a session that allowed the site (DRIVE_PAP_SITES): the
# helper is the gate (Task 45h, t_browser_sites.sh), and here only the
# browser's own rule is tested.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh

TMP="$(mktemp -d /tmp/cc-browser-pap.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; exec 5>&- 2>/dev/null; rig_down; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP"/browser*.log "$TMP"/*.err "$TMP/reports.jsonl"; do
    [ -e "$f" ] || continue
    echo "--- $f (last 30 lines)" >&2
    tail -n 30 "$f" | cut -c -600 >&2
  done
  for f in "$TMP"/*.jsonl; do
    [ -e "$f" ] || continue
    echo "--- $f (nodes)" >&2
    jq -c '.nodes[]? | {id, role, key, name}' "$f" 2>/dev/null | head -n 60 | cut -c -300 >&2 || true
  done
  echo "--- labwc log" >&2
  tail -n 20 "$RIG_OUT/labwc.log" >&2 2>/dev/null || true
}
fail() { echo "$*" >&2; exit 1; }

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
BROWSER_ID=org.pikkoos.Browser
WORD="papword$(od -An -N6 -tx1 /dev/urandom | tr -d ' \n')"

# The build without test hooks first, kept aside; then the test-hooks build.
cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser
cp "$PWD/desktop/target/debug/pikko-browser" "$TMP/pikko-browser-release"
cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser --features test-hooks
HOOKS_BROWSER="$PWD/desktop/target/debug/pikko-browser"
pap_build "$TMP/pap"
# Runs a browser build as the dock would: in org.pikkoos.Browser's unit.
as_browser() { # BIN
  cat >"$TMP/pap/bin/as-browser-$2" <<E2
#!/usr/bin/env bash
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-$BROWSER_ID@%s.service\n' "\$\$" >"$TMP/pap/cgroups/\$\$"
exec "$1" "\$@"
E2
  chmod +x "$TMP/pap/bin/as-browser-$2"
  echo "$TMP/pap/bin/as-browser-$2"
}
AS_HOOKS="$(as_browser "$HOOKS_BROWSER" hooks)"
AS_RELEASE="$(as_browser "$TMP/pikko-browser-release" release)"

# ---- the local site: a page with a word to find, which also looks for the
# page-world script from its own world and says what it found
cat >"$TMP/server.py" <<'PY'
import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WORD, LOG = sys.argv[1], sys.argv[2]
PAGE = """<!doctype html><html lang=en><title>Morning news</title>
<h1>Today's paper</h1><p>The word is %s.</p><a href="/second">Read more</a>
<script>
function look() {
  var w = window, h = w.webkit && w.webkit.messageHandlers;
  var seen = {plutosPap: typeof w.plutosPap, plutosPapHost: typeof w.plutosPapHost,
              PLUTOS_PAP_SITE: typeof w.PLUTOS_PAP_SITE, handler: !!(h && h.plutosPap),
              fillHandler: !!(h && h.plutosFill)};
  try { if (h && h.plutosPap) h.plutosPap.postMessage('{"kind":"open","token":"page"}'); } catch (e) {}
  fetch("/report?" + encodeURIComponent(JSON.stringify(seen)));
}
setInterval(look, 1500);
</script></html>"""

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, body):
        data = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        u = urllib.parse.urlsplit(self.path)
        if u.path == "/news":
            self.send(PAGE % WORD)
        elif u.path == "/second":
            self.send("<!doctype html><title>Second</title><p>second page</p>")
        elif u.path == "/report":
            with open(LOG, "a") as f:
                f.write(urllib.parse.unquote(u.query) + "\n")
            self.send("ok")
        else:
            self.send_error(404)

srv = ThreadingHTTPServer(("0.0.0.0", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
PY
: >"$TMP/reports.jsonl"

rig_up --trusted
pap_admin_up
pap_grant "$BROWSER_ID" 7
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$HOME"
rig_spawn python3 "$TMP/server.py" "$WORD" "$TMP/reports.jsonl" >"$TMP/port"
rig_wait '[ -s "$TMP/port" ]' 10 || fail "the local server did not start"
PORT="$(head -n 1 "$TMP/port")"
SITE="http://localhost:$PORT"
# The test-hooks build reads this site; the release build must not.
export PIKKO_BROWSER_TEST_SITES="$SITE"
export PIKKO_BROWSER_FILTERS="$PWD/desktop/apps/browser/data/filters/test-trackers.json"

echo '{}' >"$TMP/guard.json"
dump() { # OUT: one PapRead of the whole desktop, the helper waiting 3 s for trees
  DRIVE_PAP_SITES="{\"$SITE\": 7}" "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 >"$TMP/$1.jsonl" 2>"$TMP/$1.err" \
    || fail "$1: the read failed"
}
nodes() { jq -c '.nodes[]?' "$TMP/$1.jsonl"; }
by_key() { nodes "$1" | jq -c --arg k "$2" 'select(.key == $k)'; }
has_word() { grep -q "$WORD" "$TMP/$1.jsonl"; }
# The browser's Document node: a child of a Tab node (the chrome's tab
# buttons are Tab nodes too, with no Document under them).
page_doc() { # NAME
  jq -s -c '[.[] | .nodes[]?] as $all
    | [$all[] | select(.role == "Tab") | (.children // [])[]] as $kids
    | $all[] | select(.role == "Document" and (.id as $i | $kids | index($i) != null))' "$TMP/$1.jsonl" | head -n 1
}

BROWSER_PID=""
browser_start() { # BIN LOG
  rig_spawn "$1" "$SITE/news" >"$TMP/$2" 2>&1
  BROWSER_PID="$RIG_LAST_PID"
}
browser_stop() {
  kill "$BROWSER_PID" 2>/dev/null || true
  wait "$BROWSER_PID" 2>/dev/null || true
  rig_wait '! pgrep -f "WebKit(Web|Network)Process" >/dev/null' 20 || fail "WebKit's processes outlived the browser"
}
chrome_keys() { # NAME: the chrome's keys, as the helper read them
  for k in browser.address browser.back browser.forward browser.reload browser.tab.0; do
    [ -n "$(by_key "$1" "$k")" ] || fail "$1: the chrome's $k is not in the tree"
  done
}

# ---- page_is_read_in_test_hooks_build
browser_start "$AS_HOOKS" browser-hooks.log
rig_wait '[ -n "$(jq -c "select(.plutosPap != null)" "$TMP/reports.jsonl" 2>/dev/null)" ]' 60 \
  || fail "the page never loaded"
n=0
until dump hooks && has_word hooks && [ -n "$(by_key hooks browser.address)" ]; do
  n=$((n + 1))
  [ "$n" -lt 10 ] || fail "the page's words never reached the helper from the test-hooks build"
done
chrome_keys hooks
DOC="$(page_doc hooks)"
[ -n "$DOC" ] || fail "no Document node of the browser's above the page"
rig_assert_eq "$(printf '%s' "$DOC" | jq '(.children // []) | length')" 1 "the page's tree is under it"
grep -q "pap read: 1 window(s)" "$TMP/hooks.err" || echo "note: $(grep 'pap read' "$TMP/hooks.err" || true)"
echo "ok: page_is_read_in_test_hooks_build"

# ---- page_cannot_see_pap_world (the page looked while it was read)
dump hooks2
sleep 2
SEEN="$(jq -c 'select(.plutosPap != null)' "$TMP/reports.jsonl" | sort -u)"
[ -n "$SEEN" ] || fail "the page never said what it saw"
rig_assert_eq "$(printf '%s\n' "$SEEN" | jq -r '[.plutosPap, .plutosPapHost, .PLUTOS_PAP_SITE, (.handler | tostring), (.fillHandler | tostring)] | join(" ")' | sort -u)" \
  "undefined undefined undefined false false" "the page's own world has none of the page-world script's globals or handlers"
grep -q '"token":"page"' "$TMP/hooks2.jsonl" && fail "the page posted to the browser's handler"
echo "ok: page_cannot_see_pap_world"
browser_stop

# ---- release_build_fails_closed
: >"$TMP/reports.jsonl"
browser_start "$AS_RELEASE" browser-release.log
rig_wait '[ -n "$(jq -c "select(.plutosPap != null)" "$TMP/reports.jsonl" 2>/dev/null)" ]' 60 \
  || fail "the page never loaded in the release build"
n=0
until dump release && [ -n "$(by_key release browser.address)" ]; do
  n=$((n + 1))
  [ "$n" -lt 10 ] || fail "the release build's chrome was never read"
done
chrome_keys release
for i in 1 2 3; do
  dump "release$i"
  if has_word "release$i"; then
    fail "the release build let the helper read the page's words"
  fi
done
DOC="$(page_doc release3)"
[ -n "$DOC" ] || fail "release: no Document node for the page"
rig_assert_eq "$(printf '%s' "$DOC" | jq -r '(.name // "") + "|" + ((.children // []) | length | tostring)')" "|0" \
  "release: the page is one Document node with no name and nothing under it"
grep -q "Today's paper" "$TMP/release3.jsonl" && fail "release: the page's heading reached the helper"
echo "ok: release_build_fails_closed"
browser_stop
