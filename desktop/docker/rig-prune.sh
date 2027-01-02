#!/usr/bin/env bash
# Removes the cargo target volumes of worktrees that no longer exist.
#   desktop/docker/rig-prune.sh [--dry-run]
# rig-run.sh keeps each checkout's Linux build output in volumes named
# <prefix>-<hash>-<desktop|core|os>-target, where <hash> is a short hash of the
# checkout's path. This lists the ones whose hash matches no path in
# `git worktree list` (and not this checkout), with their sizes, and removes
# them only after you type y. --dry-run only lists. The shared cargo registry
# volume (<prefix>-cargo-registry) is never touched.
# RIG_VOLUME_PREFIX (default pikko-rig) picks the prefix, as for rig-run.sh.
# Checkouts are told apart by their real path (symlinks resolved), the same
# path rig-run.sh hashes. A separate clone of this repository (not a worktree)
# is not in the list either: its volumes show up here too, and they are only a
# build cache. A worktree deleted with rm -rf stays in the list (prunable)
# until `git worktree prune`; its volumes are kept until then, which is safe.
set -euo pipefail

dry=0
case "${1:-}" in
  "") ;;
  --dry-run) dry=1 ;;
  -h | --help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  *) echo "usage: desktop/docker/rig-prune.sh [--dry-run]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "usage: desktop/docker/rig-prune.sh [--dry-run]" >&2; exit 2; }

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd -P)"
VOLP="${RIG_VOLUME_PREFIX:-pikko-rig}"

hash_path() {
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s' "$1" | sha256sum | cut -c1-10
  else
    printf '%s' "$1" | shasum -a 256 | cut -c1-10
  fi
}

# The hashes that are in use: this checkout and every worktree git lists. If
# git cannot say, stop: every volume would look unused.
wt="$(git -C "$REPO" worktree list --porcelain)" || {
  echo "rig-prune: git worktree list failed in $REPO; nothing removed" >&2
  exit 1
}
live=" $(hash_path "$REPO") "
while IFS= read -r line; do
  case "$line" in
    "worktree "*) live="$live$(hash_path "${line#worktree }") " ;;
  esac
done <<<"$wt"

# Sizes, from docker's own table (the volume's name, links, size).
sizes="$(docker system df -v 2>/dev/null | awk '/^Local Volumes/ { v = 1; next } v && NF >= 3 { print $1, $NF }' || true)"

vols="$(docker volume ls --quiet --filter "name=$VOLP-")" || {
  echo "rig-prune: docker did not answer; nothing removed" >&2
  exit 1
}
orphans=()
while IFS= read -r name; do
  [ -n "$name" ] || continue
  rest="${name#"$VOLP"-}"
  [ "$rest" != "$name" ] || continue
  [[ "$rest" =~ ^([0-9a-f]{10})-[a-z]+-target$ ]] || continue
  case "$live" in *" ${BASH_REMATCH[1]} "*) continue ;; esac
  orphans+=("$name")
done <<<"$vols"

if [ "${#orphans[@]}" -eq 0 ]; then
  echo "rig-prune: no target volumes of deleted worktrees"
  exit 0
fi

echo "Target volumes of worktrees that no longer exist:"
for name in "${orphans[@]}"; do
  size="$(awk -v n="$name" '$1 == n { print $2 }' <<<"$sizes")"
  printf '  %s  %s\n' "$name" "${size:-?}"
done
if [ "$dry" -eq 1 ]; then
  echo "rig-prune: --dry-run, nothing removed"
  exit 0
fi

printf 'Remove these %s volumes? Type y to remove: ' "${#orphans[@]}"
answer=""
read -r answer || true
if [ "$answer" != y ]; then
  echo "rig-prune: nothing removed"
  exit 0
fi
failed=0
for name in "${orphans[@]}"; do
  docker volume rm "$name" >/dev/null || { echo "rig-prune: could not remove $name" >&2; failed=1; }
done
[ "$failed" -eq 0 ] && echo "rig-prune: removed ${#orphans[@]} volumes"
exit "$failed"
