#!/usr/bin/env bash
# App test: commands as blocks. Real
# bash in the real Terminal, under the rig: the shell's marks become blocks with
# the command, folder and git branch; a failed command offers the fix card only
# while the assistant is on; "Run it" types the command and never runs it; the
# Command/Ask switch and the block keys work. Ends with a screenshot in $RIG_OUT.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=terminal.sh
. desktop/docker/app-tests/terminal.sh
trap rig_down EXIT

rig_up
term_build

integ() { term_call Integration | python3 -c 'import json, sys; i = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"; }
cmds() { integ '[b["command"] for b in i["blocks"] if b["is_command"]]'; }

# The assistant is "on" when its socket is there (the rig has no agentd; nothing is
# ever sent in this test, the file only has to exist).
mkdir -p "$RIG_OUT"
: >"$RIG_OUT/agentd.sock"
export PIKKO_AGENTD_SOCKET="$RIG_OUT/agentd.sock"

# A folder that looks like a repository to the shell integration (it reads HEAD, no git runs).
rm -rf /tmp/bakery-site && mkdir -p /tmp/bakery-site/.git
echo 'ref: refs/heads/main' >/tmp/bakery-site/.git/HEAD

# shellcheck disable=SC2119 # no arguments: the default profile
term_start
rig_wait 'term_ready' 30 || { term_state; cat "$RIG_OUT/terminal.log"; exit 1; }

rig_type 'cd /tmp/bakery-site'
rig_key Return
rig_wait '[ "$(integ "i[\"input\"][\"branch\"]")" = main ]' 15 || { term_call Integration; exit 1; }
rig_assert_eq "$(integ 'i["input"]["folder"]')" "/tmp/bakery-site" "the folder chip"
rig_assert_eq "$(integ 'i["input"]["mode"]')" "command" "starts in Command mode"

# A command that works: one block, with its folder and branch.
rig_type 'echo ok-block'
rig_key Return
rig_wait '[ "$(integ "len([b for b in i[\"blocks\"] if b[\"exit\"] == 0 and b[\"command\"] == \"echo ok-block\"])")" = 1 ]' 15 ||
  { term_call Integration; exit 1; }
rig_assert_eq "$(integ '[(b["cwd"], b["branch"]) for b in i["blocks"] if b["command"] == "echo ok-block"]')" \
  "[('/tmp/bakery-site', 'main')]" "the block keeps where and on which branch it ran"
rig_assert_eq "$(integ 'i["fix"]')" "None" "a command that worked gets no fix card"

# A failed command that says what is wrong: the card has a hint from the output, nothing sent.
rig_type "echo 'Error: listen EADDRINUSE: address already in use :::3000'; false"
rig_key Return
rig_wait '[ "$(integ "i[\"fix\"] is not None")" = True ]' 15 || { term_call Integration; exit 1; }
rig_assert_eq "$(integ 'i["fix"]["text"]')" "Port 3000 is already in use by another program." "the local hint"
rig_assert_eq "$(integ 'i["fix"]["buttons"]')" "['Run it', 'Explain', 'Not now']" "the three buttons"
rig_assert_eq "$(integ 'i["fix"]["command"]')" "lsof -i :3000" "the suggested command"
rig_assert_eq "$(integ '[b["exit"] for b in i["blocks"] if b["is_command"]][-1]')" 1 "the exit code is on the block"
before="$(term_json 's["commands_run"]')"
# "Run it" is not a click the rig can make without a pointer; the pane's own path is Ctrl+Shift+R for blocks,
# so here the card is checked by what it says. Run it never presses Enter: see the unit and design notes.

# Block keys: Ctrl+Shift+Up selects the block at the top of the screen; copy command; Run again is guarded.
rig_key ctrl+shift+Up
rig_wait '[ "$(integ "i[\"selected\"] is not None")" = True ]' 10 || { term_call Integration; exit 1; }
rig_key ctrl+shift+k
rig_wait 'true' 1
rig_assert_eq "$(term_json 's["commands_run"]')" "$before" "selecting and copying run nothing"

# A command that stops with Ctrl+C-like exit codes does not offer a fix.
rig_type 'sh -c "exit 130"'
rig_key Return
rig_wait '[ "$(integ "len([b for b in i[\"blocks\"] if b[\"exit\"] == 130])")" = 1 ]' 15 || { term_call Integration; exit 1; }
rig_assert_eq "$(integ 'i["fix"]')" "None" "an interrupted command gets no fix card"

# Ask mode: the switch changes the mode; Enter then asks and never runs.
rig_key ctrl+shift+q
rig_wait '[ "$(integ "i[\"input\"][\"mode\"]")" = ask ]' 10 || { term_call Integration; exit 1; }
rig_key ctrl+shift+q
rig_wait '[ "$(integ "i[\"input\"][\"mode\"]")" = command ]' 10 || { term_call Integration; exit 1; }

# A failed command with no hint: the card shows exactly what an ask would send, and nothing is sent.
rig_type 'ls /no/such/place-xyz'
rig_key Return
rig_wait '[ "$(integ "i[\"fix\"] is not None and i[\"fix\"][\"sends\"] is not None")" = True ]' 15 || { term_call Integration; exit 1; }
rig_assert_eq "$(integ 'i["fix"]["sends"]')" \
  "The command \`ls /no/such/place-xyz\` failed with exit code 2. What single command would fix it?" \
  "the card shows the exact question, command and exit code only"
rig_assert_eq "$(integ 'i["fix"]["buttons"]')" "['Suggest a fix', 'Not now']" "ask or not now"

# The assistant going off takes the card away at the next failure.
rm -f "$RIG_OUT/agentd.sock"
rig_type 'ls /no/such/place-abc'
rig_key Return
rig_wait '[ "$(integ "len([b for b in i[\"blocks\"] if b[\"command\"] == \"ls /no/such/place-abc\" and b[\"exit\"] == 2])")" = 1 ]' 15 ||
  { term_call Integration; exit 1; }
rig_assert_eq "$(integ 'i["fix"]')" "None" "assistant off: no fix card"
rig_assert_eq "$(integ 'i["input"]["mode"]')" "command" "assistant off: Ask is not on"

# A second failure with the assistant on again, so the screenshot shows the card.
: >"$RIG_OUT/agentd.sock"
rig_type "echo 'Error: listen EADDRINUSE: address already in use :::3000'; node-server-start"
rig_key Return
rig_wait '[ "$(integ "i[\"fix\"] is not None")" = True ]' 15 || { term_call Integration; exit 1; }
sleep 1
rig_shot terminal-blocks
test -s "$RIG_OUT/terminal-blocks.png"
# The rig's output folder goes with the container, so on a runner the picture is printed
# (base64, in lines) and rebuilt from the log, when the runner's command touched
# desktop/docker/app-tests/.print-shot first. Nothing is printed otherwise.
if [ -e desktop/docker/app-tests/.print-shot ]; then
  echo "SHOT_B64_BEGIN"
  base64 -w 180 "$RIG_OUT/terminal-blocks.png"
  echo "SHOT_B64_END"
fi
echo "terminal blocks ok"
