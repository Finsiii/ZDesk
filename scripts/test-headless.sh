#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    export PATH="$ZDESK_TEST_SYSROOT/usr/bin:$PATH"
    export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export GST_PLUGIN_PATH_1_0="$ZDESK_TEST_SYSROOT/usr/lib/gstreamer-1.0"
fi
export PATH="${ZDESK_HEADLESS_BIN_DIR:-$PWD/target/debug}:$PATH"
export NO_COLOR=1
fixture="$(mktemp -d)"
launcher=
cleanup() {
    local status=$?
    if [[ -n "$launcher" ]]; then kill "$launcher" 2>/dev/null || true; wait "$launcher" 2>/dev/null || true; fi
    if (( status != 0 )) && [[ -f "$fixture/host.log" ]]; then tail -40 "$fixture/host.log" >&2; fi
    rm -rf -- "$fixture"
}
trap cleanup EXIT

zdesk-host identity "$fixture/host.key" >"$fixture/host.cert"
zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
zdesk-client identity "$fixture/untrusted.key" >/dev/null
env -u DISPLAY -u WAYLAND_DISPLAY "${ZDESK_HEADLESS_LAUNCHER:-deployment/linux/zdesk-headless}" \
    --bind 127.0.0.1:0 --identity "$fixture/host.key" --controller "$fixture/client.cert" \
    --size 960x540 -- bash -eu -c '
        xterm -geometry 65x18+180+110 -title "ZDesk workspace fixture" -e bash -c '\''
            printf "ZDesk headless workspace fixture\n"
            while IFS= read -r line; do printf "%s\n" "$line" >> "$1"; done
        '\'' zdesk "$1/received" &
        app=$!
        window="$(timeout 5 xdotool search --sync --onlyvisible --name "^ZDesk workspace fixture$" | head -1)"
        xdotool windowfocus "$window"
        printf "%s\n%s\n" "$DISPLAY" "$XAUTHORITY" >"$1/display"
        wait "$app"
    ' zdesk "$fixture" >"$fixture/host.log" 2>&1 &
launcher=$!

address=
for _ in {1..100}; do
    kill -0 "$launcher" 2>/dev/null
    address="$(sed -nE 's/.*address=(127\.0\.0\.1:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    if [[ -n "$address" && -s "$fixture/display" ]]; then break; fi
    sleep .1
done
: "${address:?Headless host did not start}"
mapfile -t display <"$fixture/display"
[[ "${#display[@]}" == 2 ]]
if DISPLAY="${display[0]}" XAUTHORITY=/dev/null xdotool getdisplaygeometry >/dev/null 2>&1; then
    printf 'Headless X server accepted a client without its cookie\n' >&2
    exit 1
fi
DISPLAY="${display[0]}" XAUTHORITY="${display[1]}" xdotool getdisplaygeometry | grep -qx '960 540'
if timeout 5 zdesk-client test --address "$address" --host-cert "$fixture/host.cert" \
    --identity "$fixture/untrusted.key" --frames 1 >"$fixture/untrusted.log" 2>&1; then
    printf 'Headless host accepted an untrusted ZDesk client\n' >&2
    exit 1
else
    status=$?
    (( status != 124 ))
fi
zdesk-client test --address "$address" --host-cert "$fixture/host.cert" \
    --identity "$fixture/client.key" --exercise-input --seconds "${ZDESK_HEADLESS_TEST_SECONDS:-8}" \
    --h264 "$fixture/workspace.h264"
grep -qx a "$fixture/received"
gst-launch-1.0 -q filesrc location="$fixture/workspace.h264" ! h264parse ! avdec_h264 ! fakesink
grep -q 'session resources released' "$fixture/host.log"
kill -TERM "$launcher"
status=0
wait "$launcher" || status=$?
launcher=
(( status == 130 ))
[[ ! -e "${display[1]}" ]]
if DISPLAY="${display[0]}" XAUTHORITY="${display[1]}" xdotool getdisplaygeometry >/dev/null 2>&1; then
    printf 'Headless display was still usable after shutdown\n' >&2
    exit 1
fi
printf 'Headless workspace rendered, accepted authorized input, rejected untrusted clients, and cleaned up.\n'
