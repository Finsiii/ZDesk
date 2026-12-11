#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --locked -p zdesk-host-linux -p zdesk-client
    cargo build --locked -p zdesk-client --target x86_64-pc-windows-gnu
fi
source scripts/lib/isolated-x11.sh
fixture_start
export WINEPREFIX="$fixture/wine"
export WINEDLLOVERRIDES="mscoree,mshtml="
export WINEDEBUG=-all
wine_cleanup() {
    wineserver -k >/dev/null 2>&1 || true
    fixture_cleanup
}
trap wine_cleanup EXIT

target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
fixture_serve 127.0.0.1
win_identity="$(printf 'Z:%s' "$fixture/client.key" | tr / '\\')"
win_host="$(printf 'Z:%s' "$fixture/host.cert" | tr / '\\')"
win_video="$(printf 'Z:%s' "$fixture/windows.h264" | tr / '\\')"
timeout 45 wine target/x86_64-pc-windows-gnu/debug/zdesk-client.exe test --address "$fixture_address" \
    --identity "$win_identity" --host-cert "$win_host" --frames 60 --h264 "$win_video" --exercise-input
grep -qx a "$fixture/received"
gst-launch-1.0 -q filesrc location="$fixture/windows.h264" ! h264parse ! avdec_h264 ! fakesink
printf 'Windows x64 Rust client connected, streamed, and controlled Xvfb through Wine\n'
