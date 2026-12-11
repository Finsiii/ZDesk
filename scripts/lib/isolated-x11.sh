fixture="$(mktemp -d)"
fixture_host=
fixture_terminal=
fixture_xserver=
fixture_observer=
fixture_workload=
fixture_width="${ZDESK_TEST_WIDTH:-960}"
fixture_height="${ZDESK_TEST_HEIGHT:-540}"

fixture_cleanup() {
    for pid in "$fixture_observer" "$fixture_host" "$fixture_workload" "$fixture_terminal" "$fixture_xserver"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -rf -- "$fixture"
}
trap fixture_cleanup EXIT

fixture_require_free_display() {
    local display="$1"
    [[ "$display" =~ ^:[0-9]+$ ]] || { printf 'Invalid isolated X11 display %s\n' "$display"; return 1; }
    local number="${display#:}"
    if [[ -e "/tmp/.X${number}-lock" || -S "/tmp/.X11-unix/X${number}" ]]; then
        printf 'X11 display %s is already in use\n' "$display"
        return 1
    fi
}

fixture_wait_for_xserver() {
    local pid="$1" display="$2" expected="$3" log="$4"
    local number="${display#:}" owner
    for _ in {1..50}; do
        if ! kill -0 "$pid" 2>/dev/null; then cat "$log"; return 1; fi
        if [[ -r "/tmp/.X${number}-lock" ]]; then
            read -r owner < "/tmp/.X${number}-lock"
            if [[ "$owner" != "$pid" ]]; then return 1; fi
            if [[ "$(xdotool getdisplaygeometry 2>/dev/null)" = "$expected" ]]; then return 0; fi
        fi
        sleep 0.1
    done
    cat "$log"
    return 1
}

fixture_start() {
    if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
        export PATH="$ZDESK_TEST_SYSROOT/usr/bin:$PATH"
        export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        export GST_PLUGIN_PATH_1_0="$ZDESK_TEST_SYSROOT/usr/lib/gstreamer-1.0"
        export GST_REGISTRY_1_0="$fixture/gst-registry.bin"
    fi
    export DISPLAY="${ZDESK_TEST_DISPLAY:-:129}"
    fixture_require_free_display "$DISPLAY"
    export XAUTHORITY="$fixture/xauth"
    touch "$XAUTHORITY"
    xauth add "$DISPLAY" MIT-MAGIC-COOKIE-1 "$(mcookie)"
    Xvfb "$DISPLAY" -screen 0 "${fixture_width}x${fixture_height}x24" -nolisten tcp -auth "$XAUTHORITY" >"$fixture/xvfb.log" 2>&1 &
    fixture_xserver=$!
    fixture_wait_for_xserver "$fixture_xserver" "$DISPLAY" "$fixture_width $fixture_height" "$fixture/xvfb.log"
    xterm -title 'ZDesk fixture' -geometry "65x18+$((fixture_width / 2 - 300))+$((fixture_height / 2 - 160))" -e bash -c '
        printf "ZDesk isolated test desktop\n"
        while IFS= read -r line; do printf "%s\n" "$line" >> "$1"; done
    ' zdesk "$fixture/received" &
    fixture_terminal=$!
    window="$(timeout 5 xdotool search --sync --onlyvisible --name '^ZDesk fixture$' | head -1)"
    xdotool windowfocus "$window"
    target/debug/zdesk-host identity "$fixture/host.key" >"$fixture/host.cert"
}

fixture_serve() {
    local audio=()
    if [[ -n "${ZDESK_TEST_AUDIO_SOURCE:-}" ]]; then
        audio=(--audio-source "$ZDESK_TEST_AUDIO_SOURCE" --audio-listener "$fixture/client.cert")
    fi
    target/debug/zdesk-host serve --bind "$1:0" --identity "$fixture/host.key" --controller "$fixture/client.cert" \
        --x11-display "$DISPLAY" --width "$fixture_width" --height "$fixture_height" --fps "${ZDESK_TEST_FPS:-30}" \
        --bitrate "${ZDESK_TEST_BITRATE:-3000}" --encoder "${ZDESK_TEST_ENCODER:-software}" \
        --profile "${ZDESK_TEST_PROFILE:-fixed}" \
        "${audio[@]}" >"$fixture/host.log" 2>&1 &
    fixture_host=$!
    for _ in {1..100}; do
        fixture_address="$(sed -nE 's/.*address=([0-9.]+:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
        if [[ -n "$fixture_address" ]]; then break; fi
        if ! kill -0 "$fixture_host" 2>/dev/null; then cat "$fixture/host.log"; return 1; fi
        sleep 0.1
    done
    : "${fixture_address:?Host listener missing}"
}
