#!/usr/bin/env bash
set -Eeuo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
desktop="${1:-target/desktop/zdesk-desktop}"
export QT_QPA_PLATFORM=xcb
export QT_LOGGING_RULES='default.info=true'
source scripts/lib/isolated-x11.sh
trap 'printf "Desktop test failed at line %s\n" "$LINENO"; for log in "$fixture"/*.log; do if [[ -f "$log" ]]; then tail -40 "$log"; fi; done' ERR
fixture_start
host_display="$DISPLAY"
host_authority="$XAUTHORITY"
target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
fixture_serve 127.0.0.1
client_display="${ZDESK_DESKTOP_TEST_DISPLAY:-:133}"
client_authority="$fixture/client-xauth"
fixture_require_free_display "$client_display"
client_pid=
client_server=
desktop_cleanup() {
    for pid in "$client_pid" "$client_server"; do
        if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    done
    fixture_cleanup
}
trap desktop_cleanup EXIT
touch "$client_authority"
xauth -f "$client_authority" add "$client_display" MIT-MAGIC-COOKIE-1 "$(mcookie)"
Xvfb "$client_display" -screen 0 1024x768x24 -nolisten tcp -auth "$client_authority" >"$fixture/client-xvfb.log" 2>&1 &
client_server=$!
export DISPLAY="$client_display" XAUTHORITY="$client_authority"
fixture_wait_for_xserver "$client_server" "$DISPLAY" "1024 768" "$fixture/client-xvfb.log"
"$desktop" --identity "$fixture/client.key" --host "$fixture_address" --host-cert "$fixture/host.cert" >"$fixture/desktop.log" 2>&1 &
client_pid=$!
window="$(timeout 8 xdotool search --sync --onlyvisible --name '^ZDesk$' | head -1)"
rendered=false
for _ in {1..12}; do
    if ! kill -0 "$client_pid" 2>/dev/null; then cat "$fixture/desktop.log"; exit 1; fi
    read -r red green blue _ < <(ffmpeg -hide_banner -loglevel error -f x11grab -framerate 1 \
        -video_size 2x2 -i "$client_display+205,237" -frames:v 1 -pix_fmt rgb24 -f rawvideo - | od -An -t u1)
    if (( red > 215 && green > 215 && blue > 215 )); then rendered=true; break; fi
done
"$rendered"
xdotool windowfocus "$window"
xdotool mousemove --window "$window" 470 344 click 1 key b Return
for _ in {1..30}; do
    if [[ -f "$fixture/received" ]] && grep -qx b "$fixture/received"; then break; fi
    sleep 0.1
done
if ! grep -qx b "$fixture/received"; then
    cat "$fixture/desktop.log" "$fixture/host.log"
    exit 1
fi
if [[ -n "${ZDESK_TEST_AUDIO_SOURCE:-}" ]]; then
    if [[ -n "${ZDESK_TEST_AUDIO_PCM_LOG:-}" ]]; then
        pcm_pattern='rms=\(GValueArray\)< *-([0-9]|[1-4][0-9])[.,]'
        for _ in {1..80}; do
            if grep -Eq "$pcm_pattern" "$ZDESK_TEST_AUDIO_PCM_LOG"; then break; fi
            sleep 0.1
        done
        grep -Eq "$pcm_pattern" "$ZDESK_TEST_AUDIO_PCM_LOG"
    fi
    grep 'System audio running' "$fixture/host.log"
fi
if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
    mkdir -p "$ZDESK_TEST_ARTIFACTS"
    ffmpeg -hide_banner -loglevel error -y -f x11grab -framerate 1 -video_size 1024x768 \
        -i "$client_display" -frames:v 1 "$ZDESK_TEST_ARTIFACTS/qt-desktop.png"
fi
if [[ "${ZDESK_TEST_DOCTOR:-0}" == 1 ]]; then
    xdotool mousemove --window "$window" 685 18 click 1
    timeout 5 xdotool search --sync --onlyvisible --name '^Connection Doctor$' >/dev/null
    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        ffmpeg -hide_banner -loglevel error -y -f x11grab -framerate 1 -video_size 1024x768 \
            -i "$client_display" -frames:v 1 "$ZDESK_TEST_ARTIFACTS/qt-doctor.png"
    fi
    printf 'Qt Connection Doctor opened for the active session\n'
fi
DISPLAY="$host_display" XAUTHORITY="$host_authority" xdotool getmouselocation --shell | grep -E '^(X|Y)='
cat "$fixture/desktop.log"
printf 'Qt client input received on the isolated host display\n'
