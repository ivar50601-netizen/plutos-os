#!/usr/bin/env bash
# Plutos Browser's private windows and tracker blocking (Task 45e), on a
# live pikko-labwc session with the test-hooks browser build and the test
# tracker list (desktop/apps/browser/data/filters/test-trackers.json). A
# local server (127.0.0.1, and 127.0.0.2 / 127.0.0.3 on the same port)
# records every request it gets.
#   tracker_list_compiles_and_blocks (an ordinary window loads a page with an
#     image from a listed host, 127.0.0.2, and one from an unlisted one,
#     127.0.0.3: only the second reaches the server)
#   itp_is_on (the lasting session's tracking prevention, as the browser
#     reads it back)
#   private_has_own_app_id (org.pikkoos.Browser.Private from its first
#     update: the id is set before the window is mapped; its title is never
#     the page's)
#   private_writes_nothing_to_disk (the profile folders are byte-identical
#     before and after private visits that set a cookie and page storage;
#     nothing under the home folder holds the cookie or the page's title;
#     a second private window never sees the first's cookie, and a private
#     window after the browser closed never sees it either)
#   private_hidden_whole_in_tamil (the page's title is Tamil: the PAP dump
#     has one hidden window node with no name, no key and nothing under it,
#     and the screenshot path's elements one must-hide window with no title;
#     the same holds with an ordinary window of the same process beside it,
#     which the accessibility bus shows as one app; the ordinary window is
#     read, and whether its page's words are is said: in the rig WebKit's
#     page content isn't on the accessibility bus yet, see the end)
#   private_title_stays_locked (beside an ordinary window, with a test hook
#     that copies the page's title into the window's as a careless chrome
#     would: the title goes back to "Private window", and inside the private
#     window's rectangle the elements are must-hide windows only, exactly
#     one of them the private app id's, so nothing inside, not even the
#     "Private" bar, was read)
#   private_unread_whatever_its_title (the same, with the helper's check of
#     each accessibility window's title off: the private window stays unread
#     for its app id alone, as the helper walks only the accessibility
#     windows it pairs with a readable compositor window)
#   private_start_never_opens_the_profile (a browser started for a private
#     window compiles the list for that run only, outside the home folder,
#     and the next private start clears what a killed one left)
#   old_lists_are_deleted (a changed list is compiled and the old one goes)
#   list_failure_is_shown (a refused list: pages still load, with tracking
#     prevention, and the window says in one line that the list is off)
# shellcheck disable=SC2016,SC2034
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh

TMP="$(mktemp -d /tmp/cc-browser-private.XXXXXX)"
SESS_PID=""
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; exec 7>&- 8<&- 2>/dev/null; [ -z "$SESS_PID" ] || kill "$SESS_PID" 2>/dev/null; rig_down; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP"/browser*.log; do
    [ -e "$f" ] || continue
    echo "--- $f (last 30 lines)" >&2
    tail -n 30 "$f" >&2
  done
  echo "--- server requests" >&2
  cat "$TMP/requests.jsonl" >&2 2>/dev/null || true
  echo "--- probe (last 20 lines)" >&2
  tail -n 20 "$TMP/probe.out" >&2 2>/dev/null || true
  echo "--- pap-dump stderr" >&2
  tail -n 20 "$TMP/dump.err" >&2 2>/dev/null || true
  echo "--- helper stderr" >&2
  tail -n 20 "$TMP/sess.err" >&2 2>/dev/null || true
  echo "--- labwc log" >&2
  tail -n 20 "$RIG_OUT/labwc.log" >&2 2>/dev/null || true
}

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
PRIVATE=org.pikkoos.Browser.Private
ORDINARY=org.pikkoos.Browser
PRIVATE_TITLE="Private window"
TAMIL="தனிப்பட்ட பக்கம்"
TOKEN="pp$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"

cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser --features test-hooks
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins --examples
BROWSER="$PWD/desktop/target/debug/pikko-browser"
PROBE="$PWD/core/target/debug/examples/probe"
DRIVE="$PWD/core/target/debug/examples/drive"
HELPER="$PWD/core/target/debug/pikko-input-helper"
export PIKKO_INPUT_HELPER="$HELPER"
export PIKKO_BROWSER_FILTERS="$PWD/desktop/apps/browser/data/filters/test-trackers.json"
# A window is read only when its process is in an app's unit, and only with
# the rights the shell gives its app (PAP stage 3): pap_lib stands in for the
# session and the shell. The ordinary window of the control below runs as
# the browser would from the dock, in org.pikkoos.Browser's unit.
pap_build "$TMP/pap"
AS_BROWSER="$TMP/pap/bin/as-browser"
cat >"$AS_BROWSER" <<E2
#!/usr/bin/env bash
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-org.pikkoos.Browser@%s.service\n' "\$\$" >"$TMP/pap/cgroups/\$\$"
exec "$BROWSER" "\$@"
E2
chmod +x "$AS_BROWSER"

# ---- the local server: one JSON line per request (host, path, cookie)
cat >"$TMP/server.py" <<'PY'
import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG = sys.argv[1]
TAMIL = "தனிப்பட்ட பக்கம்"
GIF = bytes.fromhex("47494638396101000100800000000000ffffff21f90401000000002c00000000010001000002024401003b")

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, body, ctype="text/html; charset=utf-8", extra=()):
        data = body if isinstance(body, bytes) else body.encode()
        self.send_response(200)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        for k, v in extra:
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        u = urllib.parse.urlsplit(self.path)
        q = urllib.parse.parse_qs(u.query)
        with open(LOG, "a") as f:
            f.write(json.dumps({"host": self.headers.get("Host", ""), "path": u.path,
                                "query": u.query, "cookie": self.headers.get("Cookie", "")}) + "\n")
        port = self.server.server_address[1]
        if u.path == "/set":
            t = q.get("t", [""])[0]
            self.send(f"""<!doctype html><title>set</title>
<script>try {{ localStorage.setItem("pp", "{t}"); }} catch (e) {{}}
setTimeout(function () {{ location.href = "/echo?from=a"; }}, 300);</script><p>{t}</p>""",
                      extra=[("Set-Cookie", f"pp={t}; Path=/; Max-Age=86400")])
        elif u.path == "/echo":
            self.send("<!doctype html><title>echo</title><p>echo</p>")
        elif u.path == "/tamil":
            self.send(f"<!doctype html><html lang=ta><title>{TAMIL}</title><h1>{TAMIL}</h1>"
                      "<p>இது ஒரு சோதனை.</p><button>அனுப்பு</button></html>")
        elif u.path == "/tracker":
            self.send(f"""<!doctype html><title>tracker</title>
<img src="http://127.0.0.2:{port}/pixel.gif?listed">
<img src="http://127.0.0.3:{port}/pixel.gif?unlisted">""")
        elif u.path == "/pixel.gif":
            self.send(GIF, "image/gif")
        else:
            self.send_error(404)

srv = ThreadingHTTPServer(("0.0.0.0", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
PY
: >"$TMP/requests.jsonl"

export GTK_A11Y=atspi
rig_up --trusted
pap_admin_up
pap_grant org.pikkoos.Browser 7
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$HOME"
PROFILE_DATA="$XDG_DATA_HOME/pikko/browser"
PROFILE_CACHE="$XDG_CACHE_HOME/pikko/browser"

rig_spawn python3 "$TMP/server.py" "$TMP/requests.jsonl" >"$TMP/port"
rig_wait '[ -s "$TMP/port" ]' 10 || { echo "the local server did not start" >&2; exit 1; }
PORT="$(head -n 1 "$TMP/port")"
SITE="http://127.0.0.1:$PORT"

rig_spawn "$PROBE" toplevels >"$TMP/probe.out" 2>"$TMP/probe.err"
wins() { jq -c --arg a "$1" 'select(.app_id == $a)' "$TMP/probe.out" 2>/dev/null; } # every update of app id $1
requests() { jq -c --arg p "$1" 'select(.path == $p)' "$TMP/requests.jsonl" 2>/dev/null; }
request_from() { jq -c --arg q "from=$1" 'select(.path == "/echo" and .query == $q)' "$TMP/requests.jsonl" 2>/dev/null; }

BROWSER_PID=""
browser_start() { # LOG ARGS…: the first browser of the session (a fresh process)
  local log="$1"
  shift
  rig_spawn "$BROWSER" "$@" >"$TMP/$log" 2>&1
  BROWSER_PID="$RIG_LAST_PID"
}
browser_stop() { # the browser and its web processes are gone
  kill "$BROWSER_PID" 2>/dev/null || true
  wait "$BROWSER_PID" 2>/dev/null || true
  rig_wait '! pgrep -f "WebKit(Web|Network)Process" >/dev/null' 20 \
    || { echo "WebKit's processes outlived the browser" >&2; pgrep -af WebKit >&2; exit 1; }
}

# ---- tracker_list_compiles_and_blocks
browser_start browser1.log "$SITE/tracker"
rig_wait '[ -n "$(requests /pixel.gif | jq -r "select(.query == \"unlisted\")")" ]' 60 \
  || { echo "the unlisted image never reached the server" >&2; exit 1; }
sleep 1.5
rig_assert_eq "$(requests /pixel.gif | jq -r 'select(.query == "listed")' | grep -c . || true)" 0 \
  "the image from the listed tracker host never reached the server"
grep -q "pikko-browser: tracker list trackers-[0-9a-f]* compiled" "$TMP/browser1.log" \
  || { echo "the tracker list was not compiled on the first start" >&2; exit 1; }
grep -q "pikko-browser: tracker list trackers-[0-9a-f]* on (4 rules)" "$TMP/browser1.log" \
  || { echo "the tracker list is not on" >&2; exit 1; }
[ -n "$(find "$PROFILE_CACHE/filters" -type f 2>/dev/null)" ] \
  || { echo "nothing was compiled into the profile's cache/filters" >&2; exit 1; }
COMPILED_FILES="$(find "$PROFILE_CACHE/filters" -type f | grep -c .)"

# ---- itp_is_on
grep -q "pikko-browser: lasting session: tracking prevention on" "$TMP/browser1.log" \
  || { echo "tracking prevention is not on for the lasting session" >&2; exit 1; }
browser_stop
echo "tracker list and tracking prevention OK"

# ---- private_writes_nothing_to_disk (before)
# The profile as the ordinary window left it: every file's bytes and every path.
snap() {
  (cd "$HOME" && find .local/share/pikko .cache/pikko -type f -print0 2>/dev/null | sort -z | xargs -0 -r sha256sum
   cd "$HOME" && find .local/share/pikko .cache/pikko 2>/dev/null | sort)
}
snap >"$TMP/before.txt"
[ -s "$TMP/before.txt" ] || { echo "the ordinary window left no profile to compare" >&2; exit 1; }
find "$HOME" -type f | sort >"$TMP/home-before.txt"
: >"$TMP/probe.out.mark"
PROBE_FROM="$(wc -l <"$TMP/probe.out")"

# A private window sets a cookie and page storage, then shows that the
# cookie works inside it.
browser_start browser2.log --private-window "$SITE/set?t=$TOKEN"
rig_wait '[ -n "$(request_from a)" ]' 60 || { echo "the private window never loaded the page" >&2; exit 1; }
rig_assert_eq "$(request_from a | jq -r .cookie)" "pp=$TOKEN" "the private window's own cookie works inside it"

# ---- private_has_own_app_id
rig_wait '[ -n "$(wins "$PRIVATE")" ]' 20 || { echo "no window with the private app id" >&2; cat "$TMP/probe.out" >&2; exit 1; }
NEW_UPDATES="$(tail -n "+$((PROBE_FROM + 1))" "$TMP/probe.out")"
rig_assert_eq "$(printf '%s\n' "$NEW_UPDATES" | jq -r 'select(.app_id != null) | .app_id' | sort -u | tr '\n' ' ')" "$PRIVATE " \
  "every window update since the private window opened has the private app id (set before it was mapped)"
rig_assert_eq "$(wins "$PRIVATE" | jq -r 'select(.title != null) | .title' | sort -u | tr '\n' ' ')" "$PRIVATE_TITLE " \
  "the private window's title is never the page's"
grep -q "pikko-browser: private session: tracking prevention on" "$TMP/browser2.log" \
  || { echo "tracking prevention is not on in the private window" >&2; exit 1; }
if grep "compiled" "$TMP/browser2.log" | grep -v -q "for this run only"; then
  echo "a browser started for a private window compiled the list into the profile" >&2
  exit 1
fi
RUN_DIRS2="$(ls -d "$XDG_RUNTIME_DIR"/pikko-browser/filters-* 2>/dev/null || true)"
[ -n "$RUN_DIRS2" ] || { echo "a browser started for a private window made no run-only list folder" >&2; exit 1; }
if grep -q "lasting session" "$TMP/browser2.log"; then
  echo "a browser started for a private window opened the lasting session" >&2
  exit 1
fi

# A second private window, from a second start (handed to the running
# browser), never sees the first one's cookie.
timeout 20 "$BROWSER" --private-window "$SITE/echo?from=b" >"$TMP/browser-remote.log" 2>&1
rig_wait '[ -n "$(request_from b)" ]' 60 || { echo "the second private window never loaded the page" >&2; exit 1; }
rig_assert_eq "$(request_from b | jq -r .cookie)" "" "a second private window has none of the first's cookies"

# ---- private_hidden_whole_in_tamil
# Only private windows are open; the newest shows a Tamil page.
timeout 20 "$BROWSER" --private-window "$SITE/tamil" >>"$TMP/browser-remote.log" 2>&1
rig_wait '[ -n "$(requests /tamil)" ]' 60 || { echo "the private window never loaded the Tamil page" >&2; exit 1; }
sleep 2
echo '{}' >"$TMP/guard.json"
dump() { # OUT: one PapRead of the whole desktop
  "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 >"$TMP/$1.jsonl" 2>"$TMP/dump.err" \
    || { echo "pap-dump failed" >&2; exit 1; }
}
dump private
nodes() { jq -c '.nodes[]?' "$TMP/$1.jsonl"; }
WINDOWS="$(nodes private | jq -c 'select(.role == "Window")')"
rig_assert_eq "$(printf '%s\n' "$WINDOWS" | grep -c . || true)" 3 "three window nodes (the three private windows)"
rig_assert_eq "$(printf '%s\n' "$WINDOWS" | jq -r '(((.states // 0) / 1024 | floor) % 2 == 1) and ((.children // []) | length == 0) and ((.name // "") == "") and (.key == null)' | sort -u)" true \
  "each is hidden whole: HIDDEN, nothing under it, no name, no key"
if grep -q -e "$TAMIL" -e "$TOKEN" -e "$PRIVATE_TITLE" -e "$PRIVATE" "$TMP/private.jsonl"; then
  echo "the PAP dump holds the page's title, its cookie, the window's title or its app id" >&2
  exit 1
fi

# The screenshot path: the helper's elements.
mkfifo "$TMP/sess.in" "$TMP/sess.out"
python3 desktop/docker/rig/helper_session.py "$HELPER" --fake-guard "$TMP/guard.json" <"$TMP/sess.in" >"$TMP/sess.out" 2>"$TMP/sess.err" &
SESS_PID=$!
exec 7>"$TMP/sess.in" 8<"$TMP/sess.out"
ask() { printf '%s\n' "$1" >&7; IFS= read -r -t 60 ANSWER <&8; }
ask '{"op":"elements"}' || { echo "the helper did not answer elements" >&2; exit 1; }
rig_assert_eq "$(printf '%s' "$ANSWER" | jq -r .kind)" elements "elements answers with a list"
PRIV="$(printf '%s' "$ANSWER" | jq -c --arg b "$PRIVATE" '[.value[] | select(.app_bundle == $b)]')"
rig_assert_eq "$(printf '%s' "$PRIV" | jq length)" 3 "each private window is one element"
rig_assert_eq "$(printf '%s' "$PRIV" | jq -r '[.[] | .secure and .role == "AXWindow" and .window_title == "" and .name == ""] | unique | .[]')" true \
  "each is a must-hide window with no title and no name"
rig_assert_eq "$(printf '%s' "$ANSWER" | jq -c --arg b "$PRIVATE" '[.value[] | select(.app_bundle != $b)] | length')" 0 \
  "nothing else is listed from them"
if printf '%s' "$ANSWER" | grep -q -e "$TAMIL" -e "$TOKEN"; then
  echo "the elements hold the page's title or its cookie" >&2
  exit 1
fi
exec 7>&- 8<&-
wait "$SESS_PID" 2>/dev/null || true
SESS_PID=""

# ---- private_writes_nothing_to_disk (after)
browser_stop
snap >"$TMP/after.txt"
if ! diff -u "$TMP/before.txt" "$TMP/after.txt" >&2; then
  echo "the profile changed during the private visits" >&2
  exit 1
fi
find "$HOME" -type f | sort >"$TMP/home-after.txt"
echo "new files under the home folder during the private visits:"
comm -13 "$TMP/home-before.txt" "$TMP/home-after.txt" | sed "s|^$HOME/|  |" || true
if comm -13 "$TMP/home-before.txt" "$TMP/home-after.txt" | grep -i -e webkit -e pikko; then
  echo "a private window wrote a WebKit or Plutos file under the home folder" >&2
  exit 1
fi
if grep -r -l -a -e "$TOKEN" -e "$TAMIL" "$HOME" 2>/dev/null; then
  echo "the private cookie or the Tamil title reached a file under the home folder" >&2
  exit 1
fi
# Closed: a private window in the next browser has no cookie either.
browser_start browser3.log --private-window "$SITE/echo?from=c"
rig_wait '[ -n "$(request_from c)" ]' 60 || { echo "the third private window never loaded the page" >&2; exit 1; }
rig_assert_eq "$(request_from c | jq -r .cookie)" "" "after the browser closed, its private cookie is gone"
# ---- private_start_never_opens_the_profile: the killed browser's run-only
# list is cleared by the next private start.
for d in $RUN_DIRS2; do
  [ ! -e "$d" ] || { echo "a killed private browser's run-only list was left: $d" >&2; exit 1; }
done
browser_stop
echo "private windows write nothing and share nothing"

# ---- private_hidden_whole_in_tamil, beside an ordinary window
# One process draws both, in the browser's unit as the dock starts it, so
# the accessibility bus and the unit show the private window under the
# ordinary window's app: it must still never be read.
BROWSER="$AS_BROWSER" PIKKO_BROWSER_TEST_COPY_TITLE=1 browser_start browser4.log "$SITE/echo?from=o"
rig_wait '[ -n "$(request_from o)" ]' 60 || { echo "the ordinary window never loaded the page" >&2; exit 1; }
rig_wait '[ -n "$(wins "$ORDINARY")" ]' 20 || { echo "no ordinary browser window" >&2; exit 1; }
TAMIL_BEFORE="$(requests /tamil | grep -c . || true)"
timeout 20 "$AS_BROWSER" --private-window "$SITE/tamil" >>"$TMP/browser-remote.log" 2>&1
rig_wait '[ "$(requests /tamil | grep -c .)" -gt "$TAMIL_BEFORE" ]' 60 \
  || { echo "the private window beside the ordinary one never loaded the Tamil page" >&2; exit 1; }
sleep 2
# ---- private_title_stays_locked: the hook copied the Tamil title into the
# window's; it went back at once.
grep -q "pikko-browser: test hook copied the page title into the window's" "$TMP/browser4.log" \
  || { echo "the test hook never copied the page title (so the lock went untested)" >&2; exit 1; }
LAST_PRIVATE="$(wins "$PRIVATE" | jq -c 'select(.x != null and .title != null)' | tail -n 1)"
rig_assert_eq "$(printf '%s' "$LAST_PRIVATE" | jq -r .title)" "$PRIVATE_TITLE" \
  "a page title copied into the private window's title is undone"
dump mixed
[ -n "$(nodes mixed | jq -c --arg k "window.$ORDINARY" 'select(.key == $k)')" ] \
  || { echo "the ordinary window is not in the PAP dump" >&2; nodes mixed | jq -c '{key, role, name}' | head -n 20 >&2; exit 1; }
# Both windows are in the browser's unit, as the dock starts it, and the
# browser may be read: the ordinary window is read, so what follows shows
# the private one is hidden for being private, not for being unreadable.
rig_assert_eq "$(nodes mixed | jq -r --arg k "window.$ORDINARY" 'select(.key == $k) | (.children // []) | length > 0')" true \
  "beside the private window, the ordinary window is read"
rig_assert_eq "$(nodes mixed | jq -c 'select(.role == "Window" and (((.states // 0) / 1024 | floor) % 2 == 1) and ((.children // []) | length == 0) and (.key == null))' | grep -c . || true)" 1 \
  "the private window is the one window hidden whole"
if grep -q -e "$TAMIL" -e "$PRIVATE" "$TMP/mixed.jsonl"; then
  echo "beside an ordinary window, the private page was read" >&2
  exit 1
fi
# The screenshot path beside the ordinary window. beside_elements NAME
# [VAR=VALUE…]: one helper session (its environment given), one elements
# call, and what must hold of the answer.
beside_elements() {
  local name="$1"
  shift
  mkfifo "$TMP/$name.in" "$TMP/$name.out"
  env "$@" python3 desktop/docker/rig/helper_session.py "$HELPER" --fake-guard "$TMP/guard.json" <"$TMP/$name.in" >"$TMP/$name.out" 2>"$TMP/sess.err" &
  SESS_PID=$!
  exec 7>"$TMP/$name.in" 8<"$TMP/$name.out"
  ask '{"op":"elements"}' || { echo "the helper did not answer elements" >&2; exit 1; }
  rig_assert_eq "$(printf '%s' "$ANSWER" | jq -r .kind)" elements "elements answers with a list"
  if printf '%s' "$ANSWER" | grep -q -e "$TAMIL"; then
    echo "beside an ordinary window, the private page reached the elements" >&2
    exit 1
  fi
  # Inside the private window's rectangle: must-hide windows only, and
  # exactly one with the private app id. The helper walks only the
  # accessibility windows it pairs with a readable compositor window, so
  # nothing of the private window's is read, whatever its title.
  INSIDE="$(printf '%s' "$ANSWER" | jq -c --argjson r "$LAST_PRIVATE" '[.value[] | select(.frame.x >= $r.x - 16 and .frame.y >= $r.y - 16
    and .frame.x + .frame.width <= $r.x + $r.width + 16 and .frame.y + .frame.height <= $r.y + $r.height + 16)]')"
  rig_assert_eq "$(printf '%s' "$INSIDE" | jq --arg b "$PRIVATE" '[.[] | select(.secure and .role == "AXWindow" and .app_bundle == $b)] | length')" 1 \
    "exactly one must-hide window with the private app id covers the private window"
  # The ordinary window lies under the private one, offset a little, and its
  # chrome (a web view since Task 45b) is on the accessibility bus: its own
  # elements, named by its own title, can fall inside the rectangle. Anything
  # else there is the private window's.
  rig_assert_eq "$(printf '%s' "$INSIDE" | jq -c '[.[] | select((.secure and .role == "AXWindow" and .name == "") or (.window_title | test("(^| – )Plutos Browser$")) | not)]')" "[]" \
    "nothing of the private window inside its rectangle is listed"
  rig_assert_eq "$(printf '%s' "$ANSWER" | jq -c --arg t "$TAMIL" '[.value[] | select(.name == "Private" or (.window_title | contains($t)))]')" "[]" \
    "neither the private window's bar nor its page title is listed anywhere"
  echo "$name: elements in the private window's rectangle: $(printf '%s' "$INSIDE" | jq -c '[.[] | {app_bundle, role, secure}]')"
  exec 7>&- 8<&-
  wait "$SESS_PID" 2>/dev/null || true
  SESS_PID=""
}
beside_elements sess2
# ---- private_unread_whatever_its_title: the same with the walker's own
# check of each accessibility window's title off (a test-hooks switch), as
# if the private window's title held no never-show word. It stays unread
# for its app id alone: the helper never walks an accessibility window that
# isn't drawn as a readable compositor window.
beside_elements sess3 PIKKO_HELPER_TEST_NO_TITLE_GUARD=1
grep -q "test hook: the walker's title guard is off" "$TMP/sess.err" \
  || { echo "the helper never turned its title guard off (so the app-id rule went untested)" >&2; exit 1; }
browser_stop

# ---- the control: the same Tamil page in an ordinary window is read.
# It runs with a changed list (one more rule), for old_lists_are_deleted.
jq '. + [{"trigger": {"url-filter": "^https?://127\\.0\\.0\\.9[:/]"}, "action": {"type": "block"}}]' \
  "$PIKKO_BROWSER_FILTERS" >"$TMP/trackers-b.json"
TAMIL_BEFORE="$(requests /tamil | grep -c . || true)"
BROWSER="$AS_BROWSER" PIKKO_BROWSER_FILTERS="$TMP/trackers-b.json" browser_start browser5.log "$SITE/tamil"
rig_wait '[ "$(requests /tamil | grep -c .)" -gt "$TAMIL_BEFORE" ]' 60 || { echo "the ordinary window never loaded the Tamil page" >&2; exit 1; }
rig_wait '[ -n "$(wins "$ORDINARY")" ]' 20 || { echo "no ordinary browser window" >&2; exit 1; }
sleep 2
dump ordinary
ORD="$(nodes ordinary | jq -c --arg k "window.$ORDINARY" 'select(.key == $k)')"
[ -n "$ORD" ] || { echo "the ordinary window is not in the PAP dump" >&2; nodes ordinary | jq -c '{key, role, name}' | head -n 20 >&2; exit 1; }
rig_assert_eq "$(printf '%s' "$ORD" | jq -r '(.children // []) | length > 0')" true "the ordinary window is read"
# The page's own words reach the bridge only once WebKit's accessibility
# tree is readable (in the rig its sandboxed web process doesn't publish
# one), or once Task 45g makes pages PAP sources. Until then the checks
# above that no Tamil text appears hold trivially for the page's body; the
# window checks (hidden whole, no name, no key, the fixed title) don't.
if grep -q "$TAMIL" "$TMP/ordinary.jsonl"; then
  echo "control: the Tamil page in an ordinary window is read"
else
  echo "control: WebKit's page content is not on the accessibility bus here; the text checks hold trivially"
fi

# ---- old_lists_are_deleted
grep -q "pikko-browser: tracker list trackers-[0-9a-f]* on (5 rules)" "$TMP/browser5.log" \
  || { echo "the changed list is not on" >&2; exit 1; }
rig_wait 'grep -q "pikko-browser: tracker list trackers-[0-9a-f]* removed" "$TMP/browser5.log"' 20 \
  || { echo "the old compiled list was not removed" >&2; ls -la "$PROFILE_CACHE/filters" >&2; exit 1; }
rig_assert_eq "$(find "$PROFILE_CACHE/filters" -type f | grep -c .)" "$COMPILED_FILES" \
  "one compiled list is kept, the changed one"
browser_stop

# ---- list_failure_is_shown
NOTICE="The tracker list couldn't be loaded; tracking prevention is still on."
printf '%s\n' '[{"trigger": {"url-filter": "x"}, "action": {"type": "redirect", "redirect": {"url": "https://e.example/"}}}]' >"$TMP/bad.json"
BROWSER="$AS_BROWSER" PIKKO_BROWSER_FILTERS="$TMP/bad.json" browser_start browser6.log "$SITE/echo?from=n"
rig_wait '[ -n "$(request_from n)" ]' 60 || { echo "with a refused list, the page never loaded" >&2; exit 1; }
grep -q "pikko-browser: tracker list refused" "$TMP/browser6.log" || { echo "the bad list was not refused" >&2; exit 1; }
sleep 2
dump notice
grep -q -F "$NOTICE" "$TMP/notice.jsonl" \
  || { echo "the window doesn't say the list is off" >&2; nodes notice | jq -c '{role, name}' | head -n 30 >&2; exit 1; }
browser_stop

# ---- private_start_never_opens_the_profile: said so in its log.
grep -q "pikko-browser: tracker list trackers-[0-9a-f]* compiled for this run only" "$TMP/browser3.log" \
  || { echo "a browser started for a private window didn't compile its own run-only list" >&2; exit 1; }

echo "browser private OK"
