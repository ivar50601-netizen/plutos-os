#!/usr/bin/env bash
# The PAP bench's own stage 3 and 6 benches on CI (Tasks 27 and 37):
# run_bench.sh --stage 6 --tasks none, so only stage3.sh and stage6.sh run,
# quick, with the scripted model; then every stage 3 and 6 row is measured.
#   stage3_and_stage6_benches_measure
# The numbers are the benchmark's finding, not this test's: the lines and the
# report are printed for the log.
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
BENCH=desktop/docker/rig/bench
TMP="$(mktemp -d /tmp/cc-pap-bench-stages.XXXXXX)"
OUT="$TMP/out"
trap 'rm -rf "$TMP"' EXIT

# ---- stage3_and_stage6_benches_measure
PAP_BENCH_QUICK=1 "$BENCH/run_bench.sh" --stage 6 --tasks none --model script \
  --out "$OUT" >"$TMP/report.md" 2>"$TMP/err" || { tail -n 40 "$TMP/err" >&2; exit 1; }
echo "--- stage 3 and 6 lines"
cat "$OUT/stage3.jsonl" "$OUT/stage6.jsonl" | cut -c -300
echo "--- report"
python3 "$BENCH/report.py" "$OUT" --stage 3,6 | tee "$TMP/rows.md"
rig_assert_eq "$(jq -c 'select(.bench == "error")' "$OUT/stage3.jsonl" "$OUT/stage6.jsonl" | wc -l | tr -d ' ')" 0 \
  "no stage 3 or 6 measurement failed"
for kind in snapshot invoke flood; do
  n="$(jq -c --arg k "$kind" 'select(.bench == $k)' "$OUT/stage3.jsonl" | wc -l | tr -d ' ')"
  [ "$n" -ge 1 ] || { echo "stage3.jsonl has no $kind line" >&2; exit 1; }
done
rig_assert_eq "$(jq -c 'select(.bench == "invoke" and .status != "done")' "$OUT/stage3.jsonl" | wc -l | tr -d ' ')" 0 \
  "every press was answered done"
rig_assert_eq "$(jq -r 'select(.bench == "flood") | .ring' "$OUT/stage3.jsonl" | sort -u)" 262144 \
  "the ring is the size the provider was given"
rig_assert_eq "$(jq -r 'select(.bench == "canvas") | .case' "$OUT/stage6.jsonl" | paste -sd, -)" \
  still,anim-50,anim-100,idle-100 "the four canvas cases ran"
# The cap: a moving canvas asked back to back is pictured at most canvas_fps
# (5) times a second, with a little room for the first ask's timing.
jq -e 'select(.bench == "canvas" and .case == "anim-100") | .pictures / .secs <= 6 and .pictures >= 1' \
  "$OUT/stage6.jsonl" >/dev/null || { echo "the moving canvas went past its cap, or was never pictured" >&2; exit 1; }
# Every copy of the moving canvas found changed tiles; the still one found none.
jq -e 'select(.bench == "canvas" and .case == "anim-100") | (.tiles | length) >= 1 and (.tiles | min) >= 1' \
  "$OUT/stage6.jsonl" >/dev/null || { echo "a copy of the moving canvas found nothing changed" >&2; exit 1; }
jq -e 'select(.bench == "canvas" and .case == "still") | (.tiles | max // 0) == 0' \
  "$OUT/stage6.jsonl" >/dev/null || { echo "the still canvas had changed tiles" >&2; exit 1; }
for label in "Snapshot time" "Ring overflow and resync" "Invoke round trip" "Damage-tile capture"; do
  grep -F "| $label |" "$TMP/rows.md" | grep -vqE '\| (no data|placeholder[^|]*) \|$' \
    || { echo "the $label row was not measured" >&2; exit 1; }
done
echo "ok: stage3_and_stage6_benches_measure"

echo "pap_bench_stages OK"
