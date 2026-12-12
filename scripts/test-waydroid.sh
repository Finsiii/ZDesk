#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
serial="${1:?Usage scripts/test-waydroid.sh Android-serial bridge-address [debug-apk]}"
bridge="${2:?Provide the host-side Waydroid bridge address}"
apk="${3:-clients/android/app/build/outputs/apk/debug/app-debug.apk}"
package=com.zerobits.zdesk
activity="$package/.MainActivity"
adb=(adb -s "$serial")
test "$("${adb[@]}" get-state)" = device
source scripts/lib/waydroid-device-ui.sh

mode="${ZDESK_WAYDROID_MODE:-lan}"
pair_qr="${ZDESK_TEST_PAIR_QR:-0}"
qr_path=
case "$mode" in lan|direct|relay) ;; *) printf 'Invalid Waydroid mode\n' >&2; exit 2 ;; esac
if [[ "${ZDESK_TEST_LAN_LINK:-0}" == 1 && "$mode" != lan ]]; then
    printf 'Connection links require LAN mode\n' >&2
    exit 2
fi
if [[ "$pair_qr" == 1 ]] &&
    [[ "$mode" != lan || "${ZDESK_TEST_LAN_LINK:-0}" == 1 || "${ZDESK_WAYDROID_ITERATIONS:-1}" != 1 ]]; then
    printf 'QR pairing requires one LAN iteration without a legacy LAN link\n' >&2
    exit 2
fi
source scripts/lib/isolated-x11.sh
guest_view="/data/local/tmp/zdesk-desktop-${fixture##*.}.xml"
if [[ "$mode" != lan ]]; then source scripts/lib/internet-waydroid.sh; fi
fixture_start
test_cleanup() {
    local status=$?
    if (( status != 0 )) && [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        if [[ -f "$fixture/view.xml" ]]; then
            cp -- "$fixture/view.xml" "$ZDESK_TEST_ARTIFACTS/waydroid-desktop-failure.xml"
        fi
        "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-desktop-failure.png" || true
    fi
    if [[ -n "$qr_path" ]]; then
        close_pairing_picker || true
        "${adb[@]}" shell rm -f "$qr_path" >/dev/null || true
    fi
    "${adb[@]}" shell am force-stop "$package" >/dev/null 2>&1 || true
    "${adb[@]}" shell rm -f "$guest_view" >/dev/null || true
    if [[ "$mode" != lan ]]; then internet_cleanup; fi
    fixture_cleanup
}
trap test_cleanup EXIT

"${adb[@]}" install -r "$apk"
if [[ "$pair_qr" == 1 ]]; then
    qr_name="ZDesk-pair-${fixture##*/}.png"
    qr_path="/sdcard/Download/$qr_name"
    target/debug/zdesk-host serve --bind "$bridge:0" --identity "$fixture/host.key" \
        --pair control --pair-image "$fixture/$qr_name" --x11-display "$DISPLAY" \
        --width "$fixture_width" --height "$fixture_height" --encoder software >"$fixture/host.log" 2>&1 &
    fixture_host=$!
    for _ in {1..60}; do
        if grep -q 'Pairing QR image written' "$fixture/host.log"; then break; fi
        kill -0 "$fixture_host"
        sleep 0.1
    done
    test -s "$fixture/$qr_name"
    fixture_address="$(sed -nE 's/.*address=([0-9.]+:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    : "${fixture_address:?Pairing listener missing}"
    "${adb[@]}" shell am start -S -W -f 0x10008000 -n "$activity" >/dev/null
else
    "${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CERTIFICATE" >/dev/null
    for _ in {1..50}; do
        if "${adb[@]}" exec-out cat "/sdcard/Android/data/$package/files/zdesk-test-device.cert" >"$fixture/client.cert" 2>/dev/null &&
            grep -Eq '^[A-Za-z0-9+/]+$' "$fixture/client.cert"; then break; fi
        sleep 0.1
    done
    grep -Eq '^[A-Za-z0-9+/]+$' "$fixture/client.cert"
    "${adb[@]}" shell rm "/sdcard/Android/data/$package/files/zdesk-test-device.cert"
    if [[ "$mode" == lan ]]; then
        fixture_serve "$bridge"
        profile="$(cat "$fixture/host.cert")"
    else
        fixture_internet "$bridge" "${serial%:*}" "$mode"
        profile="$(cat "$fixture/client.json")"
    fi
fi
if [[ "${ZDESK_WAYDROID_RECONNECT:-0}" == 1 && "$mode" == lan ]]; then
    printf 'Reconnect testing requires direct or relay mode\n' >&2
    exit 2
fi
if [[ "${ZDESK_TEST_LAN_LINK:-0}" == 1 ]]; then
    link="$(target/debug/zdesk-host lan-link --address "$fixture_address" --identity "$fixture/host.key")"
    "${adb[@]}" shell am start -S -W -a android.intent.action.VIEW -c android.intent.category.BROWSABLE \
        -d zdesk://lan/v1/bad -p "$package" >/dev/null
    read_ui
    grep -q 'text="Invalid connection link"' "$fixture/view.xml"
fi
for ((iteration=0; iteration<${ZDESK_WAYDROID_ITERATIONS:-1}; iteration++)); do
    if [[ "$pair_qr" == 1 ]]; then
        scan_pairing_qr "$fixture/$qr_name"
    elif [[ "${ZDESK_TEST_LAN_LINK:-0}" == 1 ]]; then
        previous_sessions="$(grep -c 'WebRTC session established' "$fixture/host.log" || true)"
        "${adb[@]}" shell am start -S -W -a android.intent.action.VIEW -c android.intent.category.BROWSABLE \
            -d "$link" -p "$package"
        read_ui
        grep -q 'text="Connect over LAN"' "$fixture/view.xml"
        grep -Fq "$fixture_address" "$fixture/view.xml"
        [[ "$(grep -c 'WebRTC session established' "$fixture/host.log" || true)" == "$previous_sessions" ]]
        tap_ui text Connect
        printf 'Waydroid opened a verified host link and waited for confirmation\n'
    else
        "${adb[@]}" shell "am start -S -W -n '$activity' -a '$package.DEBUG_CONNECT' --es address '$fixture_address' --es hostCertificate '$profile'"
    fi
    pid="$("${adb[@]}" shell pidof "$package" | tr -d '\r')"
    for _ in {1..100}; do
        "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I AndroidRuntime:E >"$fixture/android.log"
        if grep -q 'Surface rendering' "$fixture/android.log"; then break; fi
        if grep -Eq 'Session state=failed|FATAL EXCEPTION' "$fixture/android.log"; then break; fi
        sleep 0.15
    done
    if ! grep -q 'Surface rendering' "$fixture/android.log"; then
        cat "$fixture/android.log" "$fixture/host.log"
        exit 1
    fi
    if [[ "$pair_qr" == 1 ]]; then
        grep -q 'a new ZDesk device was paired' "$fixture/host.log"
        grep -q '"control":true' "$fixture/host.paired.json"
        printf 'Waydroid selected a real QR image, paired a new device and rendered automatically\n'
    fi
    if [[ "$mode" != lan ]]; then
        grep -q "Session state=connected.*path=$mode" "$fixture/android.log"
    fi
    if [[ -n "${ZDESK_TEST_AUDIO_SOURCE:-}" ]]; then
        for _ in {1..80}; do
            "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I AndroidRuntime:E >"$fixture/android.log"
            if grep -q 'Audio playback started' "$fixture/android.log"; then break; fi
            sleep 0.1
        done
        grep 'Audio playback started' "$fixture/android.log"
        grep 'System audio running' "$fixture/host.log"
    fi
    if [[ "${ZDESK_WAYDROID_RECONNECT:-0}" == 1 ]]; then
        kill "$internet_signal"
        wait "$internet_signal" || true
        internet_broker "$fixture_address"
        for _ in {1..120}; do
            "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I AndroidRuntime:E >"$fixture/android.log"
            if grep -q "Session state=connected.*path=$mode.*generation=2" "$fixture/android.log" &&
                (( $(grep -c 'Surface rendering' "$fixture/android.log") >= 2 )); then break; fi
            sleep 0.25
        done
        grep -q 'Session state=reconnecting' "$fixture/android.log"
        grep -q "Session state=connected.*path=$mode.*generation=2" "$fixture/android.log"
        (( $(grep -c 'Surface rendering' "$fixture/android.log") >= 2 ))
        printf 'Waydroid reconnected and rendered a fresh session after rendezvous loss\n'
    fi
    tap_ui content-desc "Remote desktop"
    "${adb[@]}" shell input keyevent KEYCODE_Z KEYCODE_ENTER
    for _ in {1..50}; do
        if [[ -f "$fixture/received" ]] && grep -qx z "$fixture/received"; then break; fi
        sleep 0.1
    done
    grep -qx z "$fixture/received"
    pointer_x="$(xdotool getmouselocation --shell | sed -n 's/^X=//p')"
    [[ "$pointer_x" =~ ^[0-9]+$ ]]
    (( pointer_x >= fixture_width * 49 / 100 && pointer_x <= fixture_width * 51 / 100 ))
    if [[ "${ZDESK_TEST_DOCTOR:-0}" == 1 ]]; then
        tap_ui text Options
        tap_ui text 'Connection Doctor'
        for _ in {1..5}; do
            read_ui
            if grep -q 'Encoder · x264enc' "$fixture/view.xml" &&
                grep -qi "Profile · ${ZDESK_TEST_PROFILE:-fixed}" "$fixture/view.xml"; then break; fi
            read -r x upper lower < <(python - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

screen = next(ET.parse(sys.argv[1]).iter("node"))
left, top, right, bottom = map(int, re.findall(r"\d+", screen.get("bounds")))
print((left + right) // 2, top + (bottom - top) // 4, top + 3 * (bottom - top) // 4)
PY
            )
            "${adb[@]}" shell input swipe "$x" "$lower" "$x" "$upper" 280
        done
        grep -q 'Encoder · x264enc' "$fixture/view.xml"
        grep -qi "Profile · ${ZDESK_TEST_PROFILE:-fixed}" "$fixture/view.xml"
        if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
            mkdir -p "$ZDESK_TEST_ARTIFACTS"
            "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-doctor.png"
        fi
        "${adb[@]}" shell input keyevent KEYCODE_BACK
        printf 'Waydroid Connection Doctor displayed the authenticated host encoder and profile\n'
    fi
    if [[ "${ZDESK_WAYDROID_ROTATE:-0}" = 1 ]]; then
        read_ui
        initial="$(python - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

root = next(ET.parse(sys.argv[1]).iter("node"))
left, top, right, bottom = map(int, re.findall(r"\d+", root.get("bounds")))
print("true" if right - left > bottom - top else "false")
PY
        )"
        if [[ "$initial" == true ]]; then other=false; else other=true; fi
        for orientation in "$other" "$initial"; do
            "${adb[@]}" shell am start -W --activity-single-top -n "$activity" \
                -a "$package.DEBUG_ORIENTATION" --ez landscape "$orientation" >/dev/null
            if [[ "$orientation" = true ]]; then expected=2; else expected=1; fi
            for _ in {1..40}; do
                "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I AndroidRuntime:E >"$fixture/android.log"
                if grep -q "Configuration orientation=$expected activeSession=true" "$fixture/android.log"; then break; fi
                sleep 0.1
            done
            grep "Configuration orientation=$expected activeSession=true" "$fixture/android.log"
        done
    fi
    if [[ "${ZDESK_TEST_FULLSCREEN:-0}" == 1 ]]; then
        tap_ui text Options
        tap_ui text 'Full screen'
        read_ui
        grep -q 'content-desc="Remote desktop"' "$fixture/view.xml"
        ! grep -q 'text="Disconnect"' "$fixture/view.xml"
        if [[ "${ZDESK_TEST_FULLSCREEN_IME:-0}" == 1 ]]; then
            tap_ui content-desc 'Show keyboard'
            for _ in {1..20}; do
                "${adb[@]}" shell dumpsys input_method >"$fixture/ime.txt"
                if grep -q 'mInputShown=true' "$fixture/ime.txt"; then break; fi
                sleep 0.15
            done
            grep -q 'mInputShown=true' "$fixture/ime.txt"
            "${adb[@]}" shell input keyevent KEYCODE_BACK
            for _ in {1..20}; do
                "${adb[@]}" shell dumpsys input_method >"$fixture/ime.txt"
                if grep -q 'mInputShown=false' "$fixture/ime.txt"; then break; fi
                sleep 0.15
            done
            grep -q 'mInputShown=false' "$fixture/ime.txt"
            tap_ui content-desc Options
            tap_ui text 'Touch gestures'
            read_ui
            grep -q 'Swipe with two fingers to scroll' "$fixture/view.xml"
            "${adb[@]}" shell input keyevent KEYCODE_BACK
            printf 'Waydroid opened the system keyboard in fullscreen and dismissed it with Back\n'
        fi
        if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
            mkdir -p "$ZDESK_TEST_ARTIFACTS"
            "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-fullscreen.png"
        fi
        "${adb[@]}" shell input keyevent KEYCODE_BACK
        read_ui
        grep -q 'text="Disconnect"' "$fixture/view.xml"
        grep -q 'content-desc="Remote desktop"' "$fixture/view.xml"
        kill -0 "$fixture_host"
        printf 'Waydroid entered and exited full screen without disconnecting\n'
    fi
    if [[ -n "${ZDESK_WAYDROID_HOLD_SECONDS:-}" ]]; then
        read_ui
        before="$(sed -nE 's/.* · ([0-9]+) rendered".*/\1/p' "$fixture/view.xml")"
        sleep "$ZDESK_WAYDROID_HOLD_SECONDS"
        read_ui
        after="$(sed -nE 's/.* · ([0-9]+) rendered".*/\1/p' "$fixture/view.xml")"
        [[ "$before" =~ ^[0-9]+$ && "$after" =~ ^[0-9]+$ ]]
        (( after > before ))
        printf 'Waydroid rendered %d more frames during the hold\n' "$((after - before))"
        "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I AndroidRuntime:E >"$fixture/android.log"
        ! grep -q 'FATAL EXCEPTION' "$fixture/android.log"
    fi
    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-surface-$iteration.png"
    fi
    rm "$fixture/received"
    released="$(grep -c 'session resources released' "$fixture/host.log" || true)"
    "${adb[@]}" shell input keyevent KEYCODE_HOME
    for _ in {1..50}; do
        count="$(grep -c 'session resources released' "$fixture/host.log" || true)"
        if (( count > released )); then break; fi
        sleep 0.1
    done
    (( count > released ))
    grep -E 'Session state=connected|Surface rendering' "$fixture/android.log"
    printf 'Waydroid iteration %d delivered touch and keyboard input to Xvfb\n' "$((iteration + 1))"
done
if [[ "$pair_qr" == 1 ]]; then
    "${adb[@]}" shell am start -S -W -f 0x10008000 -n "$activity" >/dev/null
    forget_paired_host "$fixture_address"
    printf 'Waydroid saved the paired host across app restart\n'
fi
grep -E 'capture running|session resources released' "$fixture/host.log"
