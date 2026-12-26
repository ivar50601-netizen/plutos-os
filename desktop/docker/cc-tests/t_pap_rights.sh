#!/usr/bin/env bash
# The apps' rights end to end (Task 24): the real shell gives the compositor
# the rights, agentd asks on an app's first use in the text loop, and the
# person's answer reaches the compositor through the shell.
#   unknown_app_hidden_until_yes   an app with its own tree (the probe, in its
#                                  own app unit) gets no scene and is read by
#                                  pictures until "Always"; then its tree is read
#                                  and pressed, and the shell has saved the answer
#   rig_practice_app_is_pre_granted  the rig's practice app is never asked about
#   dot_shows_while_ring_read_and_revoke_hides_app_mid_session (Task 25): while
#                                  a session reads the app's ring the shell's
#                                  looking dot lists it; "Stop reading" there
#                                  ends its ring at once (it hears it is no
#                                  longer observed) and agentd stops reading it,
#                                  for that session only (nothing saved)
#   settings_change_is_written_by_the_shell (Task 25): a switch flipped in
#                                  Settings lands in pap-rights.toml through
#                                  Shell1.SetRights; Settings, whose own config
#                                  folder is read-only here, writes nothing
#   a_dump_lights_the_dot_from_the_compositor: `pikko pap dump` reads through
#                                  the helper outside any session, so agentd
#                                  names nothing; the compositor names every
#                                  app the helper reads, and the dot lists
#                                  them by name (a desktop entry's), then
#                                  clears when the read ends
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=lib.sh
. desktop/docker/cc-tests/lib.sh
# shellcheck source=../app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh

TMP="$(mktemp -d /tmp/cc-pap-rights.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; rig_down; chmod -R u+w "$TMP" 2>/dev/null; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP/agentd.log" "$RIG_OUT/shell.log" "$RIG_OUT/labwc.log" "$TMP/events.jsonl" "$TMP/app.out" "$TMP/app.err" "$TMP/steps.jsonl" "$TMP/page.out" "$TMP/settings.out"; do
    echo "--- $f" >&2
    tail -n 40 "$f" 2>/dev/null | cut -c -1500 >&2 || echo "(none)" >&2
  done
  echo "--- what the model was shown last" >&2
  cat "$TMP/dump/outline.txt" >&2 2>/dev/null || echo "(none)" >&2
  echo "--- pap-rights.toml" >&2
  cat "$RIGHTS" >&2 2>/dev/null || echo "(none)" >&2
}
fail() { echo "$*" >&2; exit 1; }

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
UNKNOWN=org.example.Unknown
QUESTION="Let Plutos see and use Unknown?"
SCRIPTS=desktop/docker/cc-tests/scripts

shell_build
app_build
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli
# The test-hook helper reads the app's unit from $CGROUPS (the rig has no
# systemd): a window in no unit is never read (Task 41 ruling).
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins
cargo build --quiet --manifest-path core/Cargo.toml -p agentd --features test-hooks
PROBE="$PWD/core/target/debug/examples/probe"
PIKKO="$PWD/core/target/debug/pikko"
AGENTD_BIN="$PWD/core/target/debug/agentd"

# Apps' identities as the test-hook labwc reads them (a file per pid).
CGROUPS="$TMP/cgroups"
mkdir -p "$CGROUPS"
export PIKKO_LABWC_TEST_CGROUP_DIR="$CGROUPS"
as_app() { # UNIT CMD…: CMD as an app in that unit (it execs)
  local unit="$1"
  shift
  printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/%s\n' "$unit" >"$CGROUPS/$BASHPID"
  exec "$@"
}

export GTK_A11Y=atspi
rig_up --trusted --outputs 1
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
mkdir -p "$HOME"
# An app with a desktop entry, for the dump case: the dot names it by it.
NOTES=org.example.Notes
mkdir -p "$HOME/.local/share/applications"
printf '[Desktop Entry]\nType=Application\nName=Field Notes\nExec=true\n' \
  >"$HOME/.local/share/applications/$NOTES.desktop"
echo '[]' >"$TMP/pw-dump.json"
export PIKKO_PW_DUMP="$TMP/pw-dump.json"
RIGHTS="$XDG_CONFIG_HOME/pikko/pap-rights.toml"
# The shell lets this pikko-app call SetRights (test-hooks builds).
PIKKO_TEST_APPS_DIR="$(dirname "$APP_BIN")"
export PIKKO_TEST_APPS_DIR

# ---- rig_practice_app_is_pre_granted (the file, before anything reads it)
grep -qF '[apps."org.pikkoos.CcPractice"]' "$RIGHTS" || fail "the rig doesn't grant the practice app"
rig_assert_eq "$(grep -c '= true' "$RIGHTS")" 4 "see, see text, act and teach"

shell_start

# The app with a tree of its own, in its own app unit (as the dock starts one).
(as_app "app-pikko-$UNKNOWN@4a4a.service" "$PROBE" pap-tree-provider "$UNKNOWN" "Unknown Mail" "Unknown Mail") \
  >"$TMP/app.out" 2>"$TMP/app.err" &
RIG_PIDS+=("$!")
rig_wait "grep -q '\"mapped\":true' '$TMP/app.out'" 15 || fail "the app's window did not map"

AGENTD_PID=""
start_agentd() { # SCRIPT [AGENTD ARG…]
  local script="$1"
  shift
  [ -z "$AGENTD_PID" ] || { kill "$AGENTD_PID" 2>/dev/null || true; wait "$AGENTD_PID" 2>/dev/null || true; }
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  mkdir -p "$XDG_RUNTIME_DIR/pikko"
  # agentd --fake-system keeps its config beside its socket.
  printf '[pap]\ntext_loop = true\nsettle_ms = 0\nbench_log = "%s"\n' "$TMP/steps.jsonl" \
    >"$XDG_RUNTIME_DIR/pikko/config.toml"
  : >"$TMP/steps.jsonl"
  rm -rf "$TMP/dump"
  rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud --fake-vision-script "$SCRIPTS/$script" \
    --fake-vision-dump "$TMP/dump" --fake-vision-text "(pretend description)" "$@" >>"$TMP/agentd.log" 2>&1
  AGENTD_PID="$RIG_LAST_PID"
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || fail "agentd did not start"
  rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
}

EVENTS="$TMP/events.jsonl"
CC_WATCH_PID=""
begin() { # SCRIPT GOAL [AGENTD ARG…]
  start_agentd "$1" "${@:3}"
  [ -z "$CC_WATCH_PID" ] || { kill "$CC_WATCH_PID" 2>/dev/null || true; wait "$CC_WATCH_PID" 2>/dev/null || true; }
  cc_watch "$EVENTS"
  local rc=0
  CC_DO_OUT="$("$PIKKO" "do" "$2" 2>&1)" || rc=$?
  rig_assert_eq "$rc" 3 "pikko do asks first (exit 3): $CC_DO_OUT"
  cc_answer_start >/dev/null
}
wait_end() {
  rig_wait 'case " Done HandedOver GaveUp Stopped LimitReached " in *" $(cc_phase "$EVENTS") "*) true ;; *) false ;; esac' "${1:-120}" \
    || fail "the session never ended; phase: $(cc_phase "$EVENTS")"
}
# Each step's path (screenshot or pap), the calibration call (step 0) aside.
paths() { jq -r 'select(.step > 0) | .path' "$TMP/steps.jsonl" 2>/dev/null || true; }

"$PIKKO" screen-access on
"$PIKKO" models set cloud_vision_model fake/vision >/dev/null 2>&1 || true

# ---- unknown_app_hidden_until_yes
begin pap-rights-unknown.json "Write a new note in the unknown app"
rig_wait '"$PIKKO" pending | grep -qF "$QUESTION"' 60 || { "$PIKKO" pending >&2; fail "no first-use question"; }
ID="$("$PIKKO" pending | grep -F "$QUESTION" | head -n 1 | cut -d' ' -f1)"
"$PIKKO" pending | grep -qF "It will read what Unknown shows and can press its buttons, asking first for anything risky." \
  || fail "the question's words"
# Until the answer: today's screenshot steps, and nothing of its tree.
rig_wait '[ "$(paths | wc -l)" -ge 2 ]' 30 || fail "the session took no steps while asking"
paths | grep -qx screenshot || fail "no screenshot step while the question was open: $(paths | tr '\n' ' ')"
if paths | grep -qx pap; then fail "a text step before the answer: $(paths | tr '\n' ' ')"; fi
if grep -qF "New note" "$TMP/dump/outline.txt" 2>/dev/null; then fail "the app's tree reached the model before the yes"; fi
if grep -qF "$UNKNOWN" "$RIGHTS"; then fail "the app was saved before the answer"; fi
# Asked once.
rig_assert_eq "$("$PIKKO" pending | grep -cF "$QUESTION")" 1 "one question"

"$PIKKO" approve --always "$ID" >/dev/null
rig_wait 'jq -e "select(.type == \"pap_grant\") | .data | select(.app_id == \"$UNKNOWN\" and .until == \"always\" and .rights == 23)" "$EVENTS" >/dev/null' 15 \
  || fail "no pap_grant event"
# The shell saved it, keeping what was there.
rig_wait 'grep -qF "[apps.\"$UNKNOWN\"]" "$RIGHTS"' 15 || fail "the shell didn't save the answer"
grep -qF '[apps."org.pikkoos.CcPractice"]' "$RIGHTS" || fail "the shell lost the practice app's entry"
# The compositor gives the scene: its tree is read, and "New note" pressed by name.
wait_end
rig_assert_eq "$(cc_phase "$EVENTS")" Done "the session reads the app after the yes ($(cc_text "$EVENTS"))"
paths | tail -n 1 | grep -qx pap || fail "the last step wasn't a text step: $(paths | tr '\n' ' ')"
grep -qF '"pressed"' "$TMP/app.out" || fail "the app was never pressed: $(tail -n 5 "$TMP/app.out")"
rig_assert_eq "$("$PIKKO" pending --ids | wc -l)" 0 "nothing left waiting"
echo "ok: unknown_app_hidden_until_yes"

# ---- rig_practice_app_is_pre_granted (and Always outlives its session)
"$PIKKO" stop >/dev/null 2>&1 || true
rig_spawn python3 desktop/docker/rig/practice/practice_app.py --page mail --log "$TMP/practice.log" >"$TMP/page.out" 2>&1
rig_wait 'grep -q "^ready" "$TMP/page.out"' 30 || fail "the practice page did not start"
sleep 1
begin pap-rights-done.json "Look at the practice mail"
wait_end
rig_assert_eq "$(cc_phase "$EVENTS")" Done "the session ends Done ($(cc_text "$EVENTS"))"
if jq -e 'select(.type == "question") | .data.summary | startswith("Let Plutos")' "$EVENTS" >/dev/null 2>&1; then
  fail "a first-use question in the rig: $(jq -c 'select(.type == "question")' "$EVENTS")"
fi
rig_assert_eq "$(paths | tr '\n' ' ')" "pap " "one text step, no picture step"
echo "ok: rig_practice_app_is_pre_granted"

# Settings, for the last two cases. It reads a copy of the file in its own
# config folder, which it can't write (read-only): whatever lands in the
# shell's file came through SetRights.
SETTINGS_CONFIG="$TMP/settings-config"
mkdir -p "$SETTINGS_CONFIG/pikko"
cp "$RIGHTS" "$SETTINGS_CONFIG/pikko/pap-rights.toml"
chmod 0444 "$SETTINGS_CONFIG/pikko/pap-rights.toml"
chmod 0555 "$SETTINGS_CONFIG/pikko"
SETTINGS_SEEN="$(sha256sum <"$SETTINGS_CONFIG/pikko/pap-rights.toml")"
APP_BUS=org.pikkoos.Settings
rig_spawn env XDG_CONFIG_HOME="$SETTINGS_CONFIG" PIKKO_APP_TEST_PAGE=testapp "$APP_BIN" settings >"$TMP/settings.out" 2>&1
rig_wait 'app_bus_up' 30 || fail "Settings did not start"
READ_TEXT_OFF='{"id":2,"body":{"call":"ai_pap_set","args":{"app_id":"org.example.Unknown","rights":{"see":true,"see_text":false,"act":true,"pixels":false,"teach":true}}}}'

# ---- dot_shows_while_ring_read_and_revoke_hides_app_mid_session
dot() { shell_json 's["dot"]'; }
reading() { shell_json '" ".join(s["reading"])'; }
observed() { grep -o '"observed":{"on":[01]' "$TMP/app.out" | tail -n 1 | grep -o '[01]$' || true; }
SAVED_BEFORE="$(sha256sum <"$RIGHTS")"
"$PIKKO" stop >/dev/null 2>&1 || true
begin pap-rights-reading.json "Keep reading the unknown app" --fake-vision-step-delay-ms 700
# The session reads the app's ring: the app hears it is observed, and the
# shell's looking dot lists it, as agentd says.
rig_wait '[ "$(dot)" = True ]' 30 || fail "the looking dot didn't come on with the session"
rig_wait '[ "$(observed)" = 1 ]' 30 || fail "the app's ring was never read: $(tail -n 3 "$TMP/app.out")"
rig_wait 'case " $(reading) " in *" $UNKNOWN "*) true ;; *) false ;; esac' 30 || fail "the dot doesn't list the app: '$(reading)'"
# The compositor names it as soon as the ring is subscribed; agentd says so
# after its step.
rig_wait 'jq -e --arg a "$UNKNOWN" "select(.type == \"pap_reading\") | .data.apps | map(.app_id) | index(\$a)" "$EVENTS" >/dev/null' 30 \
  || fail "agentd never said it reads the app"
# "Stop reading Unknown" on the dot (the menu bar's own call).
reply="$(shell_call_as menu_bar "{\"id\":1,\"body\":{\"call\":\"shell_stop_reading\",\"args\":{\"app_id\":\"$UNKNOWN\"}}}")"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Stop reading is accepted: $reply"
# Mid-session, at once: the compositor took its ring away (the app hears it
# isn't observed), the dot no longer lists it, and agentd reads it no more.
rig_wait '[ "$(observed)" = 0 ]' 10 || fail "the app is still observed"
case " $(reading) " in *" $UNKNOWN "*) fail "the dot still lists the app: '$(reading)'" ;; esac
rig_wait 'jq -s -e --arg a "$UNKNOWN" "[.[] | select(.type == \"pap_reading\")] | last | .data.apps | map(.app_id) | index(\$a) == null" "$EVENTS" >/dev/null' 10 \
  || fail "agentd still says it reads the app"
case "$(cc_phase "$EVENTS")" in
  Done | HandedOver | GaveUp | Stopped | LimitReached) fail "the session ended: $(cc_text "$EVENTS")" ;;
esac
# A few steps later it is still not read (agentd doesn't ask for it back),
# and the dot stays on while the session runs.
sleep 3
rig_assert_eq "$(observed)" 0 "the app stays unread for the session"
rig_assert_eq "$(dot)" True "the dot stays on for the whole session"
# While Plutos runs, Settings can't change the rights (so the assistant
# can't change its own): the shell refuses, and the file is as it was.
reply="$(app_call_as settings "$READ_TEXT_OFF")"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "Stop Plutos first to change this." "Settings waits for the session's end: $reply"
# Nothing was saved: it is for this session only.
rig_assert_eq "$(sha256sum <"$RIGHTS")" "$SAVED_BEFORE" "pap-rights.toml is as it was"
# The menu bar can't stop an app it doesn't list; no other surface can at all.
reply="$(shell_call_as menu_bar '{"id":2,"body":{"call":"shell_stop_reading","args":{"app_id":"org.example.Other"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "Plutos isn't reading that app now." "an app not listed"
reply="$(shell_call_as dock "{\"id\":3,\"body\":{\"call\":\"shell_stop_reading\",\"args\":{\"app_id\":\"$UNKNOWN\"}}}")"
rig_assert_eq "$(json_get "$reply" 'j["err"] is not None')" True "the dock can't: $reply"
# The session's end: nothing is read, and the dot goes.
"$PIKKO" stop >/dev/null 2>&1 || true
wait_end 30
rig_wait '[ -z "$(reading)" ] && [ "$(dot)" = False ]' 10 || fail "the dot outlived the session: '$(reading)' $(dot)"
echo "ok: dot_shows_while_ring_read_and_revoke_hides_app_mid_session"

# ---- settings_change_is_written_by_the_shell
unknown_row='next(a for a in j["ok"]["apps"] if a["id"] == "org.example.Unknown")'
reply="$(app_call_as settings '{"id":1,"body":{"call":"ai_pap_rights"}}')"
rig_assert_eq "$(json_get "$reply" "json.dumps(${unknown_row}[\"rights\"], sort_keys=True)")" \
  '{"act": true, "pixels": false, "see": true, "see_text": true, "teach": true}' "Settings shows the saved answer"
# "Read text" off.
reply="$(app_call_as settings "$READ_TEXT_OFF")"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Settings' change is taken: $reply"
saved() { # the shell's file, Unknown's entry
  python3 -I -c 'import json, sys, tomllib; print(json.dumps(tomllib.load(open(sys.argv[1], "rb"))["apps"][sys.argv[2]], sort_keys=True))' "$RIGHTS" "$UNKNOWN"
}
WANT='{"act": true, "pixels": false, "see": true, "see_text": false, "teach": true}'
rig_wait '[ "$(saved)" = "$WANT" ]' 10 || fail "the shell didn't save Settings' change: $(saved)"
grep -qF '[apps."org.pikkoos.CcPractice"]' "$RIGHTS" || fail "the shell lost the practice app's entry"
# Settings wrote nothing: its copy is as it was, and nothing is beside it.
rig_assert_eq "$(sha256sum <"$SETTINGS_CONFIG/pikko/pap-rights.toml")" "$SETTINGS_SEEN" "Settings' copy is untouched"
rig_assert_eq "$(ls -A "$SETTINGS_CONFIG/pikko")" "pap-rights.toml" "nothing written beside it"
# Only Settings may: another program's SetRights is refused.
if gdbus call --session --dest org.pikkoos.Shell --object-path /org/pikkoos/Shell1 \
  --method org.pikkoos.Shell1.SetRights "'$UNKNOWN'" "byte 31" >"$TMP/gdbus.out" 2>&1; then
  fail "SetRights took a call from outside Settings"
fi
grep -qF "Only Settings can change this." "$TMP/gdbus.out" || fail "SetRights refused for another reason: $(cat "$TMP/gdbus.out")"
rig_assert_eq "$(saved)" "$WANT" "still Settings' answer"
chmod 0755 "$SETTINGS_CONFIG/pikko"
echo "ok: settings_change_is_written_by_the_shell"

# ---- a_dump_lights_the_dot_from_the_compositor
# Settings lets Notes be seen, and its window opens (in its own app unit).
NOTES_SEE='{"id":4,"body":{"call":"ai_pap_set","args":{"app_id":"org.example.Notes","rights":{"see":true,"see_text":true,"act":false,"pixels":false,"teach":false}}}}'
reply="$(app_call_as settings "$NOTES_SEE")"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "Settings lets Notes be seen: $reply"
rig_wait 'grep -qF "[apps.\"$NOTES\"]" "$RIGHTS"' 10 || fail "the shell didn't save Notes' rights"
(as_app "app-pikko-$NOTES@5c5c.service" "$PROBE" pap-tree-provider "$NOTES" "Notes window" "Notes window") \
  >"$TMP/notes.out" 2>"$TMP/notes.err" &
RIG_PIDS+=("$!")
rig_wait "grep -q '\"mapped\":true' '$TMP/notes.out'" 15 || fail "Notes' window did not map"
rig_wait '[ -z "$(reading)" ] && [ "$(dot)" = False ]' 10 || fail "something is read before the dump: '$(reading)'"
agentd_said="$(jq -c 'select(.type == "pap_reading")' "$EVENTS" | grep -c . || true)"
# The dump: the helper reads every app it may, and stops.
"$PIKKO" pap dump >"$TMP/pap-dump.json" 2>"$TMP/pap-dump.err" || fail "pikko pap dump failed: $(cat "$TMP/pap-dump.err")"
grep -qF "Notes window" "$TMP/pap-dump.json" || fail "the dump didn't read Notes: $(head -c 600 "$TMP/pap-dump.json")"
# While it read, the dot listed both, Notes by its desktop entry's name; then
# it cleared, though no session ran and agentd said nothing.
rig_wait '[ -z "$(reading)" ] && [ "$(dot)" = False ]' 10 || fail "the dot outlived the dump: '$(reading)' $(dot)"
seen="$(shell_json 'json.dumps(s["reading_seen"][-8:])')"
python3 -I -c 'import json, sys; seen = json.loads(sys.argv[1]); sys.exit(0 if any("Field Notes" in l and "Unknown" in l for l in seen) else 1)' "$seen" \
  || fail "the dot never listed Field Notes and Unknown during the dump: $seen"
rig_assert_eq "$(shell_json 's["reading_seen"][-1]')" "[]" "the last list the dot showed is empty"
rig_assert_eq "$(jq -c 'select(.type == "pap_reading")' "$EVENTS" | grep -c . || true)" "$agentd_said" "agentd named no app: the list was the compositor's"
echo "ok: a_dump_lights_the_dot_from_the_compositor"

echo "pap_rights OK"
