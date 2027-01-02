#!/usr/bin/env bash
# The business starter kit in the thread (SPEC-0037, slice 1), end to end:
# the pikko CLI, agentd (--fake-system --fake-cloud, test hooks) and a
# practice tutoring site served on this computer. PIKKO_TEST_SITE_ORIGIN (debug
# test builds only) sends agentd's reads there; the address the person types
# is still maya-tutoring.example.
#   the_ask_gets_the_website_question
#   the_address_gets_a_question_and_nothing_is_read_before_read_it
#   read_it_reads_only_the_site_and_offers_the_kit
#   set_these_up_makes_the_files_with_the_details_and_undo_removes_them
#   device_only_fetches_nothing
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-business.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in agentd site; do echo "--- $f log" >&2; tail -n 40 "$TMP/$f.log" >&2 2>/dev/null || true; done; }; rig_down; rm -rf "$TMP"' EXIT

cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli
cargo build --quiet --manifest-path core/Cargo.toml -p agentd --features test-hooks
PIKKO="$PWD/core/target/debug/pikko"
AGENTD_BIN="$PWD/core/target/debug/agentd"

# The practice site: the saved tutoring site the unit tests read.
mkdir -p "$TMP/site"
cp core/pikko-agent/tests/data/business/maya/*.html "$TMP/site/"
PORT="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"

# No compositor: agentd, the CLI and the practice site need only a runtime
# folder and a private session bus.
export XDG_RUNTIME_DIR="$TMP/run" XDG_CONFIG_HOME="$TMP/run/config"
mkdir -p -m 700 "$XDG_RUNTIME_DIR" && mkdir -p "$XDG_CONFIG_HOME"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
rig_spawn dbus-daemon --session --nofork --nopidfile --address="$DBUS_SESSION_BUS_ADDRESS"
rig_wait '[ -S "$XDG_RUNTIME_DIR/bus" ]' 10 || { echo "session bus did not start" >&2; exit 1; }
rig_spawn python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$TMP/site" >"$TMP/site.log" 2>&1
rig_wait "python3 -c 'import urllib.request; urllib.request.urlopen(\"http://127.0.0.1:$PORT/\")'" 15 ||
  { echo "the practice site did not start" >&2; exit 1; }
: >"$TMP/site.log"
requests() { grep -c '"GET ' "$TMP/site.log" || true; }

rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
PIKKO_TEST_SITE_ORIGIN="http://127.0.0.1:$PORT" rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud >>"$TMP/agentd.log" 2>&1
rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || { echo "agentd did not start" >&2; exit 1; }
# The socket comes first; agentd makes the practice home (fake-home, with its
# files) after it, and answers requests only once that is done. So wait for an
# answer before reading Documents (#765). Each try has its own time limit, in
# case a request is taken but not answered.
rig_wait 'timeout 5 "$PIKKO" history' 30 ||
  { echo "agentd opened its socket but did not answer within 30 s" >&2; exit 1; }
DOCS="$XDG_RUNTIME_DIR/pikko/fake-home/Documents"
list_docs() { find "$DOCS" -maxdepth 1 -type f -printf '%f\n' | sort; }
BEFORE="$(list_docs)"

has() { # has TEXT WANT MSG
  grep -qF -- "$2" <<<"$1" || { echo "RIG ASSERT FAILED: $3: '$2' not in:" >&2; echo "$1" >&2; exit 1; }
}
approve_id() { sed -n 's/^To go ahead, run: pikko approve \(.*\)$/\1/p' <<<"$1" | head -n 1; }

# ---- the_ask_gets_the_website_question
out="$("$PIKKO" ask "set up Plutos for my business" 2>&1 || true)"
has "$out" "What's your business's website?" "the website question"
rig_assert_eq "$(requests)" 0 "nothing read for the question"
echo "ok: the_ask_gets_the_website_question"

# ---- the_address_gets_a_question_and_nothing_is_read_before_read_it
out="$("$PIKKO" ask "maya-tutoring.example" 2>&1 || true)"
has "$out" "Read up to 5 public pages of maya-tutoring.example?" "the read question"
READ_ID="$(approve_id "$out")"
[ -n "$READ_ID" ] || { echo "no approval id in: $out" >&2; exit 1; }
sleep 0.5
rig_assert_eq "$(requests)" 0 "nothing read before Read it"
echo "ok: the_address_gets_a_question_and_nothing_is_read_before_read_it"

# ---- read_it_reads_only_the_site_and_offers_the_kit
out="$("$PIKKO" approve "$READ_ID" 2>&1 || true)"
has "$out" "Maya's Maths Tutoring: a starter kit for tutoring" "the kit card's title"
has "$out" "Address: 12 Park Row, Leeds, LS1 5AB (from Contact)" "where the address came from"
has "$out" "Make “Invoice for lessons” in Documents, with your details" "the invoice is offered"
KIT_ID="$(approve_id "$out")"
[ -n "$KIT_ID" ] || { echo "no approval id in: $out" >&2; exit 1; }
n="$(requests)"
[ "$n" -ge 2 ] && [ "$n" -le 5 ] || rig_assert_eq "$n" "2 to 5" "pages read"
if grep -q 'GET /login' "$TMP/site.log"; then
  echo "RIG ASSERT FAILED: the sign-in page was read" >&2
  exit 1
fi
rig_assert_eq "$(list_docs)" "$BEFORE" "nothing made before Set these up"
echo "ok: read_it_reads_only_the_site_and_offers_the_kit"

# ---- set_these_up_makes_the_files_with_the_details_and_undo_removes_them
out="$("$PIKKO" approve "$KIT_ID" 2>&1 || true)"
has "$out" "I set up your starter kit in Documents" "the kit is set up"
for f in "Invoice for lessons.pikkodoc" "Letter to parents.pikkodoc" "Lesson timetable.pikkosheet"; do
  [ -f "$DOCS/$f" ] || { echo "RIG ASSERT FAILED: no $f in Documents" >&2; ls "$DOCS" >&2; exit 1; }
done
body="$(python3 -c 'import sys, zipfile; print(zipfile.ZipFile(sys.argv[1]).read("body.json").decode())' "$DOCS/Invoice for lessons.pikkodoc")"
has "$body" "Maya's Maths Tutoring" "the name is in the invoice"
has "$body" "12 Park Row, Leeds, LS1 5AB" "the address is in the invoice"
"$PIKKO" undo >/dev/null 2>&1 || true
rig_assert_eq "$(list_docs)" "$BEFORE" "undo removes the kit's files"
echo "ok: set_these_up_makes_the_files_with_the_details_and_undo_removes_them"

# ---- device_only_fetches_nothing
"$PIKKO" device-only on >/dev/null
n="$(requests)"
out="$("$PIKKO" ask "set up Plutos for my business at maya-tutoring.example" 2>&1 || true)"
has "$out" "This device only" "device only says why"
sleep 0.5
rig_assert_eq "$(requests)" "$n" "nothing fetched with This device only on"
echo "ok: device_only_fetches_nothing"
