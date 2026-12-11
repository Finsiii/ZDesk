#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export ZDESK_TEST_ITERATIONS="${ZDESK_TEST_ITERATIONS:-10}"
export ZDESK_TEST_FRAMES="${ZDESK_TEST_FRAMES:-180}"
if [[ -n "${ZDESK_TEST_SECONDS:-}" ]]; then
    printf 'profile=%s workload=%s seconds_after_first_frame=%s\n' \
        "${ZDESK_TEST_PROFILE:-fixed}" "${ZDESK_TEST_WORKLOAD:-static}" "$ZDESK_TEST_SECONDS"
fi
export ZDESK_MEASURE_HOST=1
results="$(mktemp)"
trap 'rm -f -- "$results"' EXIT
scripts/test-linux-lan.sh | tee "$results"
python - "$results" <<'PY'
import math
import re
import sys

with open(sys.argv[1], encoding="utf-8") as report:
    runs = [line for line in report if line.startswith("size=")]
for metric in ("connect_ms", "first_frame_ms", "elapsed_ms"):
    samples = sorted(int(re.search(rf"\b{metric}=(\d+)", run).group(1)) for run in runs)
    if samples:
        def percentile(p):
            return samples[math.ceil(len(samples) * p) - 1]
        print(f"{metric} n={len(samples)} p50={percentile(.5)} p95={percentile(.95)} max={samples[-1]}")
PY
