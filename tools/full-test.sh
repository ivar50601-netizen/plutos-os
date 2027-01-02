#!/usr/bin/env bash
# shellcheck disable=SC2329 # the st_ functions are called by name, as "st_$s"
# Everything CI checks (.github/workflows/ci.yml and image.yml), on one Linux x86_64
# machine with Docker and KVM, in Docker only: the jobs CI runs with cargo on the
# runner itself run inside the rig image here. Meant for the test box:
#   tools/box-run.sh --fetch -- tools/full-test.sh [STAGE...]
#   tools/full-test.sh --help      (prints this and the stage names)
# Every stage runs even after a failure; each one's output goes to
# test-artifacts/full/<stage>.log, and a summary ends the run. Exits non-zero
# when any stage failed, and 2 for a stage name it doesn't know.
# STAGE names (default: all, in this order):
#   attribution tools fmt core desktop-logic notices ui session cc office appsrc
#   pap os core-package desktop-package apps-package firefox packaging-scripts image
# To rerun only some tests of a long stage, name them (space-separated):
#   FULL_TEST_SESSION="units lock" tools/full-test.sh session
#     session-tests/run.sh runs only those; the cargo and app tests are skipped.
#   FULL_TEST_CC="cc_look cc_stop" tools/full-test.sh cc
#     cc-tests/run.sh runs only those.
# Left out (CI runs them; they need what a container here doesn't have):
#   packaging-scripts' sudo bash desktop/session/tests/shell-restart.sh
#     (root, and systemd as PID 1);
#   os-labwc's check that the shipped labwc .deb has no test hooks
#     (dpkg-deb on the host).
set -uo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
cd "$(dirname "$0")/.." || exit 2
# At most 16 GB per container (one runs at a time), so the box keeps the rest of
# its memory; PIKKO_DOCKER_MEMORY changes it ("" for no limit).
export PIKKO_DOCKER_MEMORY="${PIKKO_DOCKER_MEMORY-16g}"
# On the test box the rig's containers run under the pikko-rig AppArmor
# profile (user namespaces for WebKit's sandbox, which Ubuntu 24.04 and later
# deny by default). tools/box-apparmor.sh installs it in /etc/apparmor.d and
# loads it; Docker refuses to start a container under a profile that isn't
# loaded, so it is used only where it is installed. Elsewhere the containers
# keep Docker's default profile: the stages that start WebKit (session, cc)
# may then need `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`,
# as ci.yml's desktop-session job does, or the profile in tools/box/pikko-rig.apparmor.
# PIKKO_RIG_APPARMOR set (even to "") wins; FULL_TEST_APPARMOR_DIR is for the tests.
if [ -z "${PIKKO_RIG_APPARMOR+set}" ] && [ -f "${FULL_TEST_APPARMOR_DIR:-/etc/apparmor.d}/pikko-rig" ]; then
  PIKKO_RIG_APPARMOR=pikko-rig
fi
export PIKKO_RIG_APPARMOR="${PIKKO_RIG_APPARMOR-}"
# The box has KVM: the image tests boot their VMs with it (TCG is many times slower).
export QEMU_ALLOW_KVM="${QEMU_ALLOW_KVM-1}"
DMEM=(); [ -n "$PIKKO_DOCKER_MEMORY" ] && DMEM=(--memory "$PIKKO_DOCKER_MEMORY" --memory-swap "$PIKKO_DOCKER_MEMORY")

ALL=(attribution tools fmt core desktop-logic notices ui session cc office appsrc
  pap os core-package desktop-package apps-package firefox packaging-scripts image)
usage() { # the comment at the top of this file, then the stage names
  sed -n '2,/^set /p' "$SELF" | sed -e '$d' -e '/^# shellcheck /d' -e 's/^# \{0,1\}//'
  echo
  echo "Stages: ${ALL[*]}"
}
case "${1:-}" in -h | --help) usage; exit 0 ;; esac
STAGES=("$@")
[ ${#STAGES[@]} -gt 0 ] || STAGES=("${ALL[@]}")
# Checked before anything in the checkout changes.
for s in "${STAGES[@]}"; do
  case " ${ALL[*]} " in *" $s "*) ;; *) echo "full-test: no stage '$s' (have: ${ALL[*]})" >&2; exit 2 ;; esac
done

OUT=test-artifacts/full
mkdir -p "$OUT" && chmod 777 test-artifacts "$OUT"
chmod -R a+rwX desktop/ui
RIG=desktop/docker/rig-run.sh
UI=desktop/docker/ui-run.sh
ui_deps_done=0
ui_deps() { [ "$ui_deps_done" = 1 ] || { $UI npm ci && ui_deps_done=1; }; }

# CI: ci.yml no-attribution
st_attribution() {
  sh core/docker/no-attribution-test.sh && core/docker/no-attribution.sh "origin/main..HEAD"
}
# CI: none yet (a GitHub-hosted job could run the same commands; it has shellcheck)
st_tools() {
  # Every script in tools/ through shellcheck, and the tests of the tools themselves.
  docker run --rm ${DMEM[@]+"${DMEM[@]}"} -v "$PWD":/src -w /src ubuntu:26.04 bash -c '
    apt-get -qq update >/dev/null && apt-get -qq install -y shellcheck git >/dev/null &&
    sh tools/shellcheck.test.sh && sh tools/shellcheck.sh && bash tools/full-test.test.sh &&
    bash desktop/docker/rig-prune.test.sh'
}
# CI: ci.yml desktop-logic (its rustfmt step)
st_fmt() {
  # shellcheck disable=SC2016 # $w is the rig's, expanded inside the container
  $RIG bash -c 'for w in core desktop os; do cargo fmt --manifest-path /src/$w/Cargo.toml --all --check || exit 1; done'
}
# CI: ci.yml test, test-hooks and core-clippy
st_core() {
  $RIG bash -c 'cd /src/core && cargo test --workspace --locked &&
    cargo test -p pikko-input-helper --features test-hooks --locked &&
    cargo test -p pap-tree --features test-hooks --locked --lib --test waitfor &&
    cargo test -p pikko-agent --features pap-tree/test-hooks,pikko-agent/test-hooks --locked --lib --test computer_bench &&
    cargo clippy -p pikko-link -p agentd --features pikko-link/test-hooks,agentd/test-hooks --all-targets --locked -- -D warnings &&
    cargo clippy --workspace --all-targets --locked -- -D warnings'
}
# CI: ci.yml desktop-logic (its rustfmt step is the fmt stage)
st_desktop-logic() {
  # The pure crates, apps-gen, and each framework app's backend, which
  # desktop/apps/apps.gen.sh lists (APPS_GEN_CRATES; it may be empty).
  # shellcheck disable=SC2016 # the script is the rig's, expanded inside the container
  $RIG bash -c 'cd /src && . desktop/apps/apps.gen.sh || exit 1
    pkgs=(-p pikko-shell-core -p pikko-apps-core -p pikko-app-bridge -p pikko-office -p pikko-ringer -p pikko-signin-core -p pikko-browser-core -p pikko-store -p pikko-apps-gen)
    for c in $APPS_GEN_CRATES; do pkgs+=(-p "$c"); done
    cargo test --manifest-path desktop/Cargo.toml --locked "${pkgs[@]}" &&
    cargo run --manifest-path desktop/Cargo.toml --locked -p pikko-apps-gen -- --check &&
    cargo clippy --manifest-path desktop/Cargo.toml --locked "${pkgs[@]}" --all-targets -- -D warnings &&
    bash desktop/bridge/run-tests.sh' || return 1
  # The rig has no git; the committed-copy check of the generated TypeScript
  # (the bridge's, and each app backend's in desktop/apps/<name>/ui/gen) runs here.
  git diff --exit-code -- desktop/ui/src/gen ':(glob)desktop/apps/*/ui/gen/**' &&
    [ -z "$(git ls-files --others --exclude-standard -- desktop/ui/src/gen ':(glob)desktop/apps/*/ui/gen/**')" ]
}
# CI: ci.yml notices
st_notices() {
  ui_deps || return 1
  $RIG python3 tools/third-party-notices.py cargo core/Cargo.toml desktop/Cargo.toml os/Cargo.toml --out "test-artifacts/full/crates.json" &&
    $UI python3 /src/tools/third-party-notices.py npm /src/desktop/ui --out /src/test-artifacts/full/npm.json &&
    python3 tools/third-party-notices.py write "$OUT/crates.json" "$OUT/npm.json" --out core/packaging/THIRD-PARTY-NOTICES.txt &&
    git diff --exit-code -- core/packaging/THIRD-PARTY-NOTICES.txt
}
# CI: ci.yml desktop-ui (and packaging-scripts' old-colours step)
st_ui() {
  ui_deps && $UI node --test /src/tools/old-colours.test.mjs && $UI node /src/tools/old-colours.mjs && $UI npm run lint && $UI npm run typecheck && $UI npx playwright test
}
# CI: ci.yml desktop-session
st_session() {
  local names=()
  read -ra names <<<"${FULL_TEST_SESSION:-}"
  # The rig starts the stock labwc built with the fixed wlroots; without it,
  # the image's own labwc, whose wlroots corrupts its heap (rig.sh).
  os/pikko-labwc/build-run.sh --stock || return 1
  if [ ${#names[@]} -gt 0 ]; then
    ui_deps && $UI npm run build:test &&
      RIG_OUT=/src/test-artifacts/rig $RIG desktop/docker/session-tests/run.sh "${names[@]}"
    return
  fi
  ui_deps && $UI npm run build:test &&
    $RIG desktop/docker/rig/cargo-tests.sh &&
    RIG_OUT=/src/test-artifacts/rig $RIG desktop/docker/session-tests/run.sh &&
    RIG_OUT=/src/test-artifacts/rig-apps $RIG desktop/docker/app-tests/run.sh
}
# CI: ci.yml os-labwc
st_cc() {
  local names=()
  read -ra names <<<"${FULL_TEST_CC:-}"
  os/pikko-labwc/build-run.sh --test-hooks && ui_deps && $UI npm run build:test || return 1
  if [ ${#names[@]} -gt 0 ]; then
    PIKKO_DOCKER_MEMORY=8g RIG_OUT=/src/test-artifacts/rig-cc $RIG desktop/docker/cc-tests/run.sh "${names[@]}"
    return
  fi
  # 8 GB, as in CI: browser_mem's budget test checks the container has that.
  # Then the offline test with no network at all (it skips when there is one).
  PIKKO_DOCKER_MEMORY=8g RIG_OUT=/src/test-artifacts/rig-cc $RIG desktop/docker/cc-tests/run.sh &&
    RIG_NETWORK=none RIG_OUT=/src/test-artifacts/rig-cc $RIG desktop/docker/cc-tests/run.sh pap_offline
}
# CI: ci.yml core-office
st_office() {
  # Built in the rig's target volume, which the office container can't see: copy it out.
  $RIG bash -c 'cd /src && cargo build --release --locked --manifest-path core/Cargo.toml -p pikko-export &&
    install -m 755 core/target/release/pikko-export test-artifacts/full/pikko-export' &&
    docker build --progress=plain -f core/docker/office.Dockerfile -t pikko-office . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} --network none -v "$PWD":/src -w /src pikko-office \
      core/fidelity/run.sh --junit /src/test-artifacts/full/fidelity-junit.xml /src/test-artifacts/full/pikko-export \
      | tee "$OUT/fidelity.txt" && sh core/fidelity/gate.sh "$OUT/fidelity.txt" 60
}
# CI: ci.yml core-appsrc
st_appsrc() {
  docker build --progress=plain -f core/docker/appsrc.Dockerfile -t pikko-appsrc . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} --network none pikko-appsrc | tee "$OUT/appsrc.txt" && grep -qx 'APPSRC TEST OK' "$OUT/appsrc.txt"
}
# CI: ci.yml pap
st_pap() {
  # The rig has protoc-c (for the Qt plugin's C bindings) but no git: the
  # committed-copy check of the page contract's TypeScript runs here.
  $RIG bash -c 'cd /src && cargo test --manifest-path core/Cargo.toml --locked -p pap-schema -p pap-tree -p pap-page -p pap-accesskit -p pap-conformance &&
    desktop/pap-qt/regen.sh --check' || return 1
  git diff --exit-code -- desktop/ui/src/gen &&
    [ -z "$(git ls-files --others --exclude-standard -- desktop/ui/src/gen)" ]
}
# CI: only pikko-snapup's tests (ci.yml os-snapup); the rest of the os workspace has none yet
st_os() {
  # The os/ workspace (installer, hardware check, updates, USB writer,
  # conversion, recovery...): its unit tests use pretend disks and commands,
  # so none needs root, a loop device or QEMU; those checks are in
  # os/docker/*-tests. The one test that needs mkntfs images is #[ignore]d
  # with its reason (os/install/tests/ntfs_probes.rs).
  # Then the installer's plain-Python unit tests (its words, jargon and step
  # order), which need only python3.
  os/docker/os-run.sh bash -c 'cargo test --manifest-path os/Cargo.toml --workspace --locked &&
    cargo clippy --manifest-path os/Cargo.toml --workspace --all-targets --locked -- -D warnings &&
    python3 -B os/calamares/tests/t_unit.py'
}
# CI: ci.yml core-package
st_core-package() {
  docker build --progress=plain -f core/docker/package.Dockerfile -t pikko-pkg . && docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-pkg
}
# CI: ci.yml desktop-package
st_desktop-package() {
  docker build --progress=plain -f desktop/docker/package.Dockerfile -t pikko-desktop-pkg . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-desktop-pkg && docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-desktop-pkg bash /pikko-greeter-package-test.sh
}
# CI: ci.yml desktop-apps-package
st_apps-package() {
  docker build --progress=plain -f desktop/docker/apps-package.Dockerfile -t pikko-apps-pkg . && docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-apps-pkg
}
# CI: ci.yml desktop-firefox
st_firefox() {
  docker build --progress=plain -f desktop/docker/firefox.Dockerfile -t pikko-firefox . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-firefox
}
# CI: ci.yml packaging-scripts
st_packaging-scripts() {
  # core/packaging/run-tests.sh has the list of tests (the same as ci.yml's).
  # apt-phasing-test.sh, which no CI job runs yet, proves apt really holds
  # back a phased update; it needs the OS rig's apt.
  docker run --rm ${DMEM[@]+"${DMEM[@]}"} -v "$PWD":/src -w /src ubuntu:26.04 bash -c '
    apt-get -qq update >/dev/null && apt-get -qq install -y shellcheck apt-utils dpkg-dev gnupg curl ca-certificates jq python3 >/dev/null &&
    sh core/packaging/run-tests-test.sh && sh core/packaging/run-tests.sh' &&
    os/docker/os-run.sh core/packaging/release/apt-phasing-test.sh
}
# CI: image.yml boot and memory
st_image() {
  os/docker/os-run.sh --privileged --both os/docker/image-tests/t_boot.sh &&
    os/docker/os-run.sh --privileged --both os/docker/image-tests/t_memory.sh
}

declare -A RESULT TIME
for s in "${STAGES[@]}"; do
  start=$(date +%s)
  echo "==> $s  ($(date +%H:%M:%S))"
  if "st_$s" >"$OUT/$s.log" 2>&1; then RESULT[$s]=PASS; else RESULT[$s]=FAIL; fi
  TIME[$s]=$(( $(date +%s) - start ))
  echo "    ${RESULT[$s]} in ${TIME[$s]} s"
  [ "${RESULT[$s]}" = FAIL ] && tail -n 15 "$OUT/$s.log" | sed 's/^/    | /'
done

echo
echo "Summary (logs in $OUT/):"
failed=0
for s in "${STAGES[@]}"; do
  printf '  %-18s %s  %5ss\n' "$s" "${RESULT[$s]}" "${TIME[$s]}"
  [ "${RESULT[$s]}" = PASS ] || failed=1
done
exit "$failed"
