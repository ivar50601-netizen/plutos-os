#!/usr/bin/env bash
# Everything CI checks (.github/workflows/ci.yml and image.yml), on one Linux x86_64
# machine with Docker and KVM, in Docker only: the jobs CI runs with cargo on the
# runner itself run inside the rig image here. Meant for the test box:
#   tools/box-run.sh --fetch -- tools/full-test.sh [STAGE...]
# Every stage runs even after a failure; each one's output goes to
# test-artifacts/full/<stage>.log, and a summary ends the run. Exits non-zero
# when any stage failed. STAGE names (default: all, in this order):
#   attribution fmt core desktop-logic notices ui session cc office appsrc pap
#   core-package desktop-package apps-package packaging-scripts image
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
# At most 16 GB per container (one runs at a time), so the box keeps the rest of
# its memory; PIKKO_DOCKER_MEMORY changes it ("" for no limit).
export PIKKO_DOCKER_MEMORY="${PIKKO_DOCKER_MEMORY-16g}"
# The rig's containers run under the pikko-rig AppArmor profile (user
# namespaces for WebKit's sandbox; load it once with tools/box-apparmor.sh).
export PIKKO_RIG_APPARMOR="${PIKKO_RIG_APPARMOR-pikko-rig}"
# The box has KVM: the image tests boot their VMs with it (TCG is many times slower).
export QEMU_ALLOW_KVM="${QEMU_ALLOW_KVM-1}"
DMEM=(); [ -n "$PIKKO_DOCKER_MEMORY" ] && DMEM=(--memory "$PIKKO_DOCKER_MEMORY" --memory-swap "$PIKKO_DOCKER_MEMORY")

ALL=(attribution fmt core desktop-logic notices ui session cc office appsrc pap
  core-package desktop-package apps-package firefox packaging-scripts image)
STAGES=("$@")
[ ${#STAGES[@]} -gt 0 ] || STAGES=("${ALL[@]}")

OUT=test-artifacts/full
mkdir -p "$OUT" && chmod 777 test-artifacts "$OUT"
chmod -R a+rwX desktop/ui
RIG=desktop/docker/rig-run.sh
UI=desktop/docker/ui-run.sh
ui_deps_done=0
ui_deps() { [ "$ui_deps_done" = 1 ] || { $UI npm ci && ui_deps_done=1; }; }

st_attribution() {
  sh core/docker/no-attribution-test.sh && core/docker/no-attribution.sh "origin/main..HEAD"
}
st_fmt() {
  $RIG bash -c 'for w in core desktop os; do cargo fmt --manifest-path /src/$w/Cargo.toml --all --check || exit 1; done'
}
st_core() {
  $RIG bash -c 'cd /src/core && cargo test --workspace --locked &&
    cargo test -p pikko-input-helper --features test-hooks --locked &&
    cargo clippy --workspace --all-targets --locked -- -D warnings'
}
st_desktop-logic() {
  $RIG bash -c 'cd /src && cargo test --manifest-path desktop/Cargo.toml --locked -p pikko-shell-core -p pikko-apps-core -p pikko-app-bridge -p pikko-office -p pikko-ringer -p pikko-signin-core -p pikko-browser-core -p pikko-store &&
    cargo clippy --manifest-path desktop/Cargo.toml --locked -p pikko-shell-core -p pikko-apps-core -p pikko-app-bridge -p pikko-office -p pikko-ringer -p pikko-signin-core -p pikko-browser-core -p pikko-store --all-targets -- -D warnings &&
    bash desktop/bridge/run-tests.sh' || return 1
  # The rig has no git; the committed-copy check of the generated TypeScript runs here.
  git diff --exit-code -- desktop/ui/src/gen &&
    [ -z "$(git ls-files --others --exclude-standard -- desktop/ui/src/gen)" ]
}
st_notices() {
  ui_deps || return 1
  $RIG python3 tools/third-party-notices.py cargo core/Cargo.toml desktop/Cargo.toml os/Cargo.toml --out "test-artifacts/full/crates.json" &&
    $UI python3 /src/tools/third-party-notices.py npm /src/desktop/ui --out /src/test-artifacts/full/npm.json &&
    python3 tools/third-party-notices.py write "$OUT/crates.json" "$OUT/npm.json" --out core/packaging/THIRD-PARTY-NOTICES.txt &&
    git diff --exit-code -- core/packaging/THIRD-PARTY-NOTICES.txt
}
st_ui() {
  ui_deps && $UI node --test /src/tools/old-colours.test.mjs && $UI node /src/tools/old-colours.mjs && $UI npm run lint && $UI npm run typecheck && $UI npx playwright test
}
st_session() {
  ui_deps && $UI npm run build:test &&
    $RIG desktop/docker/rig/cargo-tests.sh &&
    RIG_OUT=/src/test-artifacts/rig $RIG desktop/docker/session-tests/run.sh &&
    RIG_OUT=/src/test-artifacts/rig-apps $RIG desktop/docker/app-tests/run.sh
}
st_cc() {
  os/pikko-labwc/build-run.sh --test-hooks && ui_deps && $UI npm run build:test &&
    RIG_OUT=/src/test-artifacts/rig-cc $RIG desktop/docker/cc-tests/run.sh
}
st_office() {
  # Built in the rig's target volume, which the office container can't see: copy it out.
  $RIG bash -c 'cd /src && cargo build --release --locked --manifest-path core/Cargo.toml -p pikko-export &&
    install -m 755 core/target/release/pikko-export test-artifacts/full/pikko-export' &&
    docker build --progress=plain -f core/docker/office.Dockerfile -t pikko-office . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} --network none -v "$PWD":/src -w /src pikko-office \
      core/fidelity/run.sh --junit /src/test-artifacts/full/fidelity-junit.xml /src/test-artifacts/full/pikko-export \
      | tee "$OUT/fidelity.txt" && sh core/fidelity/gate.sh "$OUT/fidelity.txt" 60
}
st_appsrc() {
  docker build --progress=plain -f core/docker/appsrc.Dockerfile -t pikko-appsrc . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} --network none pikko-appsrc | tee "$OUT/appsrc.txt" && grep -qx 'APPSRC TEST OK' "$OUT/appsrc.txt"
}
st_pap() {
  # The rig has protoc-c (for the Qt plugin's C bindings) but no git: the
  # committed-copy check of the page contract's TypeScript runs here.
  $RIG bash -c 'cd /src && cargo test --manifest-path core/Cargo.toml --locked -p pap-schema -p pap-tree -p pap-page -p pap-accesskit -p pap-conformance &&
    desktop/pap-qt/regen.sh --check' || return 1
  git diff --exit-code -- desktop/ui/src/gen &&
    [ -z "$(git ls-files --others --exclude-standard -- desktop/ui/src/gen)" ]
}
st_core-package() {
  docker build --progress=plain -f core/docker/package.Dockerfile -t pikko-pkg . && docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-pkg
}
st_desktop-package() {
  docker build --progress=plain -f desktop/docker/package.Dockerfile -t pikko-desktop-pkg . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-desktop-pkg && docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-desktop-pkg bash /pikko-greeter-package-test.sh
}
st_apps-package() {
  docker build --progress=plain -f desktop/docker/apps-package.Dockerfile -t pikko-apps-pkg . && docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-apps-pkg
}
st_firefox() {
  docker build --progress=plain -f desktop/docker/firefox.Dockerfile -t pikko-firefox . &&
    docker run --rm ${DMEM[@]+"${DMEM[@]}"} pikko-firefox
}
st_packaging-scripts() {
  docker run --rm ${DMEM[@]+"${DMEM[@]}"} -v "$PWD":/src -w /src ubuntu:26.04 bash -c '
    apt-get -qq update >/dev/null && apt-get -qq install -y shellcheck apt-utils dpkg-dev gnupg curl ca-certificates jq >/dev/null &&
    shellcheck -s sh core/packaging/brew/*.sh core/packaging/release/*.sh &&
    for t in core/packaging/brew/bump-formula-test.sh core/packaging/brew/verify-formula-test.sh \
      core/packaging/release/check-tag-test.sh core/packaging/release/phase-percent-test.sh \
      core/packaging/release/phase-packages-test.sh core/packaging/release/build-apt-site-test.sh \
      core/packaging/release/phase-fetch-test.sh core/packaging/release/workflow-test.sh; do
      sh "$t" || { echo "FAILED: $t"; exit 1; }; done'
}
st_image() {
  os/docker/os-run.sh --privileged --both os/docker/image-tests/t_boot.sh &&
    os/docker/os-run.sh --privileged --both os/docker/image-tests/t_memory.sh
}

declare -A RESULT TIME
for s in "${STAGES[@]}"; do
  declare -F "st_$s" >/dev/null || { echo "full-test: no stage '$s' (have: ${ALL[*]})" >&2; exit 2; }
done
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
