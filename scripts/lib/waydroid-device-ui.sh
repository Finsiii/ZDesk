read_ui() {
    "${adb[@]}" shell uiautomator dump "$guest_view" >/dev/null
    "${adb[@]}" exec-out cat "$guest_view" >"$fixture/view.xml"
    "${adb[@]}" shell rm "$guest_view"
}

tap_ui() {
    local x y point
    read_ui
    point="$(python - "$fixture/view.xml" "$@" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

filename, attribute, expected, *mode = sys.argv[1:]
root = ET.parse(filename)
for node in root.iter("node"):
    value = node.get(attribute, "")
    if value == expected or (mode == ["prefix"] and value.startswith(expected)):
        x1, y1, x2, y2 = map(int, re.findall(r"\d+", node.get("bounds")))
        print((x1 + x2) // 2, (y1 + y2) // 2)
        break
else:
    sys.exit(f"Waydroid control missing: {attribute}={expected!r}")
PY
    )" || return 1
    read -r x y <<<"$point"
    "${adb[@]}" shell input tap "$x" "$y"
}

scan_pairing_qr() {
    local file="$1" name="${1##*/}"
    "${adb[@]}" push "$file" "$qr_path" >/dev/null
    "${adb[@]}" shell am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d "file://$qr_path" >/dev/null
    tap_ui content-desc 'Add device'
    tap_ui text 'Scan QR image'
    if ! tap_ui text "$name" 2>/dev/null &&
        ! tap_ui content-desc "$name," prefix 2>/dev/null; then
        tap_ui content-desc 'Show roots'
        tap_ui text Downloads
        if ! tap_ui text "$name" 2>/dev/null; then tap_ui content-desc "$name," prefix; fi
    fi
}

close_pairing_picker() {
    if "${adb[@]}" shell dumpsys activity activities |
        grep -E 'topResumedActivity=.*\.documentsui/\.picker\.PickActivity' >/dev/null; then
        "${adb[@]}" shell am start -W -f 0x10008000 -n "$activity" >/dev/null
    fi
}

forget_paired_host() {
    local address="$1" x start end
    tap_ui text "$address"
    for _ in {1..4}; do
        if tap_ui text 'Forget device' 2>/dev/null; then
            tap_ui text Forget
            return
        fi
        read -r x start end < <(python - "$fixture/view.xml" <<'PY'
import re
import sys
import xml.etree.ElementTree as ET

area = next(node for node in ET.parse(sys.argv[1]).iter("node") if node.get("scrollable") == "true")
left, top, right, bottom = map(int, re.findall(r"\d+", area.get("bounds")))
print((left + right) // 2, (top + 4 * bottom) // 5, (4 * top + bottom) // 5)
PY
        )
        "${adb[@]}" shell input swipe "$x" "$start" "$x" "$end" 280
    done
    printf 'Could not forget the paired fixture at %s\n' "$address" >&2
    return 1
}
