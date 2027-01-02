#!/bin/sh
# Checks that release.yml fails closed: a tag that doesn't match the version
# stops the run, and nothing is published as Latest without a clear verdict.
# Run from anywhere: sh core/packaging/release/workflow-test.sh
set -eu
root=$(cd "$(dirname "$0")/../../.." && pwd)
wf="$root/.github/workflows/release.yml"
phase="$root/.github/workflows/phase.yml"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

# 1. Every run step uses bash with -eo pipefail (GitHub's "shell: bash").
awk '/^defaults:/ { d = 1; next } d && /^  run:/ { r = 1; next } d && r && /^    shell: bash[ \t]*$/ { ok = 1 } /^[a-z]/ { d = 0; r = 0 } END { exit !ok }' "$wf" \
    || fail "release.yml has no top-level defaults.run.shell: bash"

# 2. The tag check step, run exactly as written, stops on a mismatch and
#    writes no outputs; on a match it writes version and prerelease.
cmd=$(awk '/^      - id: check[ \t]*$/ { f = 1; next } f && /^        run: / { sub(/^        run: /, ""); print; exit }' "$wf")
[ -n "$cmd" ] || fail "no single-line run for the 'check' step"
version=$(sh "$root/core/packaging/release/check-tag.sh" "v$(awk -F'"' '/^\[workspace.package\]/ { p = 1 } p && /^version/ { print $2; exit }' "$root/core/Cargo.toml")" "$root/core/Cargo.toml" | sed -n 's/^version=//p')
run_step() {
    : > "$work/out"
    (cd "$root" && GITHUB_REF_NAME=$1 GITHUB_OUTPUT="$work/out" RUNNER_TEMP="$work" bash -e -o pipefail -c "$cmd") >/dev/null 2>&1
}
if run_step v999.0.0; then fail "a mismatched tag passed the check step"; fi
[ ! -s "$work/out" ] || fail "a mismatched tag still wrote outputs: $(cat "$work/out")"
run_step "v$version" || fail "the matching tag v$version failed the check step"
if ! grep -qx "version=$version" "$work/out" || ! grep -qx "prerelease=false" "$work/out"; then
    fail "outputs: $(cat "$work/out")"
fi

# 3. Jobs that publish only run with a version from the check.
for job in publish bump-tap; do
    awk -v job="  $job:" '$0 == job { f = 1; next } f && /^  [a-z]/ { exit } f && /^    if: .*needs\.version\.outputs\.version != '\'''\''/ { ok = 1 } END { exit !ok }' "$wf" \
        || fail "job $job is not guarded by needs.version.outputs.version != ''"
done

# 4. The release kind comes from release-kind.sh, which refuses anything unclear.
# shellcheck disable=SC2016 # the literal text of the workflow step
grep -q 'sh core/packaging/release/release-kind.sh "$PRERELEASE"' "$wf" || fail "attach step does not use release-kind.sh"
kind="$root/core/packaging/release/release-kind.sh"
[ "$(sh "$kind" false)" = "--latest" ] || fail "false should give --latest"
[ "$(sh "$kind" true)" = "--prerelease" ] || fail "true should give --prerelease"
for bad in "" TRUE yes 0 "false "; do
    if sh "$kind" "$bad" >/dev/null 2>&1; then fail "release-kind accepted '$bad'"; fi
done
# 5. Phased roll-out (Task 14). One Pages writer at a time: release.yml's deploy
#    job and phase.yml share one concurrency group that never cancels a run.
pages_group() { # file -> "<group> <cancel-in-progress>" of the first job-level concurrency block
    awk '/^    concurrency:/ { c = 1; next } c && /^      group: / { g = $2 } c && /^      cancel-in-progress: / { x = $2 } c && /^    [a-z-]/ { c = 0 } /^  [a-z]/ { if (g != "") exit } END { print g, x }' "$1"
}
[ -f "$phase" ] || fail "phase.yml does not exist"
rg=$(pages_group "$wf")
pg=$(pages_group "$phase")
[ "$rg" = "pikko-pages false" ] || fail "release.yml deploy job concurrency is '$rg', wanted 'pikko-pages false'"
[ "$pg" = "$rg" ] || fail "phase.yml concurrency '$pg' differs from release.yml '$rg'"
# the concurrency block belongs to the job that deploys Pages
awk '/^  [a-z]/ { job = $1 } /^    concurrency:/ { cj = job } /uses: actions\/deploy-pages/ { dj = job } END { exit !(cj != "" && cj == dj) }' "$wf" || fail "release.yml: the concurrency group is not on the deploy job"
awk '/^  [a-z]/ { job = $1 } /^    concurrency:/ { cj = job } /uses: actions\/deploy-pages/ { dj = job } END { exit !(cj != "" && cj == dj) }' "$phase" || fail "phase.yml: the concurrency group is not on the deploy job"

# 6. Both workflows build the site with the shared script, verify it before
#    deploying, and the verify step comes first in the file.
for f in "$wf" "$phase"; do
    grep -q 'sh core/packaging/release/build-apt-site.sh ' "$f" || fail "$(basename "$f") does not use build-apt-site.sh"
    grep -q 'sh core/packaging/release/verify-apt-site.sh ' "$f" || fail "$(basename "$f") does not verify the site"
    if grep -q 'apt-ftparchive' "$f"; then fail "$(basename "$f") builds the repository inline instead of build-apt-site.sh"; fi
    v=$(grep -n 'verify-apt-site.sh ' "$f" | head -n 1 | cut -d: -f1)
    d=$(grep -n 'uses: actions/deploy-pages' "$f" | head -n 1 | cut -d: -f1)
    [ -n "$v" ] || fail "$(basename "$f"): no verify step"
    [ -n "$d" ] || fail "$(basename "$f"): no deploy step"
    [ "$v" -lt "$d" ] || fail "$(basename "$f"): the site is not verified before deploy-pages"
done
# shellcheck disable=SC2016 # the literal text of the workflow
grep -q 'PIKKO_APT_SIGNING_KEY: ${{ secrets.PIKKO_APT_SIGNING_KEY }}' "$phase" || fail "phase.yml does not pass the signing key to the build"
grep -q -- '--require-version' "$phase" || fail "phase.yml does not require the newest release in the pool"
# A full release and a test build attach the signed list of the debs their own build
# jobs made, and the site builds take a release's debs only when they match it.
# shellcheck disable=SC2016 # the literal text of the workflows
{
    grep -qF 'sh core/packaging/release/debs-list.sh sign list/SHA256SUMS-debs.asc "$GITHUB_REF_NAME" debs/*.deb' "$wf" || fail "release.yml does not sign the list of its debs"
    grep -qF 'if [ "$kind" = --latest ]; then files+=(list/SHA256SUMS-debs.asc); fi' "$wf" || fail "release.yml does not attach the list to a full release"
    tyml="$root/.github/workflows/testing.yml"
    grep -qF 'sh core/packaging/release/debs-list.sh sign list/SHA256SUMS-debs.asc "$TAG" debs/*.deb' "$tyml" || fail "testing.yml does not sign the list of its debs"
    grep -qF 'gh release create "$TAG" debs/*.deb list/SHA256SUMS-debs.asc ' "$tyml" || fail "testing.yml does not attach the list"
    for s in phase-fetch.sh testing-fetch.sh; do
        grep -qF 'sh "$here/debs-list.sh" check "$tag" ' "$root/core/packaging/release/$s" || fail "$s takes debs without checking them against their list"
    done
}

# 7. phase.yml: daily 03:30 UTC plus manual runs, bash -eo pipefail, full
#    releases only, and it never builds code.
grep -q "^    - cron: '30 3 \* \* \*'" "$phase" || fail "phase.yml is not scheduled daily at 03:30 UTC"
grep -q '^  workflow_dispatch:' "$phase" || fail "phase.yml has no workflow_dispatch"
awk '/^defaults:/ { d = 1; next } d && /^  run:/ { r = 1; next } d && r && /^    shell: bash[ \t]*$/ { ok = 1 } /^[a-z]/ { d = 0; r = 0 } END { exit !ok }' "$phase" \
    || fail "phase.yml has no top-level defaults.run.shell: bash"
grep -q -- '--exclude-pre-releases' "$phase" || fail "phase.yml does not exclude pre-releases"
grep -q -- '--exclude-drafts' "$phase" || fail "phase.yml does not exclude drafts"
if grep -Eq 'cargo|docker|rustup|rust-toolchain|dpkg-buildpackage|make ' "$phase"; then fail "phase.yml builds code"; fi
if grep -q 'push:' "$phase"; then fail "phase.yml runs on push"; fi
# 8. The signed image (Task 18): publish-image needs build and publish, publish does not need
#    publish-image (an image failure never blocks apt fixes), the image comes from this run's
#    deb-amd64 artifact (never the Pages site), and the job is gated on vars.PIKKO_IMAGE_PUBLISH.
job_block() { # job name -> the job's lines
    awk -v job="  $1:" '$0 == job { f = 1; print; next } f && /^  [a-z]/ { exit } f { print }' "$wf"
}
needs_of() { # job name -> its needs list, one per line
    job_block "$1" | sed -n 's/^    needs: *//p' | head -n 1 | tr -d '[],' | tr ' ' '\n' | awk 'NF'
}
img=$(job_block publish-image)
[ -n "$img" ] || fail "release.yml has no publish-image job"
needs_of publish-image | grep -qx build || fail "publish-image does not need build"
needs_of publish-image | grep -qx publish || fail "publish-image does not need publish"
needs_of publish-image | grep -qx version || fail "publish-image does not need version"
if needs_of publish | grep -qx publish-image; then fail "publish needs publish-image: an image failure would block apt fixes"; fi
for other in bump-tap build test-linux; do
    if needs_of "$other" | grep -qx publish-image; then fail "$other needs publish-image"; fi
done
# shellcheck disable=SC2016 # literal workflow text
echo "$img" | grep -q "^    if: .*vars\.PIKKO_IMAGE_PUBLISH == 'true'" || fail "publish-image is not gated on vars.PIKKO_IMAGE_PUBLISH == 'true'"
echo "$img" | grep -q "needs.version.outputs.prerelease == 'false'" || fail "publish-image does not run for full releases only"
echo "$img" | grep -q 'name: deb-amd64' || fail "publish-image does not download the deb-amd64 artifact"
echo "$img" | grep -q -- '--local-debs' || fail "publish-image does not pass --local-debs"
echo "$img" | grep -q 'build-iso.sh' || fail "publish-image does not run build-iso.sh"
if echo "$img" | grep -v '^ *#' | grep -Eqi 'github\.io|pages|apt\.pikko|apt install|apt-get install[^|]* pikko'; then fail "publish-image fetches from the Pages site or the apt repository"; fi
echo "$img" | grep -q 'sign\.sh' || fail "publish-image does not sign"
echo "$img" | grep -q 'gh release upload' || fail "publish-image does not use gh release upload"
# shellcheck disable=SC2016 # literal workflow text
echo "$img" | grep -qF 'pikko-os-$VERSION-amd64.iso' || fail "publish-image does not attach the ISO"
echo "$img" | grep -q ' SHA256SUMS ' || fail "publish-image does not attach SHA256SUMS"
echo "$img" | grep -q 'SHA256SUMS\.minisig' || fail "publish-image does not attach SHA256SUMS.minisig"
echo "$img" | grep -q 'secrets\.PIKKO_IMAGE_SIGNING_KEY' || fail "publish-image does not read the signing key from the secret"
# the image workflow runs on pull requests touching os/image/** and uploads nothing
imgwf="$root/.github/workflows/image.yml"
[ -f "$imgwf" ] || fail "image.yml does not exist"
grep -q "^  pull_request:" "$imgwf" || fail "image.yml does not run on pull requests"
grep -q "'os/image/\*\*'" "$imgwf" || fail "image.yml is not limited to os/image/** changes"
grep -q 't_boot.sh' "$imgwf" || fail "image.yml does not run t_boot.sh"
if grep -Eq 'upload-artifact|gh release|sign\.sh|secrets\.' "$imgwf"; then fail "image.yml uploads or signs something"; fi
# 9. The testing channel: testing.yml is only called, by
#    ci.yml's testing-channel job, which waits for every test job and runs in a full run on integration-0.4.0 or release/*
#    pushes only, once the founder turned PIKKO_TESTING_PUBLISH on. The signing key and the
#    deploy are in one job, in the same environment and Pages group as a release.
tw="$root/.github/workflows/testing.yml"
ci="$root/.github/workflows/ci.yml"
[ -f "$tw" ] || fail "testing.yml does not exist"
grep -q '^  workflow_call:' "$tw" || fail "testing.yml is not a called workflow"
if grep -Eq '^  (push|pull_request|pull_request_target|workflow_dispatch|schedule):' "$tw"; then fail "testing.yml can be started by something other than ci.yml"; fi
awk '/^defaults:/ { d = 1; next } d && /^  run:/ { r = 1; next } d && r && /^    shell: bash[ \t]*$/ { ok = 1 } /^[a-z]/ { d = 0; r = 0 } END { exit !ok }' "$tw" \
    || fail "testing.yml has no top-level defaults.run.shell: bash"
tp=$(awk '$0 == "  publish:" { f = 1; print; next } f && /^  [a-z]/ { exit } f { print }' "$tw")
# The key is read twice, both in publish: to sign the list of this build's debs, and the site.
[ "$(grep -c 'secrets\.PIKKO_APT_SIGNING_KEY' "$tw")" = 2 ] || fail "testing.yml must read the apt signing key exactly twice"
[ "$(echo "$tp" | grep -c 'secrets\.PIKKO_APT_SIGNING_KEY')" = 2 ] || fail "testing.yml reads the apt signing key outside the publish job"
echo "$tp" | grep -q 'secrets\.PIKKO_APT_SIGNING_KEY' || fail "the signing key is not in the publish job"
echo "$tp" | grep -q '^      name: github-pages$' || fail "testing publish is not in the github-pages environment"
echo "$tp" | grep -q '^      group: pikko-pages$' || fail "testing publish is not in the pikko-pages group"
echo "$tp" | grep -q 'cancel-in-progress: false' || fail "testing publish can be cancelled"
v=$(grep -n 'verify-apt-site.sh ' "$tw" | head -n 1 | cut -d: -f1)
d=$(grep -n 'uses: actions/deploy-pages' "$tw" | head -n 1 | cut -d: -f1)
if [ -z "$v" ] || [ -z "$d" ] || [ "$v" -ge "$d" ]; then fail "testing.yml does not verify the site before deploy-pages"; fi
grep -q 'sh core/packaging/release/build-apt-site.sh ' "$tw" || fail "testing.yml does not use build-apt-site.sh"
if grep -q 'apt-ftparchive' "$tw"; then fail "testing.yml builds the repository inline"; fi
cj=$(awk '$0 == "  testing-channel:" { f = 1; print; next } f && /^  [a-z]/ { exit } f { print }' "$ci")
[ -n "$cj" ] || fail "ci.yml has no testing-channel job"
# Only the branches the github-pages environment allows, listed once: the list in
# testing-channel's condition must stay within the policy testing.yml records
# (this test cannot read the environment itself).
echo "$cj" | grep -qF "(contains(fromJSON('[\"refs/heads/integration-0.4.0\"]'), github.ref) || startsWith(github.ref, 'refs/heads/release/'))" || fail "testing-channel's branch list changed: update it, testing.yml's policy line and this check together"
policy=$(sed -n 's/^# github-pages deployment policy: branches \(.*\); tags .*/\1/p' "$tw")
[ -n "$policy" ] || fail "testing.yml does not record the github-pages deployment policy"
# shellcheck disable=SC2016 # literal Markdown code spans
for b in '`integration-0.4.0`' '`release/*`'; do
    case ", $policy," in *", $b,"*) ;; *) fail "testing-channel publishes from $b, which the github-pages policy ($policy) does not allow" ;; esac
done
echo "$cj" | grep -q "github.event_name == 'push'" || fail "testing-channel can run on a pull request"
echo "$cj" | grep -q "vars.PIKKO_TESTING_PUBLISH == 'true'" || fail "testing-channel is not gated on vars.PIKKO_TESTING_PUBLISH"
echo "$cj" | grep -q "uses: ./.github/workflows/testing.yml" || fail "testing-channel does not call testing.yml"
echo "$cj" | grep -q "needs.changes.outputs.full == 'true'" || fail "testing-channel can publish from a unit-only run"
# every other job of ci.yml that runs on a push must be waited for
awk '/^jobs:/ { j = 1; next } j && /^  [a-z][a-z0-9-]*:[ \t]*$/ { sub(/:.*/, ""); gsub(/ /, ""); print }' "$ci" > "$work/ci-jobs"
while read -r job; do
    # test-macos is paused (ADR-0069): a skipped job it waited for would stop it publishing.
    case "$job" in testing-channel | no-attribution | labwc-upstream | full-report | test-macos) continue ;; esac
    echo "$cj" | grep -q "^      - $job$" || fail "testing-channel does not wait for the $job job"
done < "$work/ci-jobs"
# the other site builders keep the testing suite, or their deploy would remove it
for f in "$wf" "$phase"; do
    grep -q 'testing-fetch.sh testing-debs' "$f" || fail "$(basename "$f") does not fetch the test builds"
    # shellcheck disable=SC2016 # literal workflow text
    grep -q 'build-apt-site.sh site site/pool "$RUNNER_TEMP/phase-table" testing-debs' "$f" || fail "$(basename "$f") does not build the testing suite"
done
# 10. The project's own runners. hetzner (the Hetzner computer) takes the
#     unit jobs of pushes to main, release/** and integration-* (ADR-0064:
#     pull requests run on GitHub's runners), and (one of its runners,
#     labelled remote) remote tests; integration (the home PC) the full runs.
#     Neither ever runs anything for a pull request, and
#     nothing on them needs sudo, installs a toolchain or uses actions/cache.
#     Every runs-on that names them is one of the guarded forms below, word
#     for word, so a change to a guard has to change this test too.
guard_box="github.event_name == 'push' && (github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/heads/release/') || startsWith(github.ref, 'refs/heads/integration-'))"
guard_int="github.event_name == 'push' && (startsWith(github.ref, 'refs/heads/release/') || startsWith(github.ref, 'refs/heads/integration-'))"
own_runs_on() { # $1: line -> prints box or integration when it is a guarded form
    for pre in "" "matrix.arch == 'amd64' && " "matrix.os == 'ubuntu-24.04' && " "matrix.os == 'ubuntu-24.04' && needs.changes.outputs.code == 'true' && "; do
        for hosted in "'ubuntu-24.04'" "matrix.runner" "matrix.os"; do
            [ "$1" = "runs-on: \${{ $pre($guard_box) && fromJSON('[\"self-hosted\", \"hetzner\"]') || $hosted }}" ] && { echo box; return 0; }
            [ "$1" = "runs-on: \${{ $pre($guard_int) && fromJSON('[\"self-hosted\", \"integration\"]') || $hosted }}" ] && { echo integration; return 0; }
        done
    done
    return 1
}
for f in "$root"/.github/workflows/*.yml; do
    name=$(basename "$f")
    code=$(grep -v '^[[:space:]]*#' "$f")
    if echo "$code" | grep -q 'pull_request_target'; then fail "$name uses pull_request_target"; fi
    # What starts it: the keys under on:.
    triggers=$(awk '/^on:/ { o = 1; next } o && /^[^ ]/ { exit } o && /^  [a-z_]+:/ { sub(/^  /, ""); sub(/:.*/, ""); print }' "$f")
    if [ "$triggers" = workflow_dispatch ]; then
        continue # started by hand by a writer (remote-test.yml, checked below)
    fi
    echo "$code" | sed 's/^ *//' > "$work/code"
    while IFS= read -r line; do
        case "$line" in
            runs-on:*)
                if own_runs_on "$line" >/dev/null; then continue; fi
                if echo "$line" | grep -Eq '^runs-on: ([a-z0-9.-]+|\$\{\{ matrix\.(os|runner) \}\})$' &&
                    ! echo "$line" | grep -Eq 'pikko|self-hosted|kvm|integration|hetzner'; then continue; fi
                fail "$name: a runs-on that is neither a GitHub runner nor a guarded form: $line" ;;
            name:* | "- name:"*) ;; # a step's name
            *pikko-box* | *self-hosted* | *'"kvm"'* | *'"integration"'* | *'"hetzner"'* | *'"remote"'*)
                # The only other mention allowed: a step's test of where it runs.
                if echo "$line" | sed "s/runner\.environment == 'self-hosted'//g" | grep -Eq 'pikko-box|self-hosted|"kvm"|"integration"|"hetzner"|"remote"'; then
                    fail "$name: an own runner named outside a guarded runs-on: $line"
                fi ;;
        esac
    done < "$work/code"
    # Matrix rows name GitHub runners only (the guard picks the own runner itself).
    if grep -Eq '^ +(runner|os): .*(pikko|self-hosted|integration|hetzner)' "$f"; then fail "$name: a matrix row names an own runner"; fi
    # A job that may run on an own runner: no sudo, actions/cache, toolchain
    # or rust-cache step unless that step runs on GitHub's runners only.
    awk -v name="$name" '
        function check() {
            if (own && step != "" && (step ~ /(^|[ ;&|(])sudo / || step ~ /uses: (actions\/cache|actions\/setup-node|dtolnay\/rust-toolchain|Swatinem\/rust-cache)@/) && step !~ /if: [^\n]*runner\.environment == .github-hosted./) {
                print name ": job " job " may run on an own runner, and a step needs sudo, a toolchain or actions/cache there:\n" step; bad = 1
            }
            step = ""
        }
        /^  [a-z][a-z0-9-]*:[ \t]*$/ { check(); job = $1; own = 0; insteps = 0; next }
        /^    runs-on: .*self-hosted/ { own = 1 }
        /^    steps:/ { insteps = 1; next }
        /^    [a-z]/ { check(); insteps = 0 }
        insteps && /^      - / { check() }
        insteps && !/^[ \t]*#/ { step = step $0 "\n" }
        END { check(); exit bad }
    ' "$f" || fail "$name: sudo or actions/cache on an own runner (above)"
done
# The guards as GitHub evaluates them: every pull request (a fork's and this
# repository's, ADR-0064) and the schedule get GitHub's runners; pushes to
# main, release/** and integration-* get hetzner (the unit jobs); release/**
# and integration-* pushes get integration (the full-run jobs).
eval_box() { # event repo-of-head ref
    if [ "$1" = push ] && case "$3" in refs/heads/main | refs/heads/release/* | refs/heads/integration-*) true ;; *) false ;; esac; then echo box; else echo github; fi
}
eval_int() { # event ref
    if [ "$1" = push ] && case "$2" in refs/heads/release/* | refs/heads/integration-*) true ;; *) false ;; esac; then echo integration; else echo github; fi
}
[ "$(eval_box pull_request someone/plutos-os refs/pull/1/merge)" = github ] || fail "a fork's pull request reaches pikko-box"
[ "$(eval_int pull_request refs/pull/1/merge)" = github ] || fail "a pull request reaches integration"
[ "$(eval_box pull_request "" refs/pull/1/merge)" = github ] || fail "a pull request from a deleted fork reaches pikko-box"
[ "$(eval_box schedule "" refs/heads/main)" = github ] || fail "the schedule reaches pikko-box"
[ "$(eval_int schedule refs/heads/main)" = github ] || fail "the schedule reaches integration"
[ "$(eval_box push "" refs/heads/feature)" = github ] || fail "another branch reaches pikko-box"
[ "$(eval_int push refs/heads/main)" = github ] || fail "main reaches integration"
[ "$(eval_box pull_request plutos-operating-system/plutos-os refs/pull/1/merge)" = github ] || fail "this repository's pull request reaches pikko-box (ADR-0064: GitHub's runners)"
[ "$(eval_box push "" refs/heads/main)" = box ] || fail "main does not reach pikko-box"
[ "$(eval_int push refs/heads/release/0.5)" = integration ] || fail "a release branch does not reach integration"
[ "$(eval_int push refs/heads/integration-0.4.0)" = integration ] || fail "an integration branch does not reach integration"
# Which job runs where, and when.
job_text() { awk -v job="  $1:" '$0 == job { f = 1; next } f && /^  [a-z]/ { exit } f { print }' "$ci"; }
for job in desktop-ui desktop-session os-labwc core-package desktop-package desktop-apps-package desktop-firefox; do
    t=$(job_text "$job")
    echo "$t" | grep -qx "    if: needs.changes.outputs.full == 'true'" || fail "ci.yml: $job is not a full-run job"
done
# The update tests on a real btrfs (ADR-0069) need root: a full-run job,
# never on a pull request, on the hetzner runners.
job_text snapup-btrfs | grep -qx "    if: needs.changes.outputs.full == 'true'" || fail "ci.yml: snapup-btrfs is not a full-run job"
[ "$(own_runs_on "$(job_text snapup-btrfs | sed -n 's/^    runs-on: /runs-on: /p')")" = box ] || fail "ci.yml: snapup-btrfs does not run on the hetzner runners"
job_text snapup-btrfs | grep -q 'os/docker/os-run.sh --privileged os/docker/snapup-tests/run.sh' || fail "ci.yml: snapup-btrfs does not run os/docker/snapup-tests"
# macOS is paused while Mac work is (ADR-0069): test-macos and desktop-logic's
# macos-15 leg keep their full-run guard behind "false && ".
job_text test-macos | grep -qx "    if: false && needs.changes.outputs.full == 'true'" || fail "ci.yml: test-macos is not the paused full-run job (ADR-0069)"
if echo "$cj" | grep -qx '      - test-macos'; then fail "testing-channel waits for the paused test-macos, so it would never publish"; fi
for job in desktop-ui desktop-session os-labwc core-package desktop-package desktop-apps-package desktop-firefox; do
    line=$(job_text "$job" | sed -n 's/^    runs-on: /runs-on: /p')
    [ "$(own_runs_on "$line")" = integration ] || fail "ci.yml: $job does not run on the integration runner"
done
# The Linux x64 unit jobs (what gates a merge) run on the hetzner runners for
# pushes to main, release/** and integration-* (ADR-0046), and on GitHub's
# for every pull request (ADR-0064); packaging-scripts needs sudo, so it
# stays on GitHub's runner.
for job in changes no-attribution test test-hooks core-clippy notices desktop-logic desktop-lint core-office core-appsrc pap os-snapup desktop-backends; do
    line=$(job_text "$job" | sed -n 's/^    runs-on: /runs-on: /p')
    [ "$(own_runs_on "$line")" = box ] || fail "ci.yml: the unit job $job does not run on the hetzner runners"
done
job_text packaging-scripts | grep -qx '    runs-on: ubuntu-24.04' || fail "ci.yml: packaging-scripts (it needs sudo) left GitHub's runner"
# On our runners the unit jobs' commands run in the rig (tools/ci-run.sh), not on the computer.
for job in test test-hooks core-clippy pap os-snapup; do
    if job_text "$job" | grep -E '^      - run: .*cargo ' | grep -qv 'tools/ci-run.sh cargo '; then fail "ci.yml: $job runs cargo outside tools/ci-run.sh"; fi
done
# full-report holds an issues token: GitHub's runner only.
job_text full-report | grep -qx '    runs-on: ubuntu-24.04' || fail "ci.yml: full-report runs on a shared computer"
# Every job on our runners starts from an empty workspace, with the pinned image.
awk '/^  [a-z][a-z0-9-]*:[ \t]*$/ { if (own && !wiped) { print job; bad = 1 } job = $1; own = 0; wiped = 0 }
     /^    runs-on: .*self-hosted/ { own = 1 }
     /find \/w -mindepth 1 -delete/ { wiped = 1 }
     END { if (own && !wiped) { print job; bad = 1 } exit bad }' "$ci" || fail "ci.yml: a self-hosted job keeps the last job's workspace (above)"
if grep -v '^[[:space:]]*#' "$ci" "$root/.github/workflows/remote-test.yml" "$root/tools/box-ci-cache.sh" | grep -E 'ubuntu:26\.04' | grep -qv 'ubuntu:26\.04@sha256:'; then
    fail "a step on our runners uses ubuntu:26.04 without its digest"
fi
# Only full-run jobs reach integration.
awk '/^  [a-z][a-z0-9-]*:[ \t]*$/ { job = $1 } /^    if: / { cond[job] = $0 } /^    runs-on: .*"integration"/ { if (cond[job] !~ /needs\.changes\.outputs\.full == .true./) { print job; bad = 1 } } END { exit bad }' "$ci" \
    || fail "ci.yml: a job reaches integration outside a full run"
# The unit jobs gate a merge: they run on every pull request with code changes.
for job in test packaging-scripts notices desktop-lint core-office core-appsrc pap os-snapup desktop-backends; do
    job_text "$job" | grep -q "^    if: needs.changes.outputs.code == 'true'" || fail "ci.yml: $job is not a unit job"
done
# desktop-logic is a matrix job: skipped by a job-level if, it reports one
# check named just desktop-logic, and the required check
# "desktop-logic (ubuntu-24.04)" never appears, so a docs-only pull request
# can't merge. So it has no job-level if, and every step asks for code.
if job_text desktop-logic | grep -q '^    if: '; then fail "ci.yml: desktop-logic has a job-level if (skipped, it loses its required check name)"; fi
job_text desktop-logic | awk '
    function check() { if (step != "" && step !~ /if: (always\(\) && )?needs\.changes\.outputs\.code == .true./) { print step; bad = 1 } step = "" }
    /^    steps:/ { s = 1; next }
    s && /^      - / { check() }
    s && !/^[ \t]*#/ { step = step $0 "\n" }
    END { check(); exit bad }' || fail "ci.yml: a desktop-logic step (above) runs without code changes"
# The PAP conformance app runs in the full run: os-labwc's three shards
# together run every cc-test and every SP1 session test once,
# t_pap_conformance.sh among them.
job_text os-labwc | grep -qx '        shard: \[1, 2, 3\]' || fail "ci.yml: os-labwc is not split into shards 1, 2 and 3"
job_text os-labwc | grep -qx "      - run: PIKKO_DOCKER_MEMORY=8g RIG_OUT=/src/test-artifacts/rig desktop/docker/rig-run.sh desktop/docker/cc-tests/run.sh --shard \${{ matrix.shard }}/3" \
    || fail "ci.yml: os-labwc no longer runs every cc-test (pap_conformance among them)"
cc="$root/desktop/docker/cc-tests"
want=$( { for f in "$cc"/t_*.sh; do n=${f##*/t_}; n=${n%.sh}; [ "$n" = sp1_on_pikko_labwc ] || echo "cc $n"; done
          for f in "$root"/desktop/docker/session-tests/t_*.sh; do n=${f##*/t_}; echo "session ${n%.sh}"; done; } | sort)
got=$(for k in 1 2 3; do python3 "$cc/shard.py" "$k" 3 || echo "shard.py failed"; done | sort)
[ "$got" = "$want" ] || fail "the three shards of shard.py do not run every test exactly once"
python3 "$cc/shard.py" --check || fail "desktop/docker/cc-tests/times.txt does not match the tests (above)"
[ -f "$root/desktop/docker/cc-tests/t_pap_conformance.sh" ] || fail "the PAP conformance cc-test is gone"
grep -q "^    branches: \[main, 'release/\*\*', 'integration-\*'\]$" "$ci" || fail "ci.yml does not run on pushes to main, release/** and integration-*"
if grep -E "^    - cron: " "$ci" | grep -vq "'17 6 \* \* 1'"; then fail "ci.yml has a schedule other than Monday's labwc-upstream"; fi
job_text full-report | grep -q 'tools/ci-full-run.py report' || fail "full-report does not report"
job_text full-report | grep -q '^      issues: write$' || fail "full-report cannot write issues"
# What ci-plan.sh decides.
plan() { env -i PATH="$PATH" GITHUB_EVENT_NAME="$1" GITHUB_REF="$2" sh "$root/tools/ci-plan.sh" | tr '\n' ' '; }
[ "$(plan push refs/heads/main)" = "code=true full=false " ] || fail "ci-plan: main is not unit-only: $(plan push refs/heads/main)"
[ "$(plan push refs/heads/release/0.5)" = "code=true full=true " ] || fail "ci-plan: a release branch is not a full run"
[ "$(plan push refs/heads/integration-0.4.0)" = "code=true full=true " ] || fail "ci-plan: an integration branch is not a full run"
[ "$(plan pull_request refs/pull/1/merge)" = "code=true full=false " ] || fail "ci-plan: a pull request is not unit-only"
[ "$(plan schedule refs/heads/main)" = "code=false full=false " ] || fail "ci-plan: the schedule runs tests"
# release.yml publishes only a commit with a green full run.
# shellcheck disable=SC2016 # literal workflow text
grep -q 'python3 tools/ci-full-run.py green "$GITHUB_SHA"' "$wf" || fail "release.yml does not require a green full run"
# remote-test.yml (dispatch-only, by writers) sends remote and its old names
# hetzner and pikko-box to [self-hosted, remote]; anything else must be one of
# GitHub's runners.
rt="$root/.github/workflows/remote-test.yml"
grep -q "contains(fromJSON('\[\"ubuntu-24.04\", \"ubuntu-24.04-arm\", \"remote\", \"pikko-box\", \"hetzner\"\]'), inputs.runner)" "$rt" || fail "remote-test.yml does not limit its runners"
grep -qF "runs-on: \${{ (inputs.runner == 'remote' || inputs.runner == 'pikko-box' || inputs.runner == 'hetzner') && fromJSON('[\"self-hosted\", \"remote\"]') || inputs.runner }}" "$rt" || fail "remote-test.yml does not send its runners to remote"
# No other workflow asks for the remote label: pull requests and full runs never wait behind remote tests' slots.
for f in "$root"/.github/workflows/*.yml; do
    [ "$(basename "$f")" = remote-test.yml ] && continue
    if grep -v '^[[:space:]]*#' "$f" | grep -Eq '"remote"|\[[^]]*\bremote\b[^]]*\]'; then fail "$(basename "$f") asks for the remote label"; fi
done
# remote-test.yml also starts from an empty workspace, wiped with the pinned image.
grep -qF 'ubuntu:26.04@sha256:d66b366dac61b575bee2aef07e9c26e8070096fbe84a3d4d3eb0da069b5d76db find /w -mindepth 1 -delete' "$rt" || fail "remote-test.yml keeps the last job's workspace"
w=$(grep -n 'find /w -mindepth 1 -delete' "$rt" | head -n 1 | cut -d: -f1)
c=$(grep -n 'uses: actions/checkout@' "$rt" | head -n 1 | cut -d: -f1)
[ "$w" -lt "$c" ] || fail "remote-test.yml wipes its workspace after checkout"
# The release gate judges the test jobs only (a branch github-pages refuses still counts).
grep -q '^NOT_TESTS = ("testing-channel", "full-report", "labwc-upstream")$' "$root/tools/ci-full-run.py" || fail "ci-full-run.py judges testing-channel or full-report"
# sign-addons.yml signs only a commit with a green full run.
# shellcheck disable=SC2016 # literal workflow text
grep -q 'python3 tools/ci-full-run.py green "$GITHUB_SHA"' "$root/.github/workflows/sign-addons.yml" || fail "sign-addons.yml does not require a green full run"
# Every action from outside this repository is named by a full commit, with its version in
# a comment after it (Dependabot moves both together). Local ones (./...) are exempt.
for f in "$root"/.github/workflows/*.yml "$root"/.github/actions/*/action.yml; do
    bad=$(grep -nE '^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]' "$f" | grep -vE 'uses:[[:space:]]+\./' |
        grep -vE 'uses:[[:space:]]+[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40} # v?[0-9]+(\.[0-9]+)*[[:space:]]*$' || true)
    [ -z "$bad" ] || fail "$(basename "$f"): an outside action is not named by a full commit and its version: $bad"
done
echo "WORKFLOW TEST OK"
