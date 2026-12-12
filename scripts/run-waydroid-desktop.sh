#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

if (( $# == 0 )) || { (( $# == 1 )) && [[ "$1" == viewer || "$1" == controller ]]; }; then
    access="${1:-viewer}"
    mapfile -t bridges < <(ip -o -4 addr show dev waydroid0 | awk '{split($4,a,"/"); print a[1]}')
    serials=()
    while read -r candidate status _; do
        if [[ "$status" == device && "$candidate" =~ ^[0-9.]+:[0-9]+$ ]] &&
            ip -o -4 route get "${candidate%:*}" 2>/dev/null | grep -Eq ' dev waydroid0( |$)'; then
            serials+=("$candidate")
        fi
    done < <(adb devices)
    if (( ${#bridges[@]} != 1 || ${#serials[@]} != 1 )); then
        printf 'Expected one connected Waydroid ADB device and one bridge IPv4 address. Pass ADB_SERIAL BRIDGE_IP explicitly.\n' >&2
        exit 2
    fi
    serial="${serials[0]}"
    bridge="${bridges[0]}"
else
    serial="${1:?Usage: scripts/run-waydroid-desktop.sh [ADB_SERIAL BRIDGE_IP] [viewer|controller]}"
    bridge="${2:?Provide the host address on waydroid0}"
    access="${3:-viewer}"
fi
case "$access" in
    viewer|controller) ;;
    *) printf 'Access must be viewer or controller.\n' >&2; exit 2 ;;
esac

ip -o -4 addr show dev waydroid0 | awk '{split($4,a,"/"); print a[1]}' | grep -Fxq "$bridge"
adb=(adb -s "$serial")
package=com.zerobits.zdesk
activity="$package/.MainActivity"
host_bin=target/debug/zdesk-host
test "$("${adb[@]}" get-state)" = device
test -x "$host_bin"

if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    export GST_PLUGIN_PATH_1_0="$ZDESK_TEST_SYSROOT/usr/lib/gstreamer-1.0"
    export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi
input_backend=()
if [[ "$access" == controller ]]; then
    socket="${XDG_RUNTIME_DIR:-}/hypr/${HYPRLAND_INSTANCE_SIGNATURE:-}/zdesk-input.sock"
    if [[ "${ZDESK_HYPRLAND_INPUT:-}" == 1 ||
        ( -z "${ZDESK_HYPRLAND_INPUT:-}" && -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" && -S "$socket" ) ]]; then
        if [[ ! -S "$socket" ]]; then
            printf 'Load the ZDesk Hyprland plugin in this session first.\n' >&2
            exit 1
        fi
        input_backend=(--hyprland-input)
    elif ! "$host_bin" probe | jq -e '.xdg_portal.keyboard_and_pointer_available == true' >/dev/null; then
        printf 'This Wayland portal does not offer keyboard and pointer control.\n' >&2
        exit 1
    fi
fi

umask 077
identity="${ZDESK_WAYDROID_HOST_IDENTITY:-.local/live-demo/host.identity}"
mkdir -p -- "$(dirname -- "$identity")"
pin="$("$host_bin" identity "$identity")"
fixture="$(mktemp -d)"
host_pid=
log_pid=
cleanup() {
    for pid in "$log_pid" "$host_pid"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -f -- "$fixture/client.cert" "$fixture/host.log"
    rmdir -- "$fixture"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

guest_cert="/sdcard/Android/data/$package/files/zdesk-test-device.cert"
"${adb[@]}" shell rm -f "$guest_cert"
"${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CERTIFICATE" >/dev/null
for _ in {1..50}; do
    if "${adb[@]}" exec-out cat "$guest_cert" >"$fixture/client.cert" 2>/dev/null &&
        grep -Eq '^[A-Za-z0-9+/]+={0,2}$' "$fixture/client.cert"; then break; fi
    sleep .1
done
if ! grep -Eq '^[A-Za-z0-9+/]+={0,2}$' "$fixture/client.cert"; then
    printf 'Could not read the certificate. Install the ZDesk debug APK in Waydroid.\n' >&2
    exit 1
fi
"${adb[@]}" shell rm "$guest_cert"

NO_COLOR=1 RUST_LOG=zdesk_host=info "$host_bin" serve --bind "$bridge:0" --identity "$identity" \
    "--$access" "$fixture/client.cert" --wayland "${input_backend[@]}" --width 1920 --height 1080 --fps 30 \
    --bitrate 8000 --encoder "${ZDESK_WAYDROID_ENCODER:-auto}" >"$fixture/host.log" 2>&1 &
host_pid=$!
address=
for _ in {1..60}; do
    address="$(sed -nE 's/.*ZDesk LAN listener ready address=([0-9.]+:[0-9]+).*/\1/p' "$fixture/host.log")"
    [[ -z "$address" ]] || break
    if ! kill -0 "$host_pid" 2>/dev/null; then cat "$fixture/host.log" >&2; exit 1; fi
    sleep .1
done
: "${address:?ZDesk host listener did not become ready}"
tail -n +1 --pid="$host_pid" -f "$fixture/host.log" &
log_pid=$!
"${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CONNECT" \
    --es address "$address" --es hostCertificate "$pin"
printf 'Choose your monitor in the Wayland permission dialog. Press Ctrl+C here to stop.\n'
wait "$host_pid"
