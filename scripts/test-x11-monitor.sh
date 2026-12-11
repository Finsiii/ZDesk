#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
source scripts/lib/isolated-x11.sh
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --locked -j 2 -p zdesk-host-linux
fi
fixture_start
ZDESK_ISOLATED_MONITOR_DISPLAY="$DISPLAY" cargo test --locked -j 2 -p zdesk-host-linux \
    isolated_x11_monitor_capture_and_input -- --ignored
