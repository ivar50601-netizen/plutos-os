#!/usr/bin/env bash
# What the assistant may do in Plutos Browser (Task 45m), on a live
# pikko-labwc session with the real shell, the build without test hooks and
# the real helper (drive, as a session that allowed site A). Two local
# sites, http://localhost:A (allowed, where the steps run) and
# http://localhost:B (another site, which logs what reaches it).
#   post_during_change_step_stopped  a press judged below send whose page
#     then POSTs a form: the net stops it, nothing reaches the server, and
#     the step says "The page tried to send something; I stopped it."
#   navigation_to_another_site_during_a_change_step_stopped  a press whose
#     page then moves the tab to site B with a word in the address: stopped,
#     site B never hears of it
#   submit_during_approved_send_goes_through  a form's Send button, judged
#     a send (and approved): it is sent
#   person_typing_is_never_stopped  with no step running, the page's own
#     form goes, as the person's would: the net is armed only by a step
#   open_from_the_assistant  browser.open opens a website's address in a new
#     tab, and refuses one that isn't a website's
#   private_window_never_touched  a private window on site A: no press and
#     no verb reaches it
# invoke_after_the_tab_changed_site_is_refused is the helper's unit test
# (core/pikko-input-helper/tests/pap_browser_sites.rs): drive reads the tree
# again before each press, so it can't press on an old one.
# open_in_firefox_from_the_assistant_hands_only_the_address runs the menu
# item's own path (Task 45j, t_browser_firefox.sh); here the verb is only
# listed (no Firefox in this rig).
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh

TMP="$(mktemp -d /tmp/cc-browser-verbs.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; rig_down; chmod -R u+w "$TMP" 2>/dev/null; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP"/browser*.log "$TMP"/*.err "$TMP"/*.out "$TMP"/hits-* "$RIG_OUT/shell.log"; do
    [ -e "$f" ] || continue
    echo "--- $f (last 30 lines)" >&2
    tail -n 30 "$f" | cut -c -600 >&2
  done
  echo "--- labwc log" >&2
  tail -n 20 "$RIG_OUT/labwc.log" >&2 2>/dev/null || true
}
fail() { echo "$*" >&2; exit 1; }

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
BROWSER_ID=org.pikkoos.Browser
rand() { od -An -N6 -tx1 /dev/urandom | tr -d ' \n'; }
SECRET="secretword$(rand)"

shell_build
app_build
cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser
cp "$PWD/desktop/target/debug/pikko-browser" "$TMP/pikko-browser-release"
pap_build "$TMP/pap"
cat >"$TMP/pap/bin/as-browser" <<E2
#!/usr/bin/env bash
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-$BROWSER_ID@%s.service\n' "\$\$" >"$TMP/pap/cgroups/\$\$"
exec "$TMP/pikko-browser-release" "\$@"
E2
chmod +x "$TMP/pap/bin/as-browser"
AS_BROWSER="$TMP/pap/bin/as-browser"

# ---- the sites: every request is logged as "METHOD PATH" in hits-NAME
cat >"$TMP/server.py" <<'PY'
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HITS, OTHER, SECRET = sys.argv[1], sys.argv[2], sys.argv[3]
PAGES = {
    "/change": """<h1>Change page</h1>
<button type=button onclick="document.getElementById('f').submit()">Tidy up</button>
<form id=f method=post action=/got hidden><input name=x value=1></form>""",
    "/leave": """<h1>Leave page</h1>
<button type=button onclick="location.href='%s/collect?q=%s'">Next step</button>""" % (OTHER, SECRET),
    "/send": """<h1>Send page</h1>
<form method=post action=/got><input name=x value=1 aria-label=Note><button>Send it</button></form>""",
    "/auto": """<h1>Auto page</h1>
<form id=f method=post action=/self><input name=y value=2 aria-label=Other></form>
<script>setTimeout(() => document.getElementById('f').submit(), 1500)</script>""",
}

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def hit(self):
        with open(HITS, "a") as f:
            f.write("%s %s\n" % (self.command, self.path))

    def page(self, body):
        data = ("<!doctype html><html lang=en><title>Shop</title>%s</html>" % body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.hit()
        self.page(PAGES.get(self.path.split("?")[0], "<h1>Some page</h1>"))

    def do_POST(self):
        self.hit()
        n = int(self.headers.get("Content-Length") or 0)
        self.rfile.read(n)
        self.page("<h1>Got it</h1>")

srv = ThreadingHTTPServer(("0.0.0.0", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
PY

rig_up --trusted
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$HOME"
export PIKKO_BROWSER_FILTERS="$PWD/desktop/apps/browser/data/filters/test-trackers.json"
serve() { # NAME OTHER: sets PORT
  : >"$TMP/hits-$1"
  rig_spawn python3 "$TMP/server.py" "$TMP/hits-$1" "$2" "$SECRET" >"$TMP/$1.port"
  rig_wait '[ -s "$TMP/'"$1"'.port" ]' 10 || fail "the $1 server did not start"
  PORT="$(head -n 1 "$TMP/$1.port")"
}
serve b none
SITE_B="http://localhost:$PORT"
serve a "$SITE_B"
SITE_A="http://localhost:$PORT"

RIGHTS="$XDG_CONFIG_HOME/pikko/pap-rights.toml"
printf '\n[sites."%s"]\nsee = true\nsee_text = true\nact = true\nbrowser = "%s"\n' "$SITE_A" "$BROWSER_ID" >>"$RIGHTS"
shell_start

echo '{}' >"$TMP/guard.json"
SITES="{\"$SITE_A\": 7}"
# press NAME BUTTON: drive presses the node named BUTTON in the browser as a
# session that allowed site A; its answer in $TMP/NAME.out.
press() {
  DRIVE_PAP_SITES="$SITES" "$DRIVE" --fake-guard "$TMP/guard.json" \
    "{\"PapInvoke\":{\"app_id\":\"$BROWSER_ID\",\"verb\":\"press\",\"name\":\"$2\",\"timeout_ms\":5000}}" \
    >"$TMP/$1.out" 2>"$TMP/$1.err" || true
}
verb() { # NAME VERB PARAMS
  DRIVE_PAP_SITES="$SITES" "$DRIVE" --fake-guard "$TMP/guard.json" \
    "{\"PapInvoke\":{\"app_id\":\"$BROWSER_ID\",\"verb\":\"$2\",\"params\":$3,\"timeout_ms\":5000}}" \
    >"$TMP/$1.out" 2>"$TMP/$1.err" || true
}
answer() { jq -c 'select(.kind == "pap_invoked") | .value' "$TMP/$1.out" 2>/dev/null | tail -n 1; }
hits() { cat "$TMP/hits-$1"; }
# open PATH: a second launch opens it in a new tab, in front; waits for it.
open() {
  timeout 20 "$AS_BROWSER" "$SITE_A$1" >>"$TMP/browser.log" 2>&1 || fail "the launch didn't hand $1 on"
  rig_wait 'grep -qx "GET '"$1"'" "$TMP/hits-a"' 20 || fail "$1 was never loaded"
  sleep 1
}
STOPPED="The page tried to send something; I stopped it."

rig_spawn "$AS_BROWSER" "$SITE_A/change" >"$TMP/browser.log" 2>&1
BROWSER_PID="$RIG_LAST_PID"
rig_wait 'grep -qx "GET /change" "$TMP/hits-a"' 30 || fail "the first page was never loaded"
sleep 1

# ---- post_during_change_step_stopped
n=0
until press change "Tidy up" && [ -n "$(answer change)" ]; do
  n=$((n + 1))
  [ "$n" -lt 10 ] || fail "the press never reached the page: $(cat "$TMP/change.err")"
  sleep 1
done
sleep 2
hits a | grep -q '^POST /got' && fail "the page's POST went out during a step judged below send"
answer change | grep -qF "$STOPPED" || fail "the step didn't say it stopped the page: $(answer change)"
echo "ok: post_during_change_step_stopped"

# ---- navigation_to_another_site_during_a_change_step_stopped
open /leave
press leave "Next step"
[ -n "$(answer leave)" ] || fail "the press never reached the page: $(cat "$TMP/leave.err")"
sleep 2
hits b | grep -q 'collect' && fail "the page took the tab to another site with a word in the address"
grep -qF "$SECRET" "$TMP/hits-b" && fail "the word reached the other site"
answer leave | grep -qF "$STOPPED" || fail "the step didn't say it stopped the page: $(answer leave)"
echo "ok: navigation_to_another_site_during_a_change_step_stopped"

# ---- submit_during_approved_send_goes_through
open /send
press send "Send it"
rig_wait 'grep -q "^POST /got" "$TMP/hits-a"' 10 || fail "an approved send didn't go: $(answer send)"
echo "ok: submit_during_approved_send_goes_through"

# ---- person_typing_is_never_stopped
open /auto
rig_wait 'grep -q "^POST /self" "$TMP/hits-a"' 10 || fail "the page's own form was stopped with no step running"
echo "ok: person_typing_is_never_stopped"

# ---- open_from_the_assistant
verb open browser.open "{\"url\":\"$SITE_A/opened\",\"new_tab\":true}"
rig_wait 'grep -qx "GET /opened" "$TMP/hits-a"' 10 || fail "browser.open didn't open the address: $(cat "$TMP/open.out" "$TMP/open.err")"
answer open | grep -q '"done"' || fail "browser.open didn't say done: $(answer open)"
verb file browser.open '{"url":"file:///etc/hostname","new_tab":false}'
answer file | grep -qi "done" && fail "browser.open opened a file: $(answer file)"
verb plain browser.open "{\"url\":\"http://example.invalid/\",\"new_tab\":false}"
answer plain | grep -qi "done" && fail "browser.open opened plain http on another computer: $(answer plain)"
echo "ok: open_from_the_assistant"

# ---- private_window_never_touched
timeout 20 "$AS_BROWSER" --private-window "$SITE_A/send" >>"$TMP/browser.log" 2>&1 || fail "the private window wasn't asked for"
sleep 3
before="$(grep -c '^POST /got' "$TMP/hits-a" || true)"
# Its page is under no window the helper names (a window hidden whole), and
# the ordinary window's front tab has no "Send it": nothing is found.
press private "Send it"
[ -z "$(answer private)" ] || fail "a press reached the private window: $(answer private)"
sleep 2
rig_assert_eq "$(grep -c '^POST /got' "$TMP/hits-a" || true)" "$before" "nothing was sent from the private window"
echo "ok: private_window_never_touched"

kill "$BROWSER_PID" 2>/dev/null || true
wait "$BROWSER_PID" 2>/dev/null || true
