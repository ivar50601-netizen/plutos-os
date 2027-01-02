#!/usr/bin/env bash
# Tests rig-prune.sh with a fake docker and real git worktrees; no Docker needed.
#   bash desktop/docker/rig-prune.test.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd -P)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*"; exit 1; }
hash_path() {
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s' "$1" | sha256sum | cut -c1-10
  else
    printf '%s' "$1" | shasum -a 256 | cut -c1-10
  fi
}

# A repository (with the script under test, as in the real tree) and one worktree.
real="$(cd "$work" && pwd -P)"
repo="$real/repo"
mkdir -p "$repo/desktop/docker"
cp "$here/rig-prune.sh" "$here/rig-run.sh" "$here/rig.Dockerfile" "$repo/desktop/docker/"
git -C "$repo" init -q
git -C "$repo" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m init
git -C "$repo" worktree add -q --detach "$real/live-wt"
ln -s "$repo" "$work/link"

h_repo="$(hash_path "$repo")"
h_wt="$(hash_path "$real/live-wt")"
h_dead=0123456789

# A fake docker: volume ls prints $FAKE_VOLUMES, volume rm logs to $FAKE_LOG.
mkdir "$work/bin"
cat >"$work/bin/docker" <<'D'
#!/bin/sh
case "$1 $2" in
  "volume ls") [ -z "${FAKE_DOCKER_DOWN:-}" ] || exit 1; cat "$FAKE_VOLUMES" ;;
  "volume rm") echo "$3" >>"$FAKE_LOG" ;;
  "image inspect") { sha256sum "$FAKE_DOCKERFILE" 2>/dev/null || shasum -a 256 "$FAKE_DOCKERFILE"; } | cut -d' ' -f1 ;;
  "run "*) echo "$*" >"$FAKE_RUN_LOG" ;;
  "system df") printf 'Local Volumes space usage:\n\nVOLUME NAME LINKS SIZE\npikko-rig-%s-desktop-target 0 2GB\n' "$FAKE_DEAD" ;;
esac
D
chmod +x "$work/bin/docker"
export FAKE_DOCKERFILE="$repo/desktop/docker/rig.Dockerfile" FAKE_RUN_LOG="$work/run.log"
export FAKE_VOLUMES="$work/volumes" FAKE_LOG="$work/rm.log" FAKE_DEAD="$h_dead"
cat >"$FAKE_VOLUMES" <<V
pikko-rig-cargo-registry
pikko-rig-$h_repo-desktop-target
pikko-rig-$h_wt-core-target
pikko-rig-$h_dead-desktop-target
pikko-rig-$h_dead-os-target
pikko-rig-sp3-$h_dead-core-target
pikko-rig-$h_dead-notes
V
run() { PATH="$work/bin:$PATH" "$@"; }
: >"$FAKE_LOG"
dead_list="pikko-rig-$h_dead-desktop-target
pikko-rig-$h_dead-os-target"

# rig-run.sh, started through a symlink, names its volumes after the real
# path (the one git worktree list gives), so prune can tell they are live.
run bash "$work/link/desktop/docker/rig-run.sh" true || fail "rig-run.sh through a symlink failed"
grep -q -- "-v pikko-rig-$h_repo-desktop-target:/src/desktop/target" "$FAKE_RUN_LOG" ||
  fail "rig-run.sh through a symlink named its volumes after the link, not the real path: $(cat "$FAKE_RUN_LOG")"

# Run through a symlink: the live checkout's volumes are still the live ones.
out="$(run bash "$work/link/desktop/docker/rig-prune.sh" --dry-run)" || fail "dry-run exited non-zero"
[ "$(grep -c '^  pikko-rig-' <<<"$out")" = 2 ] || fail "dry-run via a symlink did not list exactly the 2 dead volumes: $out"
grep -q "$h_dead-desktop-target  2GB" <<<"$out" || fail "no size shown: $out"
for keep in cargo-registry "$h_repo" "$h_wt" "sp3-" "notes"; do
  ! grep -q "^  .*$keep" <<<"$out" || fail "$keep was offered: $out"
done
[ ! -s "$FAKE_LOG" ] || fail "dry-run removed something"

# n, empty input and no input remove nothing.
for answer in n "" yes; do
  printf '%s\n' "$answer" | run bash "$repo/desktop/docker/rig-prune.sh" >/dev/null || fail "answer '$answer' exited non-zero"
  [ ! -s "$FAKE_LOG" ] || fail "answer '$answer' removed something"
done
run bash "$repo/desktop/docker/rig-prune.sh" </dev/null >/dev/null || fail "no input exited non-zero"
[ ! -s "$FAKE_LOG" ] || fail "no input removed something"

# y removes exactly the dead two.
echo y | run bash "$repo/desktop/docker/rig-prune.sh" >/dev/null || fail "y exited non-zero"
[ "$(sort "$FAKE_LOG")" = "$(sort <<<"$dead_list")" ] || fail "y removed the wrong volumes: $(cat "$FAKE_LOG")"

# git cannot list worktrees (not a repository): stop, remove nothing.
: >"$FAKE_LOG"
plain="$real/plain"
mkdir -p "$plain/desktop/docker"
cp "$here/rig-prune.sh" "$plain/desktop/docker/"
if echo y | GIT_CEILING_DIRECTORIES="$real" run bash "$plain/desktop/docker/rig-prune.sh" >"$work/git.out" 2>&1; then
  fail "a git failure exited 0: $(cat "$work/git.out")"
fi
grep -q 'git worktree list failed' "$work/git.out" || fail "a git failure is not named: $(cat "$work/git.out")"
[ ! -s "$FAKE_LOG" ] || fail "a git failure removed something"

# docker does not answer: stop, remove nothing.
if echo y | FAKE_DOCKER_DOWN=1 run bash "$repo/desktop/docker/rig-prune.sh" >"$work/dk.out" 2>&1; then
  fail "a docker failure exited 0: $(cat "$work/dk.out")"
fi
[ ! -s "$FAKE_LOG" ] || fail "a docker failure removed something"

echo "rig-prune.test.sh OK"
