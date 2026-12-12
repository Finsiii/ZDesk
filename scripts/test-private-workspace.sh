#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    export PATH="$ZDESK_TEST_SYSROOT/usr/bin:$PATH"
    export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export GST_PLUGIN_PATH_1_0="$ZDESK_TEST_SYSROOT/usr/lib/gstreamer-1.0"
fi
export PATH="${ZDESK_HEADLESS_BIN_DIR:-$PWD/target/debug}:$PATH" NO_COLOR=1
scratch="$(mktemp -d)"
launcher=
cleanup() {
    local status=$?
    if [[ -n "$launcher" ]]; then
        kill "$launcher" 2>/dev/null || true
        wait "$launcher" 2>/dev/null || true
    fi
    if (( status != 0 )); then cat "$scratch/host.log" >&2; fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT
: >"$scratch/host.log"
printf 'fixture outside the application filesystem\n' >"$scratch/sentinel"
export ZDESK_PRIVATE_FIXTURE_MARKER=outside
zdesk-host identity "$scratch/host.key" >"$scratch/host.cert"
zdesk-client identity "$scratch/client.key" >"$scratch/client.cert"
"${ZDESK_HEADLESS_LAUNCHER:-deployment/linux/zdesk-headless}" --private --bind 127.0.0.1:0 \
    --identity "$scratch/host.key" --controller "$scratch/client.cert" --size 960x540 \
    -- /bin/sh -eu -c '
        test "$HOME" = /home/zdesk
        test ! -e "$1"
        test -z "${ZDESK_PRIVATE_FIXTURE_MARKER:-}"
        test -n "$DBUS_SESSION_BUS_ADDRESS"
        test "$(readlink /proc/self/ns/net)" != "$2"
        if grep -E "^[[:space:]]*[^ :]+:" /proc/net/dev | grep -qv "lo:"; then exit 1; fi
        touch "$HOME/fixture"
        printf "Private application ready\n"
        exec xmessage -timeout 35 -geometry 410x110+100+110 "ZDesk private workspace"
    ' zdesk "$scratch/sentinel" "$(readlink /proc/self/ns/net)" >"$scratch/host.log" 2>&1 &
launcher=$!

for _ in {1..100}; do
    kill -0 "$launcher" 2>/dev/null
    address="$(sed -nE 's/.*address=(127\.0\.0\.1:[0-9]+).*/\1/p' "$scratch/host.log" | head -1)"
    if [[ -n "$address" ]] && rg -q 'Private application ready' "$scratch/host.log"; then break; fi
    sleep .1
done
rg -q 'Private application ready' "$scratch/host.log"
timeout 12 zdesk-client test --address "${address:?Missing host address}" --host-cert "$scratch/host.cert" \
    --identity "$scratch/client.key" --frames 45 --h264 "$scratch/stream.h264"
gst-launch-1.0 -q filesrc location="$scratch/stream.h264" ! h264parse ! avdec_h264 ! fakesink
test -s "$scratch/sentinel"
kill -TERM "$launcher"
status=0
wait "$launcher" || status=$?
launcher=
(( status == 130 ))
printf 'Private workspace hid the host file and environment, rendered video, and cleaned up.\n'
