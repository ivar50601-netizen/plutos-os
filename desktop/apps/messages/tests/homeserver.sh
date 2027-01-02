#!/usr/bin/env bash
# The Messages backend's tests against a real Matrix server on this computer.
#   desktop/apps/messages/tests/homeserver.sh
# Conduit (Apache-2.0), pinned by digest, runs in a container on a Docker
# network of its own that has no way out (--internal), with federation and
# update checks off. The tests are built first, with the network, in the rig
# image (desktop/docker/rig-run.sh), then run in the rig on that network
# alone, offline, with PLUTOS_TEST_HOMESERVER naming the server. No outside
# server is ever used. Everything started here is removed on exit.
set -euo pipefail
cd "$(dirname "$0")/../../../.."

CONDUIT="matrixconduit/matrix-conduit:v0.10.18@sha256:6b97d131d9509e494912cf407d62e5ecda299aa1871c62ec55eaa76ba5392e4e"
NET="plutos-messages-test-$$"
HS="plutos-messages-hs-$$"
TEST=(cargo test --manifest-path desktop/Cargo.toml --locked -p pikko-messages --test homeserver)

cleanup() {
  docker rm -f "$HS" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
}
trap cleanup EXIT

desktop/docker/rig-run.sh "${TEST[@]}" --no-run

docker network create --internal "$NET" >/dev/null
docker run -d --name "$HS" --network "$NET" --network-alias homeserver \
  -e CONDUIT_CONFIG= \
  -e CONDUIT_SERVER_NAME=homeserver \
  -e CONDUIT_ADDRESS=0.0.0.0 \
  -e CONDUIT_PORT=6167 \
  -e CONDUIT_DATABASE_BACKEND=rocksdb \
  -e CONDUIT_DATABASE_PATH=/var/lib/matrix-conduit/ \
  -e CONDUIT_ALLOW_REGISTRATION=true \
  -e CONDUIT_ALLOW_FEDERATION=false \
  -e CONDUIT_ALLOW_CHECK_FOR_UPDATES=false \
  -e 'CONDUIT_TRUSTED_SERVERS=[]' \
  "$CONDUIT" >/dev/null

# Up when it answers the versions call, asked from inside its own network.
# shellcheck disable=SC2016 # expanded by the container's bash
if ! RIG_NETWORK="$NET" desktop/docker/rig-run.sh bash -c 'for _ in $(seq 1 60); do
    python3 -I -c "import urllib.request; urllib.request.urlopen(\"http://homeserver:6167/_matrix/client/versions\", timeout=2)" 2>/dev/null && exit 0
    sleep 1
  done
  exit 1'; then
  echo "homeserver.sh: the test server didn't start" >&2
  docker logs "$HS" 2>&1 | tail -n 40 >&2
  exit 1
fi

RIG_NETWORK="$NET" desktop/docker/rig-run.sh env \
  PLUTOS_TEST_HOMESERVER=http://homeserver:6167 CARGO_NET_OFFLINE=true \
  "${TEST[@]}" -- --include-ignored --test-threads=1 || {
  docker logs "$HS" 2>&1 | tail -n 40 >&2
  exit 1
}
