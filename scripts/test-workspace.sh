#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

mode="${1:-cli}"
case "$mode" in cli|qt|waydroid) ;; *) printf 'Usage: %s [cli|qt|waydroid SERIAL BRIDGE_IP]\n' "$0" >&2; exit 2 ;; esac
export NO_COLOR=1
umask 077
fixture="$(mktemp -d)"
host=
desktop=
xserver=
guest_running=false
cleanup() {
    if "$guest_running"; then "${adb[@]}" shell am force-stop com.zerobits.zdesk >/dev/null 2>&1 || true; fi
    for pid in "$desktop" "$xserver" "$host"; do
        if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    done
    rm -rf -- "$fixture"
}
trap cleanup EXIT
workspace_failure() {
    printf 'Workspace %s failed at line %s\n' "$mode" "$LINENO"
    tail -30 "$fixture/host.log" 2>/dev/null || true
    if [[ "$mode" == waydroid && -n "${guest_view:-}" && -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        timeout 8 "${adb[@]}" shell uiautomator dump "$guest_view" >/dev/null 2>&1 || true
        timeout 5 "${adb[@]}" exec-out cat "$guest_view" \
            >"$ZDESK_TEST_ARTIFACTS/waydroid-workspace-failure.xml" 2>/dev/null || true
        timeout 5 "${adb[@]}" exec-out screencap -p \
            >"$ZDESK_TEST_ARTIFACTS/waydroid-workspace-failure.png" 2>/dev/null || true
    fi
}
trap workspace_failure ERR
set -E

mkdir "$fixture/shared"
printf 'ZDesk workspace fixture\n' >"$fixture/shared/demo.txt"
ln -s /etc/hostname "$fixture/shared/outside-link"
target/debug/zdesk-host identity "$fixture/host.key" >"$fixture/host.cert"
bind="127.0.0.1"
if [[ "$mode" == waydroid ]]; then
    adb=(adb -s "${2:?Waydroid ADB serial required}")
    bind="${3:?Waydroid host bridge IP required}"
    package=com.zerobits.zdesk
    activity="$package/.MainActivity"
    ip -o -4 addr show dev waydroid0 | awk '{split($4,a,"/");print a[1]}' | grep -Fxq "$bind"
    "${adb[@]}" install -r "${ZDESK_TEST_APK:-clients/android/app/build/outputs/apk/debug/app-debug.apk}"
    guest_running=true
    "${adb[@]}" shell am start -S -W -n "$activity" -a "$package.DEBUG_CERTIFICATE" >/dev/null
    for _ in {1..60}; do
        if "${adb[@]}" exec-out cat "/sdcard/Android/data/$package/files/zdesk-test-device.cert" >"$fixture/client.cert" 2>/dev/null &&
            grep -Eq '^[A-Za-z0-9+/]+$' "$fixture/client.cert"; then break; fi
        sleep 0.1
    done
    grep -Eq '^[A-Za-z0-9+/]+$' "$fixture/client.cert"
    "${adb[@]}" shell rm "/sdcard/Android/data/$package/files/zdesk-test-device.cert"
else
    target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
fi
target/debug/zdesk-client identity "$fixture/metrics.key" >"$fixture/metrics.cert"

env -u DISPLAY -u WAYLAND_DISPLAY target/debug/zdesk-host serve --bind "$bind:0" \
    --identity "$fixture/host.key" --metrics "$fixture/client.cert" --metrics "$fixture/metrics.cert" \
    --files "$fixture/client.cert" --file-root "$fixture/shared" --terminal "$fixture/client.cert" \
    >"$fixture/host.log" 2>&1 &
host=$!
address=
for _ in {1..100}; do
    address="$(sed -nE 's/.*address=([0-9.]+:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    if [[ -n "$address" ]]; then break; fi
    kill -0 "$host"
    sleep 0.1
done
: "${address:?No headless host listener}"

client=(target/debug/zdesk-client workspace --address "$address" --host-cert "$fixture/host.cert")
if [[ "$mode" == cli ]]; then
    if target/debug/zdesk-client test --address "$address" --host-cert "$fixture/host.cert" \
        --identity "$fixture/client.key" --frames 1 >"$fixture/denied.log" 2>&1; then
        printf 'Workspace-only certificate unexpectedly reached desktop mode\n' >&2
        exit 1
    fi
    "${client[@]}" --identity "$fixture/metrics.key" \
        --request '{"op":"metrics"}' --request '{"op":"list","path":""}' \
        --request '{"op":"terminal_open","rows":24,"cols":80}' \
        --request '{"op":"processes"}' >"$fixture/limited.jsonl"
    printf 'upload integrity fixture\n' >"$fixture/expected-upload"
    digest="$(sha256sum "$fixture/expected-upload" | cut -d' ' -f1)"
    length="$(wc -c <"$fixture/expected-upload")"
    data="$(base64 -w0 "$fixture/expected-upload")"
    "${client[@]}" --identity "$fixture/client.key" \
        --request '{"op":"metrics"}' --request '{"op":"list","path":""}' \
        --request '{"op":"download_start","path":"outside-link"}' \
        --request '{"op":"mkdir","path":"demo-folder"}' \
        --request "{\"op\":\"upload_start\",\"path\":\"demo-folder/upload.txt\",\"size\":$length,\"sha256\":\"$digest\"}" \
        --request "{\"op\":\"upload_chunk\",\"offset\":0,\"data\":\"$data\"}" \
        --request '{"op":"upload_finish"}' \
        --request '{"op":"rename","path":"demo-folder/upload.txt","to":"demo-folder/verified.txt"}' \
        --request '{"op":"download_start","path":"demo-folder/verified.txt"}' \
        --request '{"op":"download_chunk","offset":0}' \
        --request '{"op":"delete","path":"demo-folder/verified.txt"}' \
        --request '{"op":"terminal_open","rows":24,"cols":80}' \
        --request '{"op":"terminal_close"}' >"$fixture/full.jsonl"
    python - "$fixture" <<'PY'
import base64
import hashlib
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
def replies(name):
    return [json.loads(line) for line in (root / name).read_text().splitlines()]

limited = replies("limited.jsonl")
assert limited[0]["memory_total_kib"] > 0
assert [record["ok"] for record in limited] == [True, False, False, True]
processes = limited[3]["processes"]
assert 1 <= len(processes) <= 24
assert all(set(process) == {"name", "pid", "rss_kib"} for process in processes)
assert [process["rss_kib"] for process in processes] == sorted(
    (process["rss_kib"] for process in processes), reverse=True)
full = replies("full.jsonl")
assert [record["ok"] for record in full] == [True, True, False] + [True] * 10
assert [entry["name"] for entry in full[1]["entries"]] == ["demo.txt"]
expected = (root / "expected-upload").read_bytes()
assert full[8]["sha256"] == hashlib.sha256(expected).hexdigest()
assert base64.b64decode(full[9]["data"]) == expected and full[9]["done"]
assert not (root / "shared/demo-folder/verified.txt").exists()
assert full[11]["active"] and not full[12]["active"]
PY
    printf 'Headless workspace CLI verified metrics, grants, rooted files, transfer integrity and terminal lifecycle\n'
elif [[ "$mode" == qt ]]; then
    if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
        export PATH="$ZDESK_TEST_SYSROOT/usr/bin:$PATH"
        export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    fi
    export DISPLAY="${ZDESK_TEST_DISPLAY:-:174}" XAUTHORITY="$fixture/xauth" QT_QPA_PLATFORM=xcb
    [[ "$DISPLAY" =~ ^:[0-9]+$ ]]
    [[ ! -e "/tmp/.X${DISPLAY#:}-lock" && ! -S "/tmp/.X11-unix/X${DISPLAY#:}" ]]
    touch "$XAUTHORITY"
    xauth add "$DISPLAY" MIT-MAGIC-COOKIE-1 "$(mcookie)"
    Xvfb "$DISPLAY" -screen 0 1024x768x24 -nolisten tcp -auth "$XAUTHORITY" >"$fixture/xvfb.log" 2>&1 &
    xserver=$!
    for _ in {1..60}; do
        if [[ "$(xdotool getdisplaygeometry 2>/dev/null)" = "1024 768" ]]; then break; fi
        kill -0 "$xserver"
        sleep 0.1
    done
    "${ZDESK_TEST_DESKTOP:-target/desktop/zdesk-desktop}" --workspace \
        --host "$address" --host-cert "$fixture/host.cert" --identity "$fixture/client.key" \
        >"$fixture/client.log" 2>&1 &
    desktop=$!
    timeout 8 xdotool search --sync --onlyvisible --name '^ZDesk$' >/dev/null
    for _ in {1..80}; do
        if grep -q 'Zero Video session opened' "$fixture/host.log"; then break; fi
        kill -0 "$desktop"
        sleep 0.1
    done
    grep -q 'Zero Video session opened' "$fixture/host.log"
    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        ffmpeg -hide_banner -loglevel error -y -f x11grab -framerate 1 -video_size 1024x768 \
            -i "$DISPLAY" -frames:v 1 "$ZDESK_TEST_ARTIFACTS/qt-workspace.png"
    fi
    ! grep -q 'ZDesk video pipeline' "$fixture/client.log"
    printf 'Linux Qt connected in Zero Video Mode against a headless host\n'
else
    guest_view="/data/local/tmp/zdesk-workspace-view-${fixture##*.}.xml"
    dump_ui() {
        timeout 8 "${adb[@]}" shell uiautomator dump "$guest_view" >/dev/null &&
            timeout 5 "${adb[@]}" exec-out cat "$guest_view" >"$fixture/view.xml" &&
            "${adb[@]}" shell rm "$guest_view"
    }
    tap_label() {
        local x y
        read -r x y < <(python - "$fixture/view.xml" "$1" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET
node = next(node for node in ET.parse(sys.argv[1]).iter("node")
            if sys.argv[2] in (node.get("text"), node.get("content-desc")))
x1, y1, x2, y2 = map(int, re.findall(r"\d+", node.get("bounds")))
print((x1 + x2) // 2, (y1 + y2) // 2)
PY
        )
        "${adb[@]}" shell input tap "$x" "$y"
    }
    wait_for_view() {
        local deadline=$((SECONDS + 20))
        while (( SECONDS < deadline )); do
            if dump_ui && grep -Fq "$1" "$fixture/view.xml"; then return; fi
        done
        printf 'Workspace view timed out waiting for %s\n' "$1" >&2
        return 1
    }
    wait_for_picker_item() {
        local attribute=$1 window=$2 point x y start end deadline=$((SECONDS + 20))
        shift 2
        while (( SECONDS < deadline )); do
            if dump_ui && point="$(python - "$fixture/view.xml" "$attribute" "$window" "$@" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

path, attribute, window, *labels = sys.argv[1:]
labels = {label.casefold() for label in labels if label}
try:
    root = ET.parse(path)
except ET.ParseError:
    raise SystemExit(1)
parent = {child: node for node in root.iter() for child in node}

def within(node, container):
    while node is not None:
        if node.get("resource-id", "").endswith(f"/{container}"):
            return True
        node = parent.get(node)
    return False

for node in root.iter("node"):
    value = node.get(attribute, "").casefold()
    package = node.get("package", "")
    if value not in labels or node.get("enabled") != "true":
        continue
    if not window.startswith("workspace") and not package.endswith(".documentsui"):
        continue
    if window == "picker_root" and not within(node, "roots_list"):
        continue
    if window == "picker_entry" and not within(node, "dir_list"):
        continue
    if window.startswith("workspace") and package != "com.zerobits.zdesk":
        continue
    if window == "workspace_file":
        container = node
        while container is not None and container.get("content-desc") != "Files in current folder":
            container = parent.get(container)
        if container is None:
            continue
    if window == "picker_entry":
        card = node
        while card is not None and not card.get("resource-id", "").endswith("/item_root"):
            card = parent.get(card)
        if card is not None:
            node = card
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", node.get("bounds")))
    if x2 > x1 and y2 > y1:
        print((x1 + x2) // 2, (y1 + y2) // 2)
        break
else:
    raise SystemExit(1)
PY
            )"; then
                read -r x y <<<"$point"
                "${adb[@]}" shell input tap "$x" "$y"
                return
            fi
            if [[ "$window" == workspace_file ]] && point="$(python - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

for node in ET.parse(sys.argv[1]).iter("node"):
    if node.get("content-desc") == "Files in current folder" and node.get("scrollable") == "true":
        left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds")))
        print((left + right) // 2, (top + 4 * bottom) // 5, (4 * top + bottom) // 5)
        break
else:
    raise SystemExit(1)
PY
            )"; then
                read -r x start end <<<"$point"
                "${adb[@]}" shell input swipe "$x" "$start" "$x" "$end" 260
            fi
        done
        printf 'Workspace transfer UI timed out waiting for %s\n' "$*" >&2
        return 1
    }
    open_picker_folder() {
        local already_selected=false
        if dump_ui && python - "$fixture/view.xml" "$guest_folder" <<'PY'
import sys
import xml.etree.ElementTree as ET

path, folder = sys.argv[1:]
root = ET.parse(path).getroot()
if any(node.get("package") == "com.android.documentsui"
       and node.get("resource-id", "").endswith("/breadcrumb_text")
       and node.get("text") == folder for node in root.iter("node")):
    raise SystemExit(0)
raise SystemExit(1)
PY
        then
            already_selected=true
        fi
        if ! "$already_selected"; then
            wait_for_picker_item content-desc picker 'Show roots'
            if dump_ui &&
                ! grep -Fq "text=\"$storage_model\"" "$fixture/view.xml" &&
                ! grep -Fq 'text="Internal storage"' "$fixture/view.xml"; then
                local x start end
                read -r x start end < <(python - "$fixture/view.xml" <<'PYUI'
import re
import sys
import xml.etree.ElementTree as ET

roots = next(node for node in ET.parse(sys.argv[1]).iter("node")
             if node.get("resource-id", "").endswith("/roots_list"))
left, top, right, bottom = map(int, re.findall(r"\d+", roots.attrib["bounds"]))
print((left + right) // 2, (top + 4 * bottom) // 5, (4 * top + bottom) // 5)
PYUI
                )
                "${adb[@]}" shell input swipe "$x" "$start" "$x" "$end" 280
            fi
            wait_for_picker_item text picker_root "$storage_model" 'Internal storage'
            wait_for_picker_item text picker_entry Documents
            wait_for_picker_item text picker_entry "$guest_folder"
        fi
    }
    cleanup_guest_transfer() {
        if "$picker_requested"; then
            for _ in {1..6}; do
                if ! timeout 4 "${adb[@]}" shell dumpsys activity activities |
                    grep -E 'topResumedActivity=.* [^ ]+\.documentsui/\.picker\.PickActivity' >/dev/null; then break; fi
                timeout 3 "${adb[@]}" shell input keyevent KEYCODE_BACK || break
            done
            if timeout 4 "${adb[@]}" shell dumpsys activity activities |
                grep -E 'topResumedActivity=.* [^ ]+\.documentsui/\.picker\.PickActivity' >/dev/null; then
                timeout 3 "${adb[@]}" shell input keyevent KEYCODE_HOME || true
            fi
        fi
        cleanup
        timeout 5 "${adb[@]}" shell rm -f "$guest_directory/$upload_name" "$guest_directory/$download_name" "$guest_view" >/dev/null 2>&1 || true
        timeout 5 "${adb[@]}" shell rmdir "$guest_directory" >/dev/null 2>&1 || true
    }
    exercise_picker_transfer() {
        picker_requested=true
        wait_for_picker_item text workspace Upload
        open_picker_folder
        wait_for_picker_item text picker_entry "$upload_name"
        local deadline=$((SECONDS + 25))
        while (( SECONDS < deadline )); do
            if cmp -s "$fixture/upload-input" "$fixture/shared/$upload_name"; then break; fi
            sleep 0.1
        done
        cmp "$fixture/upload-input" "$fixture/shared/$upload_name"
        picker_requested=false
        wait_for_view 'Upload verified and saved.'

        wait_for_picker_item text workspace_file "$download_name"
        picker_requested=true
        wait_for_picker_item text workspace Download
        open_picker_folder
        wait_for_picker_item text picker 'Use this folder'
        dump_ui
        grep -Fq "$guest_folder" "$fixture/view.xml"
        wait_for_picker_item text picker Allow
        deadline=$((SECONDS + 25))
        while (( SECONDS < deadline )); do
            if timeout 5 "${adb[@]}" exec-out cat "$guest_directory/$download_name" >"$fixture/download-output" 2>/dev/null &&
                cmp -s "$fixture/shared/$download_name" "$fixture/download-output"; then break; fi
            sleep 0.1
        done
        cmp "$fixture/shared/$download_name" "$fixture/download-output"
        picker_requested=false
        wait_for_view 'Download verified and saved.'
        printf 'Waydroid Android document picker uploaded and downloaded files with matching bytes\n'
    }
    if [[ "${ZDESK_TEST_WORKSPACE_TRANSFER:-0}" == 1 ]]; then
        guest_folder="00-zdesk-saf-${fixture##*.}"
        guest_directory="/sdcard/Documents/$guest_folder"
        upload_name=workspace-upload.bin
        download_name=workspace-download.bin
        picker_requested=false
        storage_model="$("${adb[@]}" shell getprop ro.product.model | tr -d '\r')"
        "${adb[@]}" shell mkdir "$guest_directory"
        trap cleanup_guest_transfer EXIT
        python - "$fixture/upload-input" "$fixture/shared/$download_name" <<'PY'
from hashlib import sha256
from pathlib import Path
import sys

for label, path in zip((b"zdesk-saf-upload", b"zdesk-saf-download"), sys.argv[1:]):
    Path(path).write_bytes(b"".join(sha256(label + chunk.to_bytes(2, "big")).digest() for chunk in range(750)))
PY
        "${adb[@]}" push "$fixture/upload-input" "$guest_directory/$upload_name" >/dev/null
    fi
    "${adb[@]}" shell am start -S -W -f 0x10008000 -n "$activity" -a "$package.DEBUG_WORKSPACE" \
        --es address "$address" --es hostCertificate "$(cat "$fixture/host.cert")" >/dev/null
    wait_for_view 'LAN · No video'
    wait_for_view 'GiB'
    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-workspace.png"
    fi
    for _ in {1..6}; do
        if grep -Fq 'text="Read processes"' "$fixture/view.xml"; then break; fi
        read -r x start end < <(python - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

root = ET.parse(sys.argv[1])
area = next(node for node in root.iter("node") if node.get("scrollable") == "true")
left, top, right, bottom = map(int, re.findall(r"\d+", area.get("bounds")))
print((left + right) // 2, (top + 4 * bottom) // 5, (3 * top + bottom) // 4)
PY
        )
        "${adb[@]}" shell input swipe "$x" "$start" "$x" "$end" 360
        dump_ui
    done
    grep -Fq 'text="Read processes"' "$fixture/view.xml"
    tap_label 'Read processes'
    wait_for_view 'Refresh processes'
    ! grep -Fq 'The host could not provide a process list' "$fixture/view.xml"
    tap_label Files
    wait_for_view 'demo.txt'
    ! grep -q 'outside-link' "$fixture/view.xml"
    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-workspace-files.png"
    fi
    if [[ "${ZDESK_TEST_WORKSPACE_TRANSFER:-0}" == 1 ]]; then
        exercise_picker_transfer
    fi
    tap_label Terminal
    dump_ui
    tap_label 'Open terminal'
    dump_ui
    tap_label 'Show keyboard'
    "${adb[@]}" shell "input text 'echo%sZDESK-WORKSPACE\$((80+1))'"
    "${adb[@]}" shell input keyevent KEYCODE_ENTER
    if "${adb[@]}" shell dumpsys input_method | grep -F 'mInputShown=true' >/dev/null; then
        "${adb[@]}" shell input keyevent KEYCODE_BACK
    fi
    wait_for_view 'ZDESK-WORKSPACE81'

    if [[ -n "${ZDESK_TEST_ARTIFACTS:-}" ]]; then
        mkdir -p "$ZDESK_TEST_ARTIFACTS"
        "${adb[@]}" exec-out screencap -p >"$ZDESK_TEST_ARTIFACTS/waydroid-workspace-terminal.png"
    fi
    pid="$("${adb[@]}" shell pidof "$package" | tr -d '\r')"
    "${adb[@]}" logcat -d --pid="$pid" -s ZDesk:I >"$fixture/client.log"
    ! grep -q 'Surface rendering' "$fixture/client.log"
    "${adb[@]}" shell input keyevent KEYCODE_HOME
    printf 'Waydroid displayed metrics, rooted files and real terminal output without video\n'
fi
grep -q 'Zero Video session opened' "$fixture/host.log"
! grep -q 'capture running' "$fixture/host.log"
