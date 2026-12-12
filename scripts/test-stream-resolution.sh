#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1 ZDESK_TEST_WIDTH=3840 ZDESK_TEST_HEIGHT=2160
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --locked -p zdesk-host-linux -p zdesk-client -j 2
fi
source scripts/lib/isolated-x11.sh
fixture_start
target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
target/debug/zdesk-host serve --bind 127.0.0.1:0 --identity "$fixture/host.key" \
    --controller "$fixture/client.cert" --x11-display "$DISPLAY" --width 1280 --height 720 \
    --fps 60 --encoder "${ZDESK_TEST_ENCODER:-software}" --bitrate 12000 >"$fixture/host.log" 2>&1 &
fixture_host=$!

for _ in {1..60}; do
    address="$(sed -nE 's/.*address=(127\.0\.0\.1:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    if [[ -n "$address" ]]; then break; fi
    kill -0 "$fixture_host"
    sleep .1
done
for height in 0 540 2160; do
    case "$height" in
        0) expected=1280x720 fps=60 ;;
        540) expected=960x540 fps=60 ;;
        2160) expected=3840x2160 fps=30 ;;
    esac
    if ! target/debug/zdesk-client test --address "${address:?Host not ready}" --host-cert "$fixture/host.cert" \
        --identity "$fixture/client.key" --stream-height "$height" --frames 30 \
        --h264 "$fixture/output.h264" >"$fixture/client.log" 2>&1; then
        cat "$fixture/client.log" "$fixture/host.log"
        exit 1
    fi
    grep -E "^size=$expected fps=$fps " "$fixture/client.log"
    test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height \
        -of csv=p=0:s=x "$fixture/output.h264")" = "$expected"
    gst-launch-1.0 -q filesrc location="$fixture/output.h264" ! h264parse ! avdec_h264 ! fakesink
done
printf 'Host default, 540p and 4K each negotiated and decoded at the expected resolution.\n'
