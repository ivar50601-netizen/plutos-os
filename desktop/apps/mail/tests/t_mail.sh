#!/usr/bin/env bash
# App test: Mail, its own page and the real backend, against the practice
# mail server (backend/tests/support/practice.rs, built as an example) on
# 127.0.0.1 and a keyring of the test's own (unlocked, a throwaway password,
# a temporary HOME). PIKKO_TEST_MAIL_PLAIN=1 (test builds only) lets Mail
# talk to 127.0.0.1 without TLS.
#   - the page is up and asks for an account;
#   - mail_account_add opens the host's own password box; the password is
#     typed there, checked with the server, and kept only in the keyring;
#   - folders, the inbox, an HTML mail with its pictures from the internet
#     taken out and counted;
#   - mail_send goes through SMTP and a copy lands in Sent;
#   - other apps may not use Mail's calls, and Mail may not call the agent;
#   - removing the account deletes its password from the keyring;
#   - nothing the rig, the app or the server logged holds the password;
#   - atspi_check: every focusable node has a name and a role.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../../.."
# shellcheck source=../../../docker/rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../../../docker/session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../../../docker/app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/mail/index.html" ]; then
  echo "t_mail: the UI build has no mail page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build
cargo build -q --manifest-path desktop/Cargo.toml --locked -p pikko-mail --example mail_practice_server
PRACTICE="$PWD/desktop/target/debug/examples/mail_practice_server"

rig_up
shell_start

TEST_USER="asha@example.org"
TEST_PW="practice-$RANDOM-$RANDOM-app-pass"
export HOME="$RIG_RUNTIME/home" XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$HOME" "$XDG_DATA_HOME"

# The test's own keyring, unlocked.
rig_spawn sh -c 'printf %s throwaway-test-keyring | exec gnome-keyring-daemon --foreground --unlock --components=secrets' >"$RIG_OUT/keyring.log" 2>&1
rig_wait 'rig_bus_has session org.freedesktop.secrets' 20 || { echo "the test keyring did not start" >&2; exit 1; }
in_keyring() { secret-tool lookup application pikko name "mail:$TEST_USER" 2>/dev/null || true; }

# The practice server: its ports from its first line.
SERVER_OUT="$RIG_OUT/practice.json"
rig_spawn "$PRACTICE" "$TEST_USER" "$TEST_PW" "$SERVER_OUT" >"$RIG_OUT/practice.log" 2>&1
rig_wait 'grep -q "^ready " "$RIG_OUT/practice.log"' 30 || { cat "$RIG_OUT/practice.log" >&2; exit 1; }
IMAP_PORT="$(sed -n 's/^ready imap=\([0-9]*\) smtp=.*/\1/p' "$RIG_OUT/practice.log")"
SMTP_PORT="$(sed -n 's/^ready imap=[0-9]* smtp=\([0-9]*\)$/\1/p' "$RIG_OUT/practice.log")"
server() { python3 -c 'import json, sys; j = json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$SERVER_OUT" "$1"; }

export PIKKO_TEST_MAIL_PLAIN=1

names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n):
    if n["name"]:
        yield n["role"] + ":" + n["name"]
    for c in n.get("children", []):
        yield from walk(c)

print("\n".join(walk(json.load(sys.stdin))))'
}
shows() { names | grep -q -- "$1"; }

APP_PAGE="" app_start mail
rig_wait 'shows "^heading:Add a mail account$" && shows "^button:Continue$"' 60 || {
  cat "$RIG_OUT/app-mail.log"
  names >&2 || true
  rig_assert_eq "no page" "Mail's page" "Mail's own page is up and asks for an account"
}
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

mail() { app_call_as mail "$1"; }
ACCOUNT="{\"name\":\"Asha Rao\",\"address\":\"$TEST_USER\",\"imap_host\":\"127.0.0.1\",\"imap_port\":$IMAP_PORT,\"smtp_host\":\"127.0.0.1\",\"smtp_port\":$SMTP_PORT,\"user\":\"$TEST_USER\"}"

# Add the account: the host's own box opens; the password is typed there.
mail "{\"id\":2,\"body\":{\"call\":\"mail_account_add\",\"args\":{\"account\":$ACCOUNT}}}" >"$RIG_OUT/add.json" 2>&1 &
ADD_PID=$!
rig_wait 'shows "^password text:App password$"' 20 || {
  names >&2 || true
  rig_assert_eq "no box" "the host's password box" "mail_account_add opens the host's own password field"
}
rig_type "$TEST_PW"
rig_key Return
wait "$ADD_PID"
reply="$(cat "$RIG_OUT/add.json")"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["account"]["id"]')" "$TEST_USER" "the account was added"
rig_assert_eq "$(in_keyring)" "$TEST_PW" "the app password is in the keyring"
rig_assert_eq "$(grep -c -F -- "$TEST_PW" "$XDG_DATA_HOME/pikko/mail/accounts.json" || true)" 0 "and not in Mail's accounts file"
rig_assert_eq "$(stat -c %a "$XDG_DATA_HOME/pikko/mail/accounts.json")" 600 "the accounts file is the person's alone"

reply="$(mail "{\"id\":3,\"body\":{\"call\":\"mail_folders\",\"args\":{\"account\":\"$TEST_USER\"}}}")"
rig_assert_eq "$(json_get "$reply" '[f["name"] for f in j["ok"]["folders"]]')" "['Inbox', 'Sent', 'Drafts', 'Trash', 'Café']" "the folders, Inbox first"

reply="$(mail "{\"id\":4,\"body\":{\"call\":\"mail_list\",\"args\":{\"account\":\"$TEST_USER\",\"folder\":\"INBOX\"}}}")"
rig_assert_eq "$(json_get "$reply" '[m["subject"] for m in j["ok"]["messages"]]')" "['Saturday at the bakery', 'Your December statement', 'Two books are due on Monday']" "the inbox, newest first"

reply="$(mail "{\"id\":5,\"body\":{\"call\":\"mail_read\",\"args\":{\"account\":\"$TEST_USER\",\"folder\":\"INBOX\",\"uid\":101}}}")"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["remote_pictures"]')" 2 "the HTML mail's pictures from the internet were counted"
rig_assert_eq "$(json_get "$reply" 'any(w in j["ok"]["html"] for w in ["track.example.net", "<script", "onclick", "<form"])')" False "and taken out, with its script, handler and form"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "the page asked for nothing from outside"

reply="$(mail "{\"id\":6,\"body\":{\"call\":\"mail_send\",\"args\":{\"account\":\"$TEST_USER\",\"draft\":{\"to\":[\"rosa@example.org\"],\"cc\":[],\"subject\":\"Re: Saturday at the bakery\",\"body\":\"Ten is good.\",\"in_reply_to\":\"saturday@example.org\"}}}}")"
rig_assert_eq "$(json_get "$reply" 'j["ok"]')" "{'kept_copy': True}" "sent, with a copy in Sent"
rig_wait '[ "$(server "len(j[\"taken\"]), len(j[\"sent\"])")" = "(1, 1)" ]' 10 || rig_assert_eq "$(server 'len(j["taken"]), len(j["sent"])')" "(1, 1)" "the server took one mail and keeps one copy"
rig_assert_eq "$(server 'j["taken"][0]["to"]')" "['rosa@example.org']" "to the person it was written to"

reply="$(app_call_as mail '{"id":7,"body":{"call":"agent_ask","args":{"text":"hi"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "agent_ask is refused for Mail"
for other in notes files monitor; do
  reply="$(app_call_as "$other" '{"id":8,"body":{"call":"mail_accounts"}}')"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "$other may not use Mail's calls"
done

python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:Continue"

reply="$(mail "{\"id\":9,\"body\":{\"call\":\"mail_account_remove\",\"args\":{\"account\":\"$TEST_USER\"}}}")"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "the account was removed"
rig_assert_eq "$(in_keyring)" "" "and its app password is gone from the keyring"

# Nothing logged holds the password (the keyring's own file is encrypted).
LEAKS="$(grep -rlF -- "$TEST_PW" "$RIG_OUT" "$XDG_DATA_HOME" 2>/dev/null | grep -v '/keyrings/' || true)"
rig_assert_eq "$LEAKS" "" "no log or file holds the app password"

echo "mail ok"
