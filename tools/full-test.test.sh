#!/usr/bin/env bash
# shellcheck disable=SC2016 # $ in single quotes is text the tests write or look for
# Tests tools/full-test.sh without Docker. Run: bash tools/full-test.test.sh
# It copies full-test.sh into an empty folder, with stand-ins for the scripts
# and the docker command it calls; each stand-in writes the command it was
# given to a log, so a test can check what a stage would have run.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

tree="$work/repo"
log="$work/calls.log"
mkdir -p "$tree/tools" "$tree/bin" "$tree/desktop/docker" "$tree/desktop/ui" "$tree/os/docker" "$tree/os/pikko-labwc"
cp "$here/full-test.sh" "$tree/tools/full-test.sh"
stub() { # path: a stand-in that logs its name and arguments, then succeeds
  printf '#!/bin/sh\nprintf "%%s" "$(basename "$0")" >>"%s"\nfor a in "$@"; do printf " %%s" "$a" >>"%s"; done\necho >>"%s"\necho "${PIKKO_RIG_APPARMOR-unset}" >"%s"\necho "RIG_NETWORK=${RIG_NETWORK-} PIKKO_DOCKER_MEMORY=${PIKKO_DOCKER_MEMORY-} $(basename "$0") $*" >>"%s"\n' \
    "$log" "$log" "$log" "$work/apparmor" "$work/env.log" >"$1"
  chmod +x "$1"
}
stub "$tree/desktop/docker/rig-run.sh"
stub "$tree/desktop/docker/ui-run.sh"
stub "$tree/os/docker/os-run.sh"
stub "$tree/os/pikko-labwc/build-run.sh"
stub "$tree/bin/docker"
git -C "$tree" init -q
git -C "$tree" -c user.email=t@example.com -c user.name=t commit -q --allow-empty -m init

run() { # args...: runs the copied full-test.sh with the stand-in docker first on PATH
  : >"$log"
  : >"$work/env.log"
  PATH="$tree/bin:$PATH" bash "$tree/tools/full-test.sh" "$@"
}
stages() { # the ALL=(...) list of a full-test.sh
  sed -n '/^ALL=(/,/)/p' "$1" | tr -d '()' | sed 's/^ALL=//' | tr -s ' \n' '\n' | sed '/^$/d'
}

# --help prints every stage and exits 0, without touching the checkout.
out=$(run --help) || fail "--help exited $?"
for s in $(stages "$tree/tools/full-test.sh"); do
  printf '%s\n' "$out" | grep -qw -- "$s" || fail "--help does not name stage '$s'"
done
[ ! -e "$tree/test-artifacts" ] || fail "--help made test-artifacts/"
out=$(run -h) || fail "-h exited $?"
out=$(cd "$tree/tools" && PATH="$tree/bin:$PATH" bash ./full-test.sh --help) || fail "--help from tools/ exited $?"
printf '%s\n' "$out" | grep -q 'STAGE names' || fail "--help from tools/ printed no usage: $out"

# An unknown stage exits 2 and lists the stages.
set +e
out=$(run nosuchstage 2>&1); rc=$?
set -e
[ "$rc" = 2 ] || fail "unknown stage exited $rc, not 2"
printf '%s\n' "$out" | grep -qw firefox || fail "unknown stage does not list the stages: $out"
[ ! -e "$tree/test-artifacts" ] || fail "an unknown stage made test-artifacts/"

# Every stage in ALL has its st_ function.
for s in $(stages "$here/full-test.sh"); do
  grep -q "^st_$s() {" "$here/full-test.sh" || fail "stage '$s' has no st_$s function"
done

# The header comment lists the same stages as ALL, in the same order.
header=$(awk '/STAGE names/ { on = 1; next } on && /^#   / { sub(/^#   /, ""); print; next } on { exit }' "$here/full-test.sh" | tr -s ' ' '\n' | sed '/^$/d')
[ "$header" = "$(stages "$here/full-test.sh")" ] || fail "the header's stages differ from ALL: $(echo "$header" | tr '\n' ' ')"

# Each stage names the CI job it mirrors on the line above it.
grep -B1 '^st_[a-z-]*() {' "$here/full-test.sh" | grep -v '^st_\|^--$' >"$work/above" || true
n_st=$(grep -c '^st_[a-z-]*() {' "$here/full-test.sh")
n_ci=$(grep -c '^# CI: ' "$work/above" || true)
[ "$n_st" = "$n_ci" ] || fail "$n_ci of $n_st stages have a '# CI: <job>' line above them"

expect() { # stage text: the stage ran a command with this text in it
  grep -qF -- "$2" "$log" || fail "stage $1 does not run: $2"
}
# core runs what ci.yml's test, test-hooks and core-clippy jobs run.
run core >/dev/null || fail "core failed with stand-ins"
expect core 'cargo test --workspace --locked'
expect core 'cargo test -p pikko-input-helper --features test-hooks --locked'
expect core 'cargo test -p pap-tree --features test-hooks --locked --lib --test waitfor'
expect core 'cargo test -p pikko-agent --features pap-tree/test-hooks,pikko-agent/test-hooks --locked --lib --test computer_bench'
expect core 'cargo clippy -p pikko-link -p agentd --features pikko-link/test-hooks,agentd/test-hooks --all-targets --locked -- -D warnings'
expect core 'cargo clippy --workspace --all-targets --locked -- -D warnings'
# desktop-logic runs what ci.yml's desktop-logic job runs, apps-gen included.
run desktop-logic >/dev/null || fail "desktop-logic failed with stand-ins"
expect desktop-logic '. desktop/apps/apps.gen.sh'
expect desktop-logic 'for c in $APPS_GEN_CRATES; do pkgs+=(-p "$c"); done'
expect desktop-logic '-p pikko-browser-core -p pikko-store -p pikko-apps-gen'
expect desktop-logic 'cargo test --manifest-path desktop/Cargo.toml --locked "${pkgs[@]}"'
expect desktop-logic 'cargo run --manifest-path desktop/Cargo.toml --locked -p pikko-apps-gen -- --check'
expect desktop-logic 'cargo clippy --manifest-path desktop/Cargo.toml --locked "${pkgs[@]}" --all-targets -- -D warnings'
expect desktop-logic 'bash desktop/bridge/run-tests.sh'
grep -qF "':(glob)desktop/apps/*/ui/gen/**'" "$here/full-test.sh" || fail "desktop-logic does not check the apps' generated TypeScript is committed"

# FULL_TEST_CC and FULL_TEST_SESSION pick tests by name; unset, every test runs.
run cc >/dev/null || fail "cc failed with stand-ins"
grep -q 'rig-run.sh desktop/docker/cc-tests/run.sh$' "$log" || fail "cc without FULL_TEST_CC does not run every test: $(cat "$log")"
FULL_TEST_CC="cc_look cc_stop" run cc >/dev/null || fail "cc with FULL_TEST_CC failed"
grep -q 'rig-run.sh desktop/docker/cc-tests/run.sh cc_look cc_stop$' "$log" || fail "FULL_TEST_CC is not passed on: $(cat "$log")"
run session >/dev/null || fail "session failed with stand-ins"
grep -q 'rig-run.sh desktop/docker/session-tests/run.sh$' "$log" || fail "session without FULL_TEST_SESSION does not run every test"
grep -q 'app-tests/run.sh' "$log" || fail "session without FULL_TEST_SESSION skips the app tests"
FULL_TEST_SESSION="units lock" run session >/dev/null || fail "session with FULL_TEST_SESSION failed"
grep -q 'rig-run.sh desktop/docker/session-tests/run.sh units lock$' "$log" || fail "FULL_TEST_SESSION is not passed on: $(cat "$log")"
grep -q 'build:test' "$log" || fail "session with FULL_TEST_SESSION no longer builds the interface"
! grep -q 'app-tests/run.sh\|cargo-tests.sh' "$log" || fail "session with FULL_TEST_SESSION still runs the other suites"

# The rig runs under the pikko-rig AppArmor profile only where it is
# installed (tools/box-apparmor.sh); elsewhere Docker's default is kept.
mkdir -p "$work/aa"
FULL_TEST_APPARMOR_DIR="$work/aa" run fmt >/dev/null || fail "fmt failed with stand-ins"
[ "$(cat "$work/apparmor")" = "" ] || [ "$(cat "$work/apparmor")" = unset ] || fail "no profile installed, but the rig got apparmor=$(cat "$work/apparmor")"
: >"$work/aa/pikko-rig"
FULL_TEST_APPARMOR_DIR="$work/aa" run fmt >/dev/null || fail "fmt failed with stand-ins"
[ "$(cat "$work/apparmor")" = pikko-rig ] || fail "profile installed, but the rig got apparmor=$(cat "$work/apparmor")"
PIKKO_RIG_APPARMOR=other FULL_TEST_APPARMOR_DIR="$work/aa" run fmt >/dev/null || fail "fmt failed with stand-ins"
[ "$(cat "$work/apparmor")" = other ] || fail "PIKKO_RIG_APPARMOR=other was not kept"

# packaging-scripts installs python3 in its container (workflow-test.sh and
# shard.py need it).
run packaging-scripts >/dev/null || fail "packaging-scripts failed with stand-ins"
grep -q 'apt-get -qq install -y .* python3' "$log" || fail "packaging-scripts' container gets no python3: $(cat "$log")"
# ... and runs the packaging tests through core/packaging/run-tests.sh, the
# list it shares with ci.yml.
grep -q 'sh core/packaging/run-tests-test.sh && sh core/packaging/run-tests.sh' "$log" || fail "packaging-scripts does not call core/packaging/run-tests.sh"
! grep -q 'for t in' "$log" || fail "packaging-scripts still keeps its own list of tests"
# ... and the apt phasing test in the OS rig, as that test's header says.
grep -q '^os-run.sh core/packaging/release/apt-phasing-test.sh$' "$log" || fail "packaging-scripts does not run apt-phasing-test.sh in the OS rig"

# os runs the os/ workspace's tests and clippy in the OS rig.
run os >/dev/null || fail "os failed with stand-ins"
grep -q '^os-run.sh bash -c cargo test --manifest-path os/Cargo.toml --workspace --locked &&' "$log" || fail "os does not test the os workspace: $(cat "$log")"
expect os 'cargo clippy --manifest-path os/Cargo.toml --workspace --all-targets --locked -- -D warnings'
# ... and the installer's plain-Python unit tests.
expect os 'python3 -B os/calamares/tests/t_unit.py'

# tools shellchecks the scripts in tools/ and runs the tools' own tests.
run tools >/dev/null || fail "tools failed with stand-ins"
expect tools 'sh tools/shellcheck.test.sh && sh tools/shellcheck.sh'
expect tools 'bash tools/full-test.test.sh'

# session builds the fixed stock labwc first, as ci.yml's desktop-session job
# does (without it the rig starts the image's labwc, rig.sh's rig_default_labwc).
run session >/dev/null || fail "session failed with stand-ins"
[ "$(sed -n 1p "$log")" = "build-run.sh --stock" ] || fail "session does not build the stock labwc first: $(cat "$log")"
FULL_TEST_SESSION=units run session >/dev/null || fail "session with FULL_TEST_SESSION failed"
[ "$(sed -n 1p "$log")" = "build-run.sh --stock" ] || fail "session with FULL_TEST_SESSION does not build the stock labwc first"
# cc gives the rig 8 GB, as ci.yml's os-labwc job does, then runs pap_offline
# with no network at all; with FULL_TEST_CC only the named tests run.
run cc >/dev/null || fail "cc failed with stand-ins"
grep -qx 'RIG_NETWORK= PIKKO_DOCKER_MEMORY=8g rig-run.sh desktop/docker/cc-tests/run.sh' "$work/env.log" || fail "cc does not run every test with 8 GB: $(cat "$work/env.log")"
grep -q '^RIG_NETWORK=none .* rig-run.sh desktop/docker/cc-tests/run.sh pap_offline$' "$work/env.log" || fail "cc does not run pap_offline with no network: $(cat "$work/env.log")"
FULL_TEST_CC=cc_look run cc >/dev/null || fail "cc with FULL_TEST_CC failed"
! grep -q pap_offline "$log" || fail "cc with FULL_TEST_CC still runs pap_offline"
# What CI runs that full-test leaves out is named in --help.
out=$(run --help)
printf '%s\n' "$out" | grep -qF 'sudo bash desktop/session/tests/shell-restart.sh' || fail "--help does not name shell-restart.sh as left out"

echo "FULL TEST TEST OK"
