#!/usr/bin/env bash
# Plutos Browser (Task 45c): tabs come back after a crash, typing in the address
# bar sends nothing, a link with a target opens a tab, and a replaced WebKitGTK
# shows the restart bar. The browser is driven through its test-hooks control
# folder (PIKKO_BROWSER_TEST_CONTROL): each NNNN.json there is one call, as the
# chrome would send it, and the browser writes NNNN.reply and state.json.
#   crash_restores_tabs
#   suggestions_never_leave_the_computer
#   link_with_target_opens_a_tab_not_a_window
#   new_tab_page_is_seen (the chrome's own page, with the sites opened often,
#     is on the screen until the tab opens a page)
#   library_change_shows_restart_bar
#   crash_never_resends_a_form (the session file keeps addresses, never what
#     a page was sent, and a restored tab loads its address with a GET)
#   reopen_never_resends_a_form (a reopened tab loads its address with a GET)
#   reload_asks_before_resending_a_form
#   back_to_a_form_page_asks_before_resending
#   navigation_right_after_restore_wins
#   restart_after_update_waits_for_a_page_that_asks
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-btabs.XXXXXX)"
trap 'rc=$?; [ "$rc" -eq 0 ] || { echo "--- browser log"; tail -n 60 "$TMP/browser.log" >&2 || true; echo "--- state"; cat "$TMP/ctl/state.json" >&2 || true; }; rig_down; rm -rf "$TMP"' EXIT
: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"

cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser --features test-hooks
BROWSER="$PWD/desktop/target/debug/pikko-browser"

CTL="$TMP/ctl"
LIB="$TMP/lib/libwebkitgtk-6.0.so.4"
mkdir -p "$CTL" "$TMP/lib" "$TMP/pages" "$TMP/home"
printf 'old' >"$LIB"
export HOME="$TMP/home" XDG_DATA_HOME="$TMP/home/.local/share" XDG_CACHE_HOME="$TMP/home/.cache"
SESSION="$XDG_DATA_HOME/pikko/browser/session.json"

for n in one two three child; do
  printf '<!doctype html><title>Page %s</title><p>%s</p>\n' "$n" "$n" >"$TMP/pages/$n.html"
done
MARKER="form-marker-45c-7731"
printf '<!doctype html><title>Form</title><form method="post" action="/submit"><input name="note" value="%s"><button id="go">Send</button></form>\n' "$MARKER" >"$TMP/pages/form.html"
printf '<!doctype html><title>Ask</title><input id="t"><script>addEventListener("beforeunload", (e) => { e.preventDefault(); e.returnValue = ""; });</script>\n' >"$TMP/pages/ask.html"
printf '<!doctype html><title>Opener</title><a id="a" href="/child.html" target="_blank">Open the child</a>\n' >"$TMP/pages/opener.html"

# One small server: pages from a folder, or (--proxy) a proxy that answers
# nothing and counts every request it sees into a file.
cat >"$TMP/serve.py" <<'PY'
import http.server, os, sys, threading
mode, root, portfile = sys.argv[1], sys.argv[2], sys.argv[3]
lock = threading.Lock()
class Pages(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=root, **k)
    def page(self, title):
        body = ("<!doctype html><title>%s</title><p>%s</p>" % (title, title)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with lock:
            n = int(open(os.environ["POSTS"]).read() or 0) + 1
            open(os.environ["POSTS"], "w").write(str(n))
        self.page("Posted")
    def do_GET(self):
        if self.path.startswith("/submit"):
            self.page("Submit page")
        else:
            super().do_GET()
    def log_message(self, *a):
        pass
class Proxy(http.server.BaseHTTPRequestHandler):
    def count(self):
        with lock:
            n = int(open(root).read() or 0) + 1
            open(root, "w").write(str(n))
        self.send_error(502)
    do_GET = do_POST = do_HEAD = do_CONNECT = do_OPTIONS = count
    def log_message(self, *a):
        pass
s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages if mode == "pages" else Proxy)
open(portfile, "w").write(str(s.server_address[1]))
s.serve_forever()
PY
echo 0 >"$TMP/proxy.count"
echo 0 >"$TMP/posts.count"
export POSTS="$TMP/posts.count"

rig_up
rig_spawn python3 "$TMP/serve.py" pages "$TMP/pages" "$TMP/pages.port"
rig_spawn python3 "$TMP/serve.py" proxy "$TMP/proxy.count" "$TMP/proxy.port"
rig_wait '[ -s "$TMP/pages.port" ] && [ -s "$TMP/proxy.port" ]' 10 || { echo "the servers did not start" >&2; exit 1; }
BASE="http://127.0.0.1:$(cat "$TMP/pages.port")"
PROXY="http://127.0.0.1:$(cat "$TMP/proxy.port")"

SEQ=0
BROWSER_PID=""
# Each test after the first starts from an empty profile, so it never waits
# on the tabs an earlier test left behind.
fresh_profile() { rm -rf "$XDG_DATA_HOME/pikko/browser" "$XDG_CACHE_HOME/pikko/browser"; }
IDLE_MS=""
start_browser() { # [proxy]
  rm -f "$CTL/state.json"
  rig_spawn env PIKKO_BROWSER_TEST_CONTROL="$CTL" PIKKO_BROWSER_TEST_LIBRARY="$LIB" \
    PIKKO_BROWSER_TEST_POLL_MS=200 ${1:+PIKKO_BROWSER_TEST_PROXY="$1"} \
    ${IDLE_MS:+PIKKO_BROWSER_TEST_IDLE_MS="$IDLE_MS"} \
    "$BROWSER" >>"$TMP/browser.log" 2>&1
  BROWSER_PID=$RIG_LAST_PID
  rig_wait '[ -f "$CTL/state.json" ]' 60 || { echo "the browser did not start" >&2; exit 1; }
}
stop_browser() { # the browser and its web processes are gone
  kill "$BROWSER_PID" 2>/dev/null || true
  wait "$BROWSER_PID" 2>/dev/null || true
  # WebKit's processes end after the browser, and may still write into its
  # profile: fresh_profile's rm -rf then finds a folder not empty.
  rig_wait '! pgrep -f "WebKit(Web|Network)Process" >/dev/null' 20 \
    || { echo "WebKit's processes outlived the browser" >&2; pgrep -af WebKit >&2; exit 1; }
}
call() { # JSON → the reply's JSON
  # The count lives in a file: call runs in a subshell ($(...)).
  SEQ=$(($(cat "$TMP/seq" 2>/dev/null || echo 0) + 1))
  echo "$SEQ" >"$TMP/seq"
  local f
  f="$(printf '%s/%04d' "$CTL" "$SEQ")"
  printf '%s' "$1" >"$f.tmp"
  mv "$f.tmp" "$f.json"
  rig_wait '[ -f "$f.reply" ]' 20 || { echo "no reply to $1" >&2; exit 1; }
  cat "$f.reply"
}
ok() { # JSON: the call must succeed
  local r
  r="$(call "$1")"
  [ "$(jq -r '.err' <<<"$r")" = null ] || { echo "refused: $1: $r" >&2; exit 1; }
  jq -c '.ok' <<<"$r"
}
state() { jq -r "$1" "$CTL/state.json"; }
navigate() { ok "{\"call\":\"browser_navigate\",\"args\":{\"input\":\"$1\"}}" >/dev/null; }
new_tab() { ok '{"call":"browser_tab","args":{"op":{"op":"new"}}}' >/dev/null; }
front_title() { jq -r '.front as $f | .tabs[] | select(.id == $f) | .title' "$CTL/state.json"; }
wait_front_title() { rig_wait "[ \"\$(front_title)\" = \"$1\" ]" 20 || { echo "the front tab never showed '$1' (it shows '$(front_title)')" >&2; exit 1; }; }

# ---- crash_restores_tabs
start_browser
rig_assert_eq "$(state '.windows')" 1 "one window"
navigate "$BASE/one.html"
wait_front_title "Page one"
navigate "$BASE/two.html"
wait_front_title "Page two"
new_tab
navigate "$BASE/three.html"
wait_front_title "Page three"
new_tab
navigate "$BASE/child.html"
wait_front_title "Page child"
SECOND="$(state '.tabs[1].id')"
ok "{\"call\":\"browser_tab\",\"args\":{\"op\":{\"op\":\"switch\",\"id\":$SECOND}}}" >/dev/null
rig_assert_eq "$(state '.tabs | length')" 3 "three tabs"
rig_assert_eq "$(state '[.tabs[0].back[]] | join(" ")')" "$BASE/one.html" "the first tab's back list"
# Back lists stay in the running browser only: after a crash each tab comes
# back on its address, never with WebKit's saved state (which can hold form data).
shape() { jq -c '.front as $f | {urls: [.tabs[].url], front: ([.tabs[].id] | index($f))}' "$CTL/state.json"; }
rig_assert_eq "$(state '.front')" "$SECOND" "the second tab is in front"
want="$(shape)"
# The session file is written on every tab change; wait for the last one.
rig_wait '[ "$(jq -r ".windows[0].front" "$SESSION")" = 1 ] && [ "$(jq -r ".windows[0].tabs | length" "$SESSION")" = 3 ]' 10 \
  || { echo "session.json never caught up" >&2; exit 1; }
kill -9 "$BROWSER_PID"
wait "$BROWSER_PID" 2>/dev/null || true
start_browser
rig_wait '[ "$(state ".tabs | length")" = 3 ]' 20 || { echo "the tabs did not come back" >&2; exit 1; }
rig_assert_eq "$(shape)" "$want" "same tabs and front tab after kill -9"
wait_front_title "Page three"
stop_browser

# ---- suggestions_never_leave_the_computer
fresh_profile
start_browser "$PROXY"
# The proxy is really in use: a page load goes through it.
navigate "http://proxy-check.invalid/"
rig_wait '[ "$(cat "$TMP/proxy.count")" -ge 1 ]' 20 || { echo "the page session does not use the test proxy" >&2; exit 1; }
sleep 1
before="$(cat "$TMP/proxy.count")"
text=""
for letter in p l u t o s o r b i; do
  text="$text$letter"
  r="$(ok "{\"call\":\"browser_suggest\",\"args\":{\"text\":\"$text\"}}")"
  jq -e 'type == "array"' <<<"$r" >/dev/null || { echo "browser_suggest answered $r" >&2; exit 1; }
done
sleep 2
rig_assert_eq "$(cat "$TMP/proxy.count")" "$before" "no request while ten letters were typed"
stop_browser

# ---- link_with_target_opens_a_tab_not_a_window
fresh_profile
start_browser
navigate "$BASE/opener.html"
wait_front_title "Opener"
n="$(state '.tabs | length')"
OPENER="$(state '.front')"
at="$(state "[.tabs[].id] | index($OPENER)")"
ok '{"test":"click","id":"a"}' >/dev/null
rig_wait "[ \"\$(state '.tabs | length')\" = $((n + 1)) ]" 20 || { echo "no tab was opened" >&2; exit 1; }
rig_wait "[ \"\$(state '.tabs[$((at + 1))].url')\" = \"$BASE/child.html\" ]" 20 \
  || { echo "the new tab is not right after its opener: $(state '[.tabs[].url]')" >&2; exit 1; }
rig_assert_eq "$(state '.windows')" 1 "still one window"
stop_browser

# ---- new_tab_page_is_seen
# Two sites, each opened twice: the second one's tile is orange, a colour
# nothing else on the screen has.
fresh_profile
start_browser
LOCAL="http://localhost:$(cat "$TMP/pages.port")"
for _ in 1 2; do
  for page in "$BASE/one.html|Page one" "$LOCAL/two.html|Page two"; do
    navigate "${page%|*}"
    wait_front_title "${page#*|}"
  done
done
start="$(ok '{"call":"browser_start"}')"
rig_assert_eq "$(jq '.sites | length' <<<"$start")" 2 "two sites opened often: $start"
tiles() { # NAME: how many pixels of the second tile's orange (#C6540A) are seen
  rig_shot "$1"
  python3 -I - "$RIG_OUT/$1.png" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB")
print(sum(n for n, c in im.getcolors(1 << 24) if c == (0xC6, 0x54, 0x0A)))
PY
}
rig_assert_eq "$(tiles browser-over-page)" 0 "a page covers the new tab page"
new_tab
rig_wait '[ "$(tiles browser-new-tab)" -gt 500 ]' 20 || { echo "the new tab page is not on the screen" >&2; exit 1; }
navigate "$BASE/three.html"
wait_front_title "Page three"
rig_wait '[ "$(tiles browser-after-new-tab)" = 0 ]' 10 || { echo "the new tab page is still over the page" >&2; exit 1; }
stop_browser

# ---- library_change_shows_restart_bar
fresh_profile
start_browser
rig_assert_eq "$(state '.restart')" false "no restart bar at first"
printf 'new' >"$LIB.dpkg-new"
mv "$LIB.dpkg-new" "$LIB"
rig_wait '[ "$(state ".restart")" = true ]' 10 || { echo "the restart bar never showed" >&2; exit 1; }
stop_browser

posts() { cat "$TMP/posts.count"; }

# ---- crash_never_resends_a_form
fresh_profile
start_browser
navigate "$BASE/form.html"
wait_front_title "Form"
ok '{"test":"click","id":"go"}' >/dev/null
wait_front_title "Posted"
rig_assert_eq "$(posts)" 1 "the form was sent once"
rig_wait '[ "$(jq -r ".windows[0].tabs[0].url" "$SESSION")" = "$BASE/submit" ]' 10 || { echo "session.json never caught up: $(cat "$SESSION")" >&2; exit 1; }
kill -9 "$BROWSER_PID"
wait "$BROWSER_PID" 2>/dev/null || true
# Nothing the page was sent is in the file, not even inside an encoded field.
if grep -q "$MARKER" "$SESSION" || jq -r '.. | .state? // empty | strings' "$SESSION" | while read -r b; do printf '%s' "$b" | base64 -d 2>/dev/null; done | grep -aq "$MARKER"; then
  echo "session.json holds what the form sent" >&2
  exit 1
fi
start_browser
wait_front_title "Submit page"
sleep 2
rig_assert_eq "$(posts)" 1 "restoring the tab did not send the form again"
stop_browser

# ---- reopen_never_resends_a_form
fresh_profile
start_browser
navigate "$BASE/form.html"
wait_front_title "Form"
ok '{"test":"click","id":"go"}' >/dev/null
wait_front_title "Posted"
sent="$(posts)"
new_tab
FORM_TAB="$(state '.tabs[0].id')"
ok "{\"call\":\"browser_tab\",\"args\":{\"op\":{\"op\":\"close\",\"id\":$FORM_TAB}}}" >/dev/null
ok '{"call":"browser_tab","args":{"op":{"op":"reopen"}}}' >/dev/null
wait_front_title "Submit page"
sleep 1
rig_assert_eq "$(posts)" "$sent" "reopening the tab did not send the form again"

# ---- reload_asks_before_resending_a_form
navigate "$BASE/form.html"
wait_front_title "Form"
ok '{"test":"click","id":"go"}' >/dev/null
wait_front_title "Posted"
sent="$(posts)"
ok '{"test":"reload"}' >/dev/null
rig_wait '[ "$(state ".resend")" = "$(state ".front")" ]' 20 || { echo "reloading never asked before sending the form again (resend: $(state '.resend'))" >&2; exit 1; }
sleep 1
rig_assert_eq "$(posts)" "$sent" "nothing was sent before the person answered"
ok '{"call":"browser_resend","args":{"send":false}}' >/dev/null
sleep 1
rig_assert_eq "$(posts)" "$sent" "Don't send sends nothing"
rig_assert_eq "$(state '.resend')" 0 "the question is gone"
ok '{"test":"reload"}' >/dev/null
rig_wait '[ "$(state ".resend")" = "$(state ".front")" ]' 20 || { echo "the second reload never asked" >&2; exit 1; }
ok '{"call":"browser_resend","args":{"send":true}}' >/dev/null
rig_wait '[ "$(posts)" = "$((sent + 1))" ]' 10 || { echo "Send again did not send the form" >&2; exit 1; }

# ---- back_to_a_form_page_asks_before_resending
navigate "$BASE/form.html"
wait_front_title "Form"
ok '{"test":"click","id":"go"}' >/dev/null
wait_front_title "Posted"
navigate "$BASE/one.html"
wait_front_title "Page one"
sent="$(posts)"
ok '{"test":"back"}' >/dev/null
rig_wait '[ "$(state ".resend")" = "$(state ".front")" ]' 20 || { echo "going back to a page a form made never asked (resend: $(state '.resend'))" >&2; exit 1; }
sleep 1
rig_assert_eq "$(posts)" "$sent" "going back sent nothing before the person answered"
ok '{"call":"browser_resend","args":{"send":false}}' >/dev/null
sleep 1
rig_assert_eq "$(posts)" "$sent" "Don't send sends nothing"
stop_browser

# ---- navigation_right_after_restore_wins
fresh_profile
mkdir -p "$(dirname "$SESSION")"
printf '{"version":1,"windows":[{"id":1,"front":0,"tabs":[{"url":"http://lost.invalid/","title":"Lost"}]}]}' >"$SESSION"
start_browser
navigate "$BASE/opener.html"
wait_front_title "Opener"
sleep 2
rig_assert_eq "$(front_title)" "Opener" "the error page of the restored address did not replace the new page"
stop_browser

# ---- restart_after_update_waits_for_a_page_that_asks
# With the idle time cut to a second: a quiet browser restarts by itself
# (state.json's "started" changes), one with a page that asks before
# closing does not, and says so.
fresh_profile
IDLE_MS=1000
start_browser
navigate "$BASE/one.html"
wait_front_title "Page one"
first="$(state '.started')"
printf 'new1' >"$LIB.dpkg-new"
mv "$LIB.dpkg-new" "$LIB"
rig_wait '[ "$(state ".started")" != "$first" ] && [ "$(state ".tabs | length")" = 1 ]' 20 || { echo "a quiet browser did not restart after the update" >&2; exit 1; }
wait_front_title "Page one"
navigate "$BASE/ask.html"
wait_front_title "Ask"
ok '{"test":"click","id":"t"}' >/dev/null
first="$(state '.started')"
printf 'new2' >"$LIB.dpkg-new"
mv "$LIB.dpkg-new" "$LIB"
rig_wait '[ "$(state ".restart")" = true ]' 10 || { echo "the restart bar never showed" >&2; exit 1; }
rig_wait '[ "$(state ".tabs[0].asks")" = true ]' 15 || { echo "the page that asks before closing was never seen" >&2; exit 1; }
sleep 3
rig_assert_eq "$(state '.started')" "$first" "the browser did not restart over a page that asks"
rig_assert_eq "$(front_title)" "Ask" "the page is still there"
stop_browser
IDLE_MS=""

echo "t_browser_tabs ok"
