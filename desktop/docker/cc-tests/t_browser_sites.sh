#!/usr/bin/env bash
# Plutos Browser reads a page for the assistant only on a site the person
# allowed (Task 45h), on a live pikko-labwc session: the real shell tells the
# browser which sites (pap-rights.toml's [sites], through the compositor's
# set_sites), and the real helper (drive's pap-dump, as a session that
# decided the sites in DRIVE_PAP_SITES) is the gate. Two local sites,
# http://localhost:A (allowed) and http://localhost:B (not).
#   allowed_site_is_read_in_a_release_build  the build without test hooks
#     reads site A's page: its words under the browser's Document node,
#     which carries site A
#   site_not_allowed_is_dropped_with_its_title_hidden  a tab on site B in
#     front: one hidden Document node with site B, nothing of the page, and
#     its title in neither the window's title nor the tab strip
#   helper_is_the_gate  the test-hooks build told to read both sites: a
#     session that allowed only A gets nothing of B
#   removing_a_site_in_settings_takes_effect_without_a_restart  Settings
#     turns site A off: the shell saves it and tells the browser, which stops
#     reading the page and naming its tab at once (the helper still allows
#     it here); on again, it is read again, the same browser all along
#   private_window_is_never_read  a private window on site A: nothing of it,
#     while the ordinary window's page is read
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

TMP="$(mktemp -d /tmp/cc-browser-sites.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; rig_down; chmod -R u+w "$TMP" 2>/dev/null; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP"/browser*.log "$TMP"/*.err "$RIG_OUT/shell.log" "$TMP/settings.out"; do
    [ -e "$f" ] || continue
    echo "--- $f (last 30 lines)" >&2
    tail -n 30 "$f" | cut -c -600 >&2
  done
  for f in "$TMP"/*.jsonl; do
    [ -e "$f" ] || continue
    echo "--- $f (nodes)" >&2
    jq -c '.nodes[]? | {id, role, key, name, site}' "$f" 2>/dev/null | head -n 60 | cut -c -300 >&2 || true
  done
  echo "--- pap-rights.toml" >&2
  cat "$RIGHTS" >&2 2>/dev/null || true
  echo "--- labwc log" >&2
  tail -n 20 "$RIG_OUT/labwc.log" >&2 2>/dev/null || true
}
fail() { echo "$*" >&2; exit 1; }

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
BROWSER_ID=org.pikkoos.Browser
rand() { od -An -N6 -tx1 /dev/urandom | tr -d ' \n'; }
WORD_A="siteaword$(rand)"
WORD_B="sitebword$(rand)"
WORD_P="privword$(rand)"

shell_build
app_build
# The build without test hooks, kept aside; then the test-hooks build.
cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser
cp "$PWD/desktop/target/debug/pikko-browser" "$TMP/pikko-browser-release"
cargo build --quiet --manifest-path desktop/Cargo.toml -p pikko-browser --features test-hooks
HOOKS_BROWSER="$PWD/desktop/target/debug/pikko-browser"
pap_build "$TMP/pap"
# Runs a browser build as the dock would: in org.pikkoos.Browser's unit.
as_browser() { # BIN NAME
  cat >"$TMP/pap/bin/as-browser-$2" <<E2
#!/usr/bin/env bash
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-$BROWSER_ID@%s.service\n' "\$\$" >"$TMP/pap/cgroups/\$\$"
exec "$1" "\$@"
E2
  chmod +x "$TMP/pap/bin/as-browser-$2"
  echo "$TMP/pap/bin/as-browser-$2"
}
AS_RELEASE="$(as_browser "$TMP/pikko-browser-release" release)"
AS_HOOKS="$(as_browser "$HOOKS_BROWSER" hooks)"

# ---- the local sites: /news (site A), /bank (site B), /quiet (the private
# window's), each with a word to find and a title
cat >"$TMP/server.py" <<'PY'
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TITLE, WORD = sys.argv[1], sys.argv[2]
PAGE = """<!doctype html><html lang=en><title>%s</title>
<h1>Front page</h1><p>The word is %s.</p><a href="/">Home</a></html>"""

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        data = (PAGE % (TITLE, WORD)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

srv = ThreadingHTTPServer(("0.0.0.0", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
PY

rig_up --trusted
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME="$HOME/.cache"
mkdir -p "$HOME"
export PIKKO_BROWSER_FILTERS="$PWD/desktop/apps/browser/data/filters/test-trackers.json"
serve() { # NAME TITLE WORD: sets PORT
  rig_spawn python3 "$TMP/server.py" "$2" "$3" >"$TMP/$1.port"
  rig_wait '[ -s "$TMP/'"$1"'.port" ]' 10 || fail "the $1 server did not start"
  PORT="$(head -n 1 "$TMP/$1.port")"
}
serve a "Morning news" "$WORD_A"
SITE_A="http://localhost:$PORT"
serve b "Bank login" "$WORD_B"
SITE_B="http://localhost:$PORT"
serve p "Quiet page" "$WORD_P"
SITE_P="http://localhost:$PORT"

# The person allowed site A, saved; nobody was asked about B.
RIGHTS="$XDG_CONFIG_HOME/pikko/pap-rights.toml"
printf '\n[sites."%s"]\nsee = true\nsee_text = true\nact = true\nbrowser = "%s"\n' "$SITE_A" "$BROWSER_ID" >>"$RIGHTS"
printf '\n[sites."%s"]\nsee = true\nsee_text = true\nact = true\nbrowser = "%s"\n' "$SITE_P" "$BROWSER_ID" >>"$RIGHTS"
# The shell lets this pikko-app call SetRights (test-hooks builds).
PIKKO_TEST_APPS_DIR="$(dirname "$APP_BIN")"
export PIKKO_TEST_APPS_DIR
shell_start

echo '{}' >"$TMP/guard.json"
# dump OUT [SITES]: one PapRead of the whole desktop, the helper waiting 3 s
# for trees, as a session that decided SITES (a JSON object; site A by default).
dump() {
  local sites="${2:-}"
  [ -n "$sites" ] || sites="{\"$SITE_A\": 7}"
  DRIVE_PAP_SITES="$sites" "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 \
    >"$TMP/$1.jsonl" 2>"$TMP/$1.err" || fail "$1: the read failed"
}
nodes() { jq -c '.nodes[]?' "$TMP/$1.jsonl"; }
by_key() { nodes "$1" | jq -c --arg k "$2" 'select(.key == $k)' | tail -n 1; }
has() { grep -qF "$2" "$TMP/$1.jsonl"; }
# The browser's Document node: a child of a Tab node.
page_doc() {
  jq -s -c '[.[] | .nodes[]?] as $all
    | [$all[] | select(.role == "Tab") | (.children // [])[]] as $kids
    | $all[] | select(.role == "Document" and (.id as $i | $kids | index($i) != null))' "$TMP/$1.jsonl" | tail -n 1
}
window_name() { by_key "$1" "window.$BROWSER_ID" | jq -r '.name // ""'; }
# Reads until CHECK (a command on the dump's name) holds, at most 10 times.
read_until() { # NAME CHECK WHAT [SITES]
  local n=0
  until dump "$1" "${4:-}" && eval "$2 $1"; do
    n=$((n + 1))
    [ "$n" -lt 10 ] || fail "$3"
  done
}
reads_a() { has "$1" "$WORD_A"; }
has_b() { has "$1" "$WORD_B"; }
front_is_b() { page_doc "$1" | jq -e --arg s "$SITE_B" '.site == $s' >/dev/null; }
front_is_a() { page_doc "$1" | jq -e --arg s "$SITE_A" '.site == $s' >/dev/null; }
quiet_a() { front_is_a "$1" && ! has "$1" "$WORD_A"; }

# ---- allowed_site_is_read_in_a_release_build
rig_spawn "$AS_RELEASE" "$SITE_A/news" >"$TMP/browser-release.log" 2>&1
BROWSER_PID="$RIG_LAST_PID"
read_until release reads_a "the release build never let the helper read the allowed site's words"
DOC="$(page_doc release)"
[ -n "$DOC" ] || fail "no Document node of the browser's above the page"
rig_assert_eq "$(printf '%s' "$DOC" | jq -r '.site')" "$SITE_A" "the page's node carries the site the browser stamped"
rig_assert_eq "$(printf '%s' "$DOC" | jq '(.children // []) | length')" 1 "the page's tree is under it"
rig_assert_eq "$(nodes release | jq -c 'select(.site != null)' | grep -c .)" 1 "only the page's node names a site"
by_key release browser.tab.0 | jq -e '.name == "Morning news"' >/dev/null || fail "the allowed tab's title is not in the tab strip: $(by_key release browser.tab.0)"
echo "ok: allowed_site_is_read_in_a_release_build"

# ---- site_not_allowed_is_dropped_with_its_title_hidden (a second launch opens
# a tab on site B, in front)
timeout 20 "$AS_RELEASE" "$SITE_B/bank" >>"$TMP/browser-release.log" 2>&1 || fail "the second launch didn't hand its address on"
read_until release-b front_is_b "the tab on site B never came to the front"
for i in 1 2 3; do
  dump "release-b$i"
  front_is_b "release-b$i" || fail "release-b$i: site B's tab is not in front"
  has "release-b$i" "$WORD_B" && fail "the helper read the words of a site nobody allowed"
  has "release-b$i" "Bank login" && fail "site B's title reached the helper"
done
DOC="$(page_doc release-b3)"
rig_assert_eq "$(printf '%s' "$DOC" | jq -r '[(.name // ""), ((.children // []) | length | tostring), ((((.states // 0) / 1024) | floor) % 2 == 1 | tostring)] | join("|")')" \
  "|0|true" "site B's page is one hidden node with no name and nothing under it"
rig_assert_eq "$(window_name release-b3)" "" "the window's title is left out"
for k in browser.tab.0 browser.tab.1; do
  rig_assert_eq "$(by_key release-b3 "$k" | jq -r '.name // ""')" "" "$k has no title for the assistant"
done
has release-b3 "Morning news" && fail "site A's title reached the helper while site B's page is in front"
echo "ok: site_not_allowed_is_dropped_with_its_title_hidden"

# ---- removing_a_site_in_settings_takes_effect_without_a_restart (site A in
# front again, in a third tab of the same browser)
timeout 20 "$AS_RELEASE" "$SITE_A/news" >>"$TMP/browser-release.log" 2>&1 || fail "the third launch didn't hand its address on"
read_until release-a2 reads_a "site A's page was not read again in a new tab"
# Settings reads a copy of the shell's file it can't write: what lands in the
# shell's file came through SetRights.
SETTINGS_CONFIG="$TMP/settings-config"
mkdir -p "$SETTINGS_CONFIG/pikko"
cp "$RIGHTS" "$SETTINGS_CONFIG/pikko/pap-rights.toml"
chmod 0444 "$SETTINGS_CONFIG/pikko/pap-rights.toml"
chmod 0555 "$SETTINGS_CONFIG/pikko"
APP_BUS=org.pikkoos.Settings
rig_spawn env XDG_CONFIG_HOME="$SETTINGS_CONFIG" PIKKO_APP_TEST_PAGE=testapp "$APP_BIN" settings >"$TMP/settings.out" 2>&1
rig_wait 'app_bus_up' 30 || fail "Settings did not start"
set_site() { # SITE ON
  local reply
  reply="$(app_call_as settings "{\"id\":1,\"body\":{\"call\":\"ai_pap_set\",\"args\":{\"app_id\":\"$1\",\"rights\":{\"see\":$2,\"see_text\":$2,\"act\":$2,\"pixels\":false,\"teach\":false}}}}")"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Settings' change is taken: $reply"
}
saved_see() { # SITE: the shell's file's see for it
  python3 -I -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["sites"][sys.argv[2]].get("see", False))' "$RIGHTS" "$1"
}
set_site "$SITE_A" false
rig_wait '[ "$(saved_see "$SITE_A")" = False ]' 10 || fail "the shell didn't save Settings' change"
# The browser stops at once, the same process: even a session that still
# allows the site gets nothing of the page, nor its tab's title.
read_until release-off quiet_a "the browser kept reading the page after Settings took the site away"
has release-off "Morning news" && fail "the tab strip still names the page the person took away"
kill -0 "$BROWSER_PID" 2>/dev/null || fail "the browser is not the one started at first"
# On again: read again, without a restart.
set_site "$SITE_A" true
rig_wait '[ "$(saved_see "$SITE_A")" = True ]' 10 || fail "the shell didn't save Settings' second change"
read_until release-on reads_a "the page was not read again once the site was allowed again"
kill -0 "$BROWSER_PID" 2>/dev/null || fail "the browser restarted"
echo "ok: removing_a_site_in_settings_takes_effect_without_a_restart"

# ---- private_window_is_never_read (its site allowed too)
timeout 20 "$AS_RELEASE" --private-window "$SITE_P/quiet" >>"$TMP/browser-release.log" 2>&1 || fail "the private window wasn't asked for"
# A window hidden whole, as never-show ones are: no key, no name, nothing
# under it.
private_seen() {
  [ "$(nodes "$1" | jq -c 'select(.role == "Window" and .key == null and (((.states // 0) / 1024) | floor) % 2 == 1)' | grep -c .)" -ge 1 ]
}
read_until private private_seen "the private window never showed in the tree as a window hidden whole" "{\"$SITE_A\": 7, \"$SITE_P\": 7}"
for i in 1 2 3; do
  dump "private$i" "{\"$SITE_A\": 7, \"$SITE_P\": 7}"
  has "private$i" "$WORD_P" && fail "the private window's page reached the helper"
  has "private$i" "Quiet page" && fail "the private window's title reached the helper"
  has "private$i" "$SITE_P" && fail "the private window's site reached the helper"
done
echo "ok: private_window_is_never_read"
kill "$BROWSER_PID" 2>/dev/null || true
wait "$BROWSER_PID" 2>/dev/null || true
# (The shell and Settings draw with WebKit too: only the browser is waited
# for, and its name on the bus.)
rig_wait '! kill -0 "$BROWSER_PID" 2>/dev/null' 20 || fail "the browser didn't stop"
rig_wait '! rig_bus_has session org.pikkoos.Browser' 20 || fail "the browser's name outlived it"

# ---- helper_is_the_gate: the test-hooks build reads both sites' pages
# (PIKKO_BROWSER_TEST_SITES), but the session allowed only A
PIKKO_BROWSER_TEST_SITES="$SITE_A,$SITE_B" rig_spawn "$AS_HOOKS" "$SITE_B/bank" >"$TMP/browser-hooks.log" 2>&1
HOOKS_PID="$RIG_LAST_PID"
read_until hooks-b front_is_b "the test-hooks build's tab on site B was never read"
# Allowed by the session too: the browser does send it.
read_until hooks-both has_b "the test-hooks build never sent site B's page" "{\"$SITE_A\": 7, \"$SITE_B\": 7}"
for i in 1 2 3; do
  dump "hooks-gate$i"
  has "hooks-gate$i" "$WORD_B" && fail "the helper let a page through that the session never allowed"
done
rig_assert_eq "$(page_doc hooks-gate3 | jq -r '[.site, ((.children // []) | length | tostring)] | join("|")')" \
  "$SITE_B|0" "the helper closed the page the browser sent"
echo "ok: helper_is_the_gate"
kill "$HOOKS_PID" 2>/dev/null || true
wait "$HOOKS_PID" 2>/dev/null || true
