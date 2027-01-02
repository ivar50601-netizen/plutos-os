#!/usr/bin/env bash
# SP1's shell-core suite and its memory budget on pikko-labwc.
#   - SP1's session-tests/run.sh (all tests, or a shard's: CC_SESSION_TESTS) runs with RIG_LABWC set to the
#     pikko build and RIG_TRUSTED=1, the trusted-socket layout that ships (the
#     tests find the real socket with rig_real_display). It must end with
#     ALL SESSION TESTS PASSED.
#   - The memory check: t_memory (one of those tests) measured the release
#     shell on pikko-labwc and wrote $RIG_OUT/memory.json; the compositor's
#     PSS is at most 40960 kB (49152 kB on arm64, where it measured about
#     41.6 MB since pikko-labwc links its own patched wlroots statically;
#     ~46 MB with the conversation home), and `pikko-mem --gate shell+compositor=…` passed
#     (t_memory's gate is 420 MB, ruling P3; the 300 MB target is measured on
#     real hardware at the M1 founder VM run).
# Needs the prebuilt UI (desktop/docker/ui-run.sh npm run build).
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
[ "${RIG_TRUSTED:-}" = 1 ] || { echo "RIG_TRUSTED=1 is required: SP1's tests run on the trusted-socket layout" >&2; exit 1; }
[ -x "$RIG_LABWC" ] || { echo "RIG_LABWC is not built: $RIG_LABWC (os/pikko-labwc/build-run.sh --test-hooks)" >&2; exit 1; }

OUT="$(mktemp -d /tmp/cc-sp1.XXXXXX)"
trap 'rm -rf "$OUT"' EXIT

# Streamed as it goes (and kept in suite.out): a run that is cut off still shows how far it got.
set +o pipefail
read -ra slice <<<"${CC_SESSION_TESTS:-}"
RIG_OUT="$OUT" bash desktop/docker/session-tests/run.sh ${slice[@]+"${slice[@]}"} 2>&1 | tee "$OUT/suite.out"
rc="${PIPESTATUS[0]}"
set -o pipefail
rig_assert_eq "$rc" 0 "SP1's session tests exit 0 on pikko-labwc"
rig_assert_eq "$(grep -c '^ALL SESSION TESTS PASSED$' "$OUT/suite.out")" 1 "SP1's runner says ALL SESSION TESTS PASSED"
if [ "${#slice[@]}" -gt 0 ] && ! printf '%s\n' "${slice[@]}" | grep -qx memory; then
  echo "t_memory and the compositor check run in another shard"
  exit 0
fi
rig_assert_eq "$(grep -Ec '^PASS memory \([0-9]+ s\)$' "$OUT/suite.out")" 1 "t_memory ran and passed (not skipped)"

# Keep what CI uploads.
mkdir -p "${RIG_OUT:-/tmp/rig-out}"
cp "$OUT"/memory.* "${RIG_OUT:-/tmp/rig-out}/" 2>/dev/null || true

compositor_kb="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["groups_kb"]["compositor"])' "$OUT/memory.json")"
# arm64 measured 40643 kB before pikko-labwc linked wlroots 0.19.2 with the
# wlr_buffer_finish fix statically (+~0.9 MB): 41405-41569 kB after. The
# conversation home (always mapped, full screen) holds one more full-screen
# buffer in the compositor: about +5 MB, 44760-46700 kB measured. amd64 is ~35 MB.
case "$(uname -m)" in
  aarch64|arm64) limit_kb=49152 ;;
  *) limit_kb=40960 ;;
esac
echo "compositor PSS: $compositor_kb kB (limit $limit_kb)"
[ "$compositor_kb" -gt 0 ] || rig_assert_eq "$compositor_kb" ">0" "pikko-labwc was measured"
[ "$compositor_kb" -le "$limit_kb" ] || rig_assert_eq "$compositor_kb" "<=$limit_kb" "compositor PSS is at most $limit_kb kB"
rig_assert_eq "ok" "ok" "compositor PSS at most $limit_kb kB"
