#!/usr/bin/env bash
# Mail (plutos-os#83, slice 1) on a live rig, as the assistant sees it: the
# app runs as Plutos runs an app (its own unit, its rights from the shell),
# with an account already set up (its app password in the test's own keyring,
# a throwaway one) on the practice mail server, and its page's own tree is
# read over the compositor's ring.
#   mail_tree_arrives: the inbox, its folders and its newest mails are in
#     Mail's own tree, and so is the Write button
#   a_read_mail_is_text_for_the_assistant: an HTML mail opened in the window
#     is in the tree as its words, with its pictures from the internet counted
#     as hidden and its link as words, never as an address the page loads
#   password_never_in_the_tree: no read, log or file of this run holds the app
#     password (the keyring's own file is encrypted)
#   no_rights_no_tree: with its rights taken away, Mail's own tree is not used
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

TMP="$(mktemp -d /tmp/cc-mail.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in "$TMP"/*.err "$TMP"/*.log "${RIG_OUT:-/nonexistent}"/app-*.log; do [ -f "$f" ] || continue; echo "--- $f" >&2; tail -n 20 "$f" | cut -c -600 >&2; done; }; exec 5>&- 2>/dev/null; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
fail() { echo "$*" >&2; exit 1; }

pap_build "$TMP/pap"
cargo build -q --manifest-path core/Cargo.toml -p agentd
AGENTD_BIN="$PWD/core/target/debug/agentd"
shell_build
app_build
APP_BIN="$(pap_app_bin "$APP_BIN")"
cargo build -q --manifest-path desktop/Cargo.toml --locked -p pikko-mail --example mail_practice_server
PRACTICE="$PWD/desktop/target/debug/examples/mail_practice_server"
rig_up --trusted
shell_start
pap_admin_up
pap_grant org.pikkoos.Mail 7
export XDG_SESSION_TYPE=wayland HOME="$RIG_RUNTIME/home" GTK_A11Y=atspi
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$HOME" "$XDG_DATA_HOME"
echo '{}' >"$TMP/guard.json"
rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud >>"$RIG_OUT/agentd.log" 2>&1
rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 20 || fail "agentd did not start"

# ---- the account: the practice server, and its password in the keyring
TEST_USER="asha@example.org"
TEST_PW="practice-$RANDOM-$RANDOM-app-pass"
rig_spawn sh -c 'printf %s throwaway-test-keyring | exec gnome-keyring-daemon --foreground --unlock --components=secrets' >"$TMP/keyring.log" 2>&1
rig_wait 'rig_bus_has session org.freedesktop.secrets' 20 || fail "the test keyring did not start"
rig_spawn "$PRACTICE" "$TEST_USER" "$TEST_PW" "$TMP/practice.json" >"$TMP/practice.log" 2>&1
rig_wait 'grep -q "^ready " "$TMP/practice.log"' 30 || fail "the practice server did not start"
IMAP_PORT="$(sed -n 's/^ready imap=\([0-9]*\) smtp=.*/\1/p' "$TMP/practice.log")"
SMTP_PORT="$(sed -n 's/^ready imap=[0-9]* smtp=\([0-9]*\)$/\1/p' "$TMP/practice.log")"
printf %s "$TEST_PW" | secret-tool store --label "Plutos Mail: test" application pikko name "mail:$TEST_USER"
mkdir -p "$XDG_DATA_HOME/pikko/mail"
chmod 700 "$XDG_DATA_HOME/pikko/mail"
cat >"$XDG_DATA_HOME/pikko/mail/accounts.json" <<EOF
[{"name":"Asha Rao","address":"$TEST_USER","imap_host":"127.0.0.1","imap_port":$IMAP_PORT,"smtp_host":"127.0.0.1","smtp_port":$SMTP_PORT,"user":"$TEST_USER"}]
EOF
chmod 600 "$XDG_DATA_HOME/pikko/mail/accounts.json"
export PIKKO_TEST_MAIL_PLAIN=1

dump() { # NAME: what the helper reads now
  "$DRIVE" --fake-guard "$TMP/guard.json" pap-dump all 3000 >"$TMP/$1.jsonl" 2>"$TMP/$1.err" || fail "$1: the read failed"
}
names() { jq -r '.nodes[]? | "\(.role):\(.name)"' "$TMP/$1.jsonl"; } # NAME
has() { names "$1" | grep -qxF -- "$2"; } # NAME ROLE:NAME

rings() { pap_hook "pap count" | jq '.live - .shell'; }
# What Mail's backend answers, for a failure's message.
backend() {
  echo "accounts: $(app_call_as mail '{"id":90,"body":{"call":"mail_accounts"}}' 2>&1 | cut -c -300)"
  echo "list: $(app_call_as mail '{"id":91,"body":{"call":"mail_list","args":{"account":"asha@example.org","folder":"INBOX"}}}' 2>&1 | cut -c -300)"
}

# ---- mail_tree_arrives
APP_PAGE="" app_start mail
rig_wait '[ "$(rings)" = 1 ]' 30 || fail "Mail has no scene: $(pap_hook "pap count"); $(backend)"
inbox_read() {
  dump inbox
  grep -Eq "pap read: 1 window\(s\)" "$TMP/inbox.err" && names inbox | grep -qF "Saturday at the bakery"
}
rig_wait inbox_read 60 || fail "Mail's inbox is not in its own tree: $(grep 'pap read' "$TMP/inbox.err") $(names inbox | head -n 40); $(backend)"
has inbox "Button:Write" || fail "no Write button: $(names inbox | head -n 40)"
names inbox | grep -qF "Your December statement" || fail "the second mail is missing"
names inbox | grep -qF "Café" || fail "the folders are missing"
echo "ok: mail_tree_arrives"

# ---- a_read_mail_is_text_for_the_assistant
# The HTML mail's row, pressed through Mail's own tree (reading is no risk).
pap() { # VERB KEY: drive's answer, as JSON
  "$DRIVE" --fake-guard "$TMP/guard.json" \
    "{\"PapInvoke\": {\"app_id\": \"org.pikkoos.Mail\", \"verb\": \"$1\", \"params\": {}, \"timeout_ms\": 2000, \"key\": \"$2\"}}" \
    2>"$TMP/press.err" | tail -n 1
}
out="$(pap press mail.row.101)"
echo "$out" | grep -qi '"done"' || fail "the row could not be pressed: $out"
opened() {
  dump opened
  names opened | grep -qF "Your statement is ready"
}
rig_wait opened 20 || fail "the opened mail is not in the tree: $(names opened | head -n 60)"
# The status's words are its text, not its name.
grep -qF "2 pictures from the internet are hidden" "$TMP/opened.jsonl" || fail "the hidden pictures are not counted: $(jq -c '.nodes[]? | select(.role == "Status")' "$TMP/opened.jsonl")"
has opened "Link:See your statement" || fail "the link is not there by its words: $(names opened | grep -i link)"
rig_assert_eq "$(grep -cE "track\.example\.net|<script|onclick" "$TMP/opened.jsonl" || true)" 0 "no picture address or script reached the tree"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
rig_assert_eq "$(jq '.taken | length' "$TMP/practice.json" 2>/dev/null || echo 0)" 0 "reading sent nothing"
echo "ok: a_read_mail_is_text_for_the_assistant"

# ---- password_never_in_the_tree
# (The runner's trace of this script holds it, as it holds every command.)
LEAKS="$(grep -rlF --exclude='trace-*' -- "$TEST_PW" "$TMP"/*.jsonl "$TMP"/*.err "$RIG_OUT" "$XDG_DATA_HOME/pikko" 2>/dev/null || true)"
rig_assert_eq "$LEAKS" "" "no read, log or file holds the app password"
echo "ok: password_never_in_the_tree"

# ---- no_rights_no_tree
pap_grant org.pikkoos.Mail 0
# The window is still read, through the bridge (the accessibility tree, which
# has no PAP keys); none of Mail's own tree is used.
mail_keys() { jq -r '.nodes[]?.key // empty' "$TMP/bridged.jsonl" | grep -c '^mail\.' || true; }
bridged() {
  dump bridged
  ! grep -q "have their app's own tree" "$TMP/bridged.err" && [ "$(mail_keys)" = 0 ]
}
rig_wait bridged 30 || fail "Mail's own tree was still used: $(grep 'pap read' "$TMP/bridged.err"), $(mail_keys) keys"
echo "ok: no_rights_no_tree"
