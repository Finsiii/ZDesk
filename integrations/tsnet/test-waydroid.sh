#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
umask 077
serial="${1:?Pass the Waydroid ADB serial}"
apk="${2:-clients/android/app/build/outputs/apk/debug/app-debug.apk}"
adb=(adb -s "$serial")
package=com.zerobits.zdesk
activity="$package/.MainActivity"
export ZDESK_TEST_DISPLAY="${ZDESK_TEST_DISPLAY:-:178}"
export ZDESK_TSNET_LIBRARY="$PWD/target/tsnet/libzdesk_tsnet.so"
export NO_COLOR=1
pair_qr="${ZDESK_TEST_PAIR_QR:-0}"
host_outage="${ZDESK_TEST_TAILSCALE_HOST_OUTAGE:-0}"

if [[ "${ZDESK_TEST_PHYSICAL_ANDROID:-0}" == 1 ]]; then
    "${adb[@]}" get-devpath | grep -q '^usb:'
    device_label="Physical Android"
else
    "${adb[@]}" shell getprop ro.product.device | grep -iq waydroid
    device_label=Waydroid
fi
source scripts/lib/isolated-x11.sh
source scripts/lib/waydroid-device-ui.sh
coordinator=
app_started=false
host_suspended=false
guest_view="/data/local/tmp/zdesk-tsnet-${fixture##*.}.xml"
external="/sdcard/Android/data/$package/files"
qr_name="ZDesk-overlay-pair-${fixture##*.}.png"
qr_path="/sdcard/Download/$qr_name"
reversed=()
cleanup() {
    trap - ERR
    if "$host_suspended"; then kill -CONT "$fixture_host" 2>/dev/null || true; fi
    if "$app_started"; then
        if [[ "$pair_qr" == 1 ]]; then close_pairing_picker || true; fi
        timeout 8 "${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CLEAR_TSNET_FIXTURE" >/dev/null 2>&1 || true
        timeout 4 "${adb[@]}" shell rm -f "$guest_view" || true
        timeout 4 "${adb[@]}" shell rm -f "$external/zdesk-tsnet-fixture.json" "$external/zdesk-tsnet-fixture.cert" || true
        if [[ "$pair_qr" == 1 ]]; then timeout 4 "${adb[@]}" shell rm -f "$qr_path" || true; fi
    fi
    for port in "${reversed[@]}"; do timeout 4 "${adb[@]}" reverse --remove "tcp:$port" || true; done
    if [[ -n "$coordinator" ]]; then kill "$coordinator" 2>/dev/null || true; wait "$coordinator" 2>/dev/null || true; fi
    fixture_cleanup
}
trap cleanup EXIT
set -E
trap 'tail -30 "$fixture/host.log" "$fixture/android.log" 2>/dev/null || true' ERR
fixture_start
"${adb[@]}" install -r "$apk"
app_started=true
"${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CLEAR_TSNET_FIXTURE" >/dev/null
"${adb[@]}" shell rm -f "$external/zdesk-tsnet-fixture.json" "$external/zdesk-tsnet-fixture.cert"
if [[ "$pair_qr" == 1 ]]; then
    "${adb[@]}" shell am start -S -W -f 0x10008000 -n "$activity" \
        -a "$package.DEBUG_CONNECT" --ez tailscaleFixture true >/dev/null
    tap_ui content-desc 'Add device'
    read_ui
    grep -q 'text="Sign in to Tailscale"' "$fixture/view.xml"
    if grep -q 'text="Scan QR' "$fixture/view.xml"; then
        printf 'QR scanning was available before Tailscale enrollment\n' >&2
        exit 1
    fi
    grep -q 'text="Paste connection link"' "$fixture/view.xml"
    printf '%s shows Tailscale sign-in before QR scanning and keeps LAN links available\n' "$device_label"
fi

target/tsnet/zdesk-tsnet-fixture -config-dir "$fixture" >"$fixture/control.log" 2>&1 &
coordinator=$!
for _ in {1..100}; do
    if grep -q 'fixture ready' "$fixture/control.log"; then break; fi
    kill -0 "$coordinator"
    sleep 0.1
done
grep -q 'fixture ready' "$fixture/control.log"
for port in $(python3 -c 'import json,sys; p=json.load(open(sys.argv[1])); print(p["control"], p["derp"])' "$fixture/ports.json"); do
    "${adb[@]}" reverse --no-rebind "tcp:$port" "tcp:$port"
    reversed+=("$port")
done
python3 - "$fixture" <<'PY'
import json
import sys
from pathlib import Path
folder = Path(sys.argv[1])
for role, name in (("host", "tailscale.json"), ("client", "zdesk-tsnet-fixture.json")):
    data = json.loads((folder / f"{role}.json").read_text())
    del data["state_dir"]
    with (folder / name).open("x") as output:
        json.dump(data, output)
PY
"${adb[@]}" shell mkdir -p "$external"
"${adb[@]}" push "$fixture/zdesk-tsnet-fixture.json" "$external/zdesk-tsnet-fixture.json"
"${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CERTIFICATE" --ez tailscaleFixture true >/dev/null
for _ in {1..60}; do
    if "${adb[@]}" exec-out cat "$external/zdesk-tsnet-fixture.cert" >"$fixture/client.cert" 2>/dev/null &&
        grep -Eq '^[A-Za-z0-9+/]+$' "$fixture/client.cert"; then break; fi
    sleep 0.1
done
"${adb[@]}" shell rm -f "$external/zdesk-tsnet-fixture.json" "$external/zdesk-tsnet-fixture.cert"
grep -Eq '^[A-Za-z0-9+/]+$' "$fixture/client.cert"

qr_options=()
if [[ "$pair_qr" == 1 ]]; then
    mkdir "$fixture/shared"
    printf 'Scoped workspace fixture\n' >"$fixture/shared/demo.txt"
    grants=(--pair control --pair-tailnet
        --pair-workspace metrics,terminal,files-read --file-root "$fixture/shared")
    qr_options=(--pair-image "$fixture/$qr_name")
else
    grants=(--controller "$fixture/client.cert" --metrics "$fixture/client.cert")
fi
if [[ -n "${ZDESK_TEST_AUDIO_SOURCE:-}" ]]; then
    grants+=(--audio-source "$ZDESK_TEST_AUDIO_SOURCE" --audio-listener "$fixture/client.cert")
fi
launch_host() {
    local logfile="$1"
    shift
    TS_DEBUG_ALWAYS_USE_DERP=true target/debug/zdesk-host serve --tailscale-config "$fixture/tailscale.json" \
        --identity "$fixture/host.key" "${grants[@]}" "$@" \
        --x11-display "$DISPLAY" --width "$fixture_width" --height "$fixture_height" --encoder software \
        >"$logfile" 2>&1 &
    fixture_host=$!
}

wait_host() {
    local logfile="$1" endpoint
    for _ in {1..180}; do
        endpoint="$(sed -nE '/ZDesk Tailscale listener ready/s/.*address=([0-9.]+:[0-9]+).*/\1/p' "$logfile" | head -1)"
        if [[ -n "$endpoint" ]]; then printf '%s\n' "$endpoint"; return; fi
        kill -0 "$fixture_host" || return 1
        sleep 0.1
    done
    return 1
}

launch_host "$fixture/host.log" "${qr_options[@]}"
address="$(wait_host "$fixture/host.log")"
: "${address:?No Tailscale listener}"
certificate="$(cat "$fixture/host.cert")"
if [[ "$pair_qr" == 1 ]]; then
    for _ in {1..60}; do
        if grep -q 'Pairing QR image written' "$fixture/host.log"; then break; fi
        kill -0 "$fixture_host"
        sleep 0.1
    done
    "${adb[@]}" shell am start -S -W -f 0x10008000 -n "$activity" \
        -a "$package.DEBUG_CONNECT" --ez tailscaleFixture true >/dev/null
    scan_pairing_qr "$fixture/$qr_name"
else
    "${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CONNECT" \
        --es address "$address" --es hostCertificate "$certificate" --ei provider 5 --ez tailscaleFixture true >/dev/null
fi
pid="$("${adb[@]}" shell pidof "$package" | tr -d '\r')"
for _ in {1..110}; do
    "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I AndroidRuntime:E >"$fixture/android.log"
    if grep -q 'Surface rendering' "$fixture/android.log"; then break; fi
    if grep -Eq 'Session state=failed|FATAL EXCEPTION' "$fixture/android.log"; then break; fi
    sleep 0.3
done
grep 'Session state=connected.*path=tailscale' "$fixture/android.log"
grep 'Surface rendering' "$fixture/android.log"
if [[ -n "${ZDESK_TEST_AUDIO_SOURCE:-}" ]]; then
    for _ in {1..60}; do
        "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I >"$fixture/android.log"
        if grep -q 'Audio playback started' "$fixture/android.log"; then break; fi
        sleep .1
    done
    grep 'Audio playback started' "$fixture/android.log"
    grep 'System audio running' "$fixture/host.log"
fi
if [[ "$pair_qr" == 1 ]]; then
    grep -q 'a new ZDesk device was paired over Tailscale' "$fixture/host.log"
    grep -q '"control":true' "$fixture/host.paired.json"
    grep 'Pairing confirmed=true' "$fixture/android.log"
    printf '%s scanned a real QR and opened the embedded Tailscale session automatically\n' "$device_label"
fi
pointer_option() {
    if ! tap_ui text Options 2>/dev/null; then tap_ui content-desc Options; fi
    tap_ui text "$1"
}
if [[ "${ZDESK_TEST_TRACKPAD_DEFAULT:-0}" == 1 ]]; then
    pointer_option 'Direct touch'
    printf '%s defaulted to Trackpad\n' "$device_label"
fi
if [[ "$pair_qr" == 1 ]]; then tap_ui content-desc 'Remote desktop'; fi
"${adb[@]}" shell input keyevent KEYCODE_Z KEYCODE_ENTER
for _ in {1..50}; do
    if [[ -f "$fixture/received" ]] && grep -qx z "$fixture/received"; then break; fi
    sleep 0.1
done
grep -qx z "$fixture/received"
for _ in {1..8}; do
    read_ui
    if grep -Eq 'RTT [0-9]+\.[0-9]+ ms' "$fixture/view.xml"; then break; fi
done
grep -Eo 'RTT [0-9]+\.[0-9]+ ms' "$fixture/view.xml" | sort -u
if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
    mkdir -p "$ZDESK_TEST_ARTIFACTS"
    "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-tailscale-desktop.png"
fi
if [[ -n "${ZDESK_TEST_TAILSCALE_HOLD_SECONDS:-}" ]]; then
    sleep "$ZDESK_TEST_TAILSCALE_HOLD_SECONDS"
    for _ in {1..8}; do
        read_ui
        if grep -Eq 'RTT [0-9]+\.[0-9]+ ms · [1-9][0-9]* fps' "$fixture/view.xml"; then break; fi
    done
    grep -Eo 'RTT [0-9]+\.[0-9]+ ms · [1-9][0-9]* fps' "$fixture/view.xml" | sort -u
    "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I >"$fixture/android.log"
    ! grep -qE 'Session state=(reconnecting|failed)' "$fixture/android.log"
    printf 'Waydroid still rendered over Tailscale after %s seconds\n' "$ZDESK_TEST_TAILSCALE_HOLD_SECONDS"
fi
check_host_outage() {
    local generation="$1" previous_retries outage_started detected host_resuming
    "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I >"$fixture/android.log"
    previous_retries="$(grep -c 'Session state=reconnecting' "$fixture/android.log" || true)"
    outage_started=$SECONDS
    if [[ "$host_outage" == restart ]]; then
        kill -INT "$fixture_host"
        wait "$fixture_host"
        fixture_host=
    else
        kill -STOP "$fixture_host"
        host_suspended=true
    fi
    for _ in {1..40}; do
        "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I >"$fixture/android.log"
        if (( $(grep -c 'Session state=reconnecting' "$fixture/android.log" || true) > previous_retries )); then break; fi
        sleep 1
    done
    (( $(grep -c 'Session state=reconnecting' "$fixture/android.log" || true) > previous_retries ))
    detected=$((SECONDS - outage_started))
    printf '%s reported reconnect after about %s seconds\n' "$device_label" "$detected"
    read_ui
    grep -Eq 'Laptop unreachable|Check the laptop or its network|Android hasn’t verified its internet access' "$fixture/view.xml"
    if [[ -n "${ZDESK_TEST_OUTAGE_HOLD_SECONDS:-}" ]]; then sleep "$ZDESK_TEST_OUTAGE_HOLD_SECONDS"; fi
    host_resuming=$SECONDS
    if [[ "$host_outage" == restart ]]; then
        mv "$fixture/host.log" "$fixture/host-before-restart.log"
        launch_host "$fixture/host.log"
        [[ "$(wait_host "$fixture/host.log")" == "$address" ]]
    else
        kill -CONT "$fixture_host"
        host_suspended=false
    fi
    for _ in {1..60}; do
        "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I >"$fixture/android.log"
        if grep -Eq "Session state=connected.*generation=$generation " "$fixture/android.log" &&
            (( $(grep -c 'Surface rendering' "$fixture/android.log") >= generation )); then break; fi
        sleep 1
    done
    grep -E "Session state=connected.*generation=$generation " "$fixture/android.log"
    (( $(grep -c 'Surface rendering' "$fixture/android.log") >= generation ))
    ! grep -q 'Session state=failed' "$fixture/android.log"
    : >"$fixture/received"
    "${adb[@]}" shell input keyevent KEYCODE_R KEYCODE_ENTER
    for _ in {1..30}; do
        if grep -qx r "$fixture/received"; then break; fi
        sleep .2
    done
    grep -qx r "$fixture/received"
    printf '%s rendered after about %s seconds from host recovery without a new pairing\n' "$device_label" "$((SECONDS - host_resuming))"
}
if [[ "$host_outage" == 1 || "$host_outage" == restart ]]; then
    check_host_outage 2
    if [[ "$host_outage" == 1 ]]; then check_host_outage 3; fi
fi
if [[ "${ZDESK_TEST_TRACKPAD_DEFAULT:-0}" == 1 ]]; then
    pointer_option Trackpad
    printf '%s retained its selected pointer mode across the session change\n' "$device_label"
fi
"${adb[@]}" shell input keyevent KEYCODE_HOME
for _ in {1..50}; do
    if grep -q 'session resources released' "$fixture/host.log"; then break; fi
    sleep 0.1
done
grep -q 'session resources released' "$fixture/host.log"
if [[ "$pair_qr" == 1 ]]; then
    "${adb[@]}" shell am start -S -W -f 0x10008000 -n "$activity" \
        -a "$package.DEBUG_CONNECT" --ez tailscaleFixture true >/dev/null
    forget_paired_host "$address"
fi
"${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_WORKSPACE" \
    --es address "$address" --es hostCertificate "$certificate" --ei provider 5 --ez tailscaleFixture true >/dev/null
for _ in {1..15}; do
    if timeout 8 "${adb[@]}" shell uiautomator dump "$guest_view" >/dev/null &&
        "${adb[@]}" exec-out cat "$guest_view" >"$fixture/view.xml" &&
        grep -Fq 'GiB' "$fixture/view.xml" && grep -Fq 'Tailscale · DERP relay · No video' "$fixture/view.xml"; then break; fi
done
"${adb[@]}" shell rm -f "$guest_view"
grep -Fq 'GiB' "$fixture/view.xml"
grep -Fq 'Tailscale · DERP relay · No video' "$fixture/view.xml"
if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
    "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-tailscale-workspace.png"
fi
if [[ "$pair_qr" == 1 ]]; then
    tap_ui text Files
    for _ in {1..8}; do
        read_ui
        if grep -Fq 'demo.txt' "$fixture/view.xml"; then break; fi
    done
    grep -Fq 'demo.txt' "$fixture/view.xml"
    ! grep -Fq 'text="Upload"' "$fixture/view.xml"
    tap_ui text Terminal
    for _ in {1..8}; do
        read_ui
        if grep -Fq 'content-desc="Show keyboard"' "$fixture/view.xml"; then break; fi
    done
    tap_ui content-desc 'Show keyboard'
    read_ui
    "${adb[@]}" shell dumpsys input_method | grep -F 'actionLabel=Enter' >/dev/null
    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-tailscale-terminal.png"
    fi
    "${adb[@]}" shell 'input text "echo%sZDESK-PAIR-\$((80+1))"'
    "${adb[@]}" shell input keyevent KEYCODE_ENTER
    for _ in {1..10}; do
        read_ui
        if grep -Fq 'ZDESK-PAIR-81' "$fixture/view.xml"; then break; fi
    done
    grep -Fq 'ZDESK-PAIR-81' "$fixture/view.xml"
    if [[ "${ZDESK_TEST_TERMINAL_HISTORY:-0}" == 1 ]]; then
        swipe_terminal() {
            read_ui
            read -r x start end < <(python3 - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET
viewport = next(node for node in ET.parse(sys.argv[1]).iter("node")
                if node.get("content-desc") == "Terminal display")
left, top, right, bottom = map(int, re.findall(r"\d+", viewport.get("bounds")))
print((left + right) // 2, (2 * top + bottom) // 3, (top + 2 * bottom) // 3)
PY
)
            local duration=350
            case "${1:-}" in
                one_older) end=$((start + row_drag)); duration=70 ;;
                one_newer) end=$((start - row_drag)); duration=70 ;;
            esac
            "${adb[@]}" shell input swipe "$x" "$start" "$x" "$end" "$duration"
        }
        first_history_line() {
            python3 - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET
viewport = next(node for node in ET.parse(sys.argv[1]).iter("node")
                if node.get("content-desc") == "Terminal display")
print(int(re.search(r"ZDESK-HISTORY-(\d+)", viewport.get("text", ""))[1]))
PY
        }
        "${adb[@]}" shell input text "stty%ssize"
        "${adb[@]}" shell input keyevent KEYCODE_ENTER
        read_ui
        row_drag="$(python3 - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET
viewport = next(node for node in ET.parse(sys.argv[1]).iter("node")
                if node.get("content-desc") == "Terminal display")
_, top, _, bottom = map(int, re.findall(r"\d+", viewport.get("bounds")))
rows = int(re.search(r"^\s*(\d+) \d+\s*$", viewport.get("text", ""), re.M)[1])
print(round((bottom - top) / rows * 1.25))
PY
)"
        "${adb[@]}" shell 'input text "seq%s-f%sZDESK-HISTORY-%03.0f%s1%s100"'
        "${adb[@]}" shell input keyevent KEYCODE_ENTER
        for _ in {1..10}; do
            read_ui
            if grep -Fq 'ZDESK-HISTORY-100' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'ZDESK-HISTORY-100' "$fixture/view.xml"
        "${adb[@]}" shell input keyevent KEYCODE_BACK
        tap_ui text Keys
        read_ui
        button_first="$(first_history_line)"
        tap_ui text Older
        read_ui
        grep -Fq 'text="Live"' "$fixture/view.xml"
        test "$(first_history_line)" -eq "$((button_first - 1))"
        if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
            "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-terminal-history.png"
        fi
        tap_ui text Live
        for _ in {1..10}; do
            read_ui
            if grep -Fq 'ZDESK-HISTORY-100' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'ZDESK-HISTORY-100' "$fixture/view.xml"
        first="$(first_history_line)"
        swipe_terminal one_older
        read_ui
        test "$(first_history_line)" -eq "$((first - 1))"
        swipe_terminal one_newer
        read_ui
        test "$(first_history_line)" -eq "$first"
        printf 'Waydroid scrolled exactly one row in each direction with no fling\n'
        swipe_terminal
        for _ in {1..8}; do
            read_ui
            if grep -Fq 'text="Live"' "$fixture/view.xml" &&
                ! grep -Fq 'ZDESK-HISTORY-100' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'text="Live"' "$fixture/view.xml"
        ! grep -Fq 'ZDESK-HISTORY-100' "$fixture/view.xml"
        tap_ui content-desc 'Show keyboard'
        "${adb[@]}" shell 'input text "echo%sZDESK-AFTER-SWIPE-\$((80+3))"'
        "${adb[@]}" shell input keyevent KEYCODE_ENTER
        for _ in {1..10}; do
            read_ui
            if grep -Fq 'ZDESK-AFTER-SWIPE-83' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'ZDESK-AFTER-SWIPE-83' "$fixture/view.xml"
        printf 'Waydroid scrolled terminal history with a swipe and returned to live output on typing\n'

        cat >"$fixture/shared/fixture-tui.sh" <<'EOF'
#!/bin/sh
saved=$(stty -g)
trap 'stty "$saved"; printf "\033[?1000;1006l\033[?1049l"' EXIT
stty -echo -icanon
printf '\033[?1049h\033[?1000;1006h\033[2J\033[HZDESK-TUI-READY\n'
report=
while [ "${report#*M}" = "$report" ]; do
    byte=$(dd bs=1 count=1 status=none)
    [ -n "$byte" ] || exit 1
    report=$report$byte
done
received=$(printf '%s' "$report" | od -An -tx1)
stty "$saved"
printf '\033[?1000;1006l\033[?1049l'
trap - EXIT
printf 'ZDESK-TUI-KEYS%s\n' "$received"
EOF
        "${adb[@]}" shell input text "sh%s$fixture/shared/fixture-tui.sh"
        "${adb[@]}" shell input keyevent KEYCODE_ENTER
        for _ in {1..8}; do
            read_ui
            if grep -Fq 'ZDESK-TUI-READY' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'ZDESK-TUI-READY' "$fixture/view.xml"
        swipe_terminal one_older
        for _ in {1..8}; do
            read_ui
            if grep -Fq 'ZDESK-TUI-KEYS 1b 5b 3c 36 34' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'ZDESK-TUI-KEYS 1b 5b 3c 36 34' "$fixture/view.xml"
        printf 'Waydroid swipe sent wheel-up events to the fullscreen terminal fixture\n'
    fi
    if [[ -n "${ZDESK_TEST_TAILSCALE_HOLD_SECONDS:-}" ]]; then
        sleep "$ZDESK_TEST_TAILSCALE_HOLD_SECONDS"
        "${adb[@]}" shell 'input text "echo%sZDESK-IDLE-\$((80+2))"'
        "${adb[@]}" shell input keyevent KEYCODE_ENTER
        for _ in {1..10}; do
            read_ui
            if grep -Fq 'ZDESK-IDLE-82' "$fixture/view.xml"; then break; fi
        done
        grep -Fq 'ZDESK-IDLE-82' "$fixture/view.xml"
        printf 'Waydroid Terminal still accepted commands after %s seconds idle\n' "$ZDESK_TEST_TAILSCALE_HOLD_SECONDS"
    fi
    printf 'Waydroid opened read-only Files and Terminal using only the QR grants\n'
fi
printf '%s rendered Tailscale desktop video, delivered input, and displayed DERP Zero Video metrics\n' "$device_label"
