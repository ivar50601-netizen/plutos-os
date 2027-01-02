#!/usr/bin/env bash
# Puts the small models of models.json, and llama.cpp's server as pinned in
# ../../offline/model.lock, into DIR, each checked against its SHA-256.
#
#   fetch.sh [--cache CACHE] [--min-free-gb 60] DIR all|ID[,ID...]
#
# DIR must be inside the repository, so the rig sees it (the default for the
# bench is desktop/docker/rig/bench/models/cache, which git ignores).
# With --cache, files are downloaded once into CACHE (a folder on this
# computer, outside the repository) and linked into DIR (copied when CACHE is
# on another disk), so a later run downloads nothing. Without it they go
# straight into DIR.
#
# Before each download it checks the disk keeps at least --min-free-gb
# gigabytes free afterwards (default 60), and stops if not. A download whose
# sum is wrong is deleted, and the script fails. Nothing is downloaded but
# the files named here, from their makers: no account, no key.
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
cache="" min_free=60
while [ "$#" -gt 0 ]; do
  case "$1" in
    --cache) cache="${2:-}"; shift 2 ;;
    --min-free-gb) min_free="${2:-}"; shift 2 ;;
    -*) echo "fetch: unknown option $1" >&2; exit 2 ;;
    *) break ;;
  esac
done
[ "$#" -eq 2 ] || { echo "usage: $0 [--cache CACHE] [--min-free-gb 60] DIR all|ID[,ID...]" >&2; exit 2; }
[[ "$min_free" =~ ^[0-9]+$ ]] || { echo "fetch: --min-free-gb takes a number" >&2; exit 2; }
DIR="$1" WANT="$2"
mkdir -p "$DIR"
[ -z "$cache" ] || mkdir -p "$cache"
STORE="${cache:-$DIR}"
# shellcheck source=../../offline/model.lock
. "$HERE/../../offline/model.lock"

# The files to fetch, as NAME<TAB>URL<TAB>SHA256<TAB>BYTES lines.
LIST="$(python3 -I - "$HERE/models.json" "$WANT" <<'PY'
import json, sys
models = json.load(open(sys.argv[1]))["models"]
ids = [m["id"] for m in models]
want = ids if sys.argv[2] == "all" else [w for w in sys.argv[2].split(",") if w]
bad = [w for w in want if w not in ids]
if bad or not want:
    sys.exit(f"fetch: no model called {', '.join(bad) or '(none)'} (there are: {', '.join(ids)})")
for m in models:
    if m["id"] in want:
        print(f"{m['file']}\t{m['url']}\t{m['sha256']}\t{m['bytes']}")
PY
)"
LIST="$LIST"$'\n'"$LLAMA_DIR.tar.gz"$'\t'"$LLAMA_URL"$'\t'"$LLAMA_SHA256"$'\t'"100000000"

sum_ok() { [ "$(sha256sum "$1" | cut -d' ' -f1)" = "$2" ]; }
free_gb() { df -P -BG "$1" | awk 'NR == 2 { sub("G", "", $4); print $4 }'; }

fetch() { # FILE URL SHA256 BYTES
  local file="$STORE/$1" url="$2" want="$3" bytes="$4"
  if [ -f "$file" ] && sum_ok "$file" "$want"; then
    echo "fetch: $1 is here already"
    return 0
  fi
  rm -f "$file" "$file.part"
  local free need
  free="$(free_gb "$STORE")"
  need=$((min_free + bytes / 1000000000 + 1))
  if [ "$free" -lt "$need" ]; then
    echo "fetch: $1 would leave under $min_free GB free ($free GB free now); not downloaded" >&2
    exit 1
  fi
  echo "fetch: downloading $1 ($((bytes / 1000000)) MB; $free GB free)"
  curl --proto '=https' --tlsv1.2 -fsSL --retry 5 --retry-all-errors --connect-timeout 30 \
    -o "$file.part" "$url"
  if ! sum_ok "$file.part" "$want"; then
    rm -f "$file.part"
    echo "fetch: $1 does not match its pinned sum; deleted" >&2
    exit 1
  fi
  mv "$file.part" "$file"
}

while IFS=$'\t' read -r name url sha bytes; do
  fetch "$name" "$url" "$sha" "$bytes"
  if [ -n "$cache" ]; then
    rm -f "${DIR:?}/$name"
    ln "$cache/$name" "$DIR/$name" 2>/dev/null || cp "$cache/$name" "$DIR/$name"
  fi
done <<<"$LIST"
rm -rf "${DIR:?}/$LLAMA_DIR"
tar -xzf "$DIR/$LLAMA_DIR.tar.gz" -C "$DIR"
[ -x "$DIR/$LLAMA_DIR/llama-server" ] || { echo "fetch: no llama-server in $LLAMA_DIR" >&2; exit 1; }
echo "fetch: ready in $DIR ($(free_gb "$DIR") GB free)"
