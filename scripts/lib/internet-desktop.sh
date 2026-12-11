desktop_session() {
    local host_display="$DISPLAY" client_display="${ZDESK_INTERNET_QT_DISPLAY:-:172}" authority="$fixture/qt.auth"
    fixture_require_free_display "$client_display"
    touch "$authority"
    xauth -f "$authority" add "$client_display" MIT-MAGIC-COOKIE-1 "$(mcookie)"
    chown 1:1 "$authority"
    Xvfb "$client_display" -screen 0 1024x768x24 -nolisten tcp -auth "$authority" >"$fixture/qt-x.log" 2>&1 &
    local xserver=$!
    owned+=("$xserver")
    export DISPLAY="$client_display" XAUTHORITY="$authority" QT_QPA_PLATFORM=xcb
    fixture_wait_for_xserver "$xserver" "$client_display" "1024 768" "$fixture/qt-x.log"
    nsenter -t "$client_ns" -n -- setpriv --reuid 1 --regid 1 --clear-groups -- \
        env "LD_LIBRARY_PATH=$PWD${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" "XDG_DATA_HOME=$keydir" "XDG_CACHE_HOME=$keydir" \
        "$ZDESK_INTERNET_QT" --identity "$keydir/client.key" --host 10.89.99.1:47951 \
        --host-cert "$keydir/client.json" >"$fixture/client.log" 2>&1 &
    local desktop=$!
    owned+=("$desktop")
    local window
    if ! window="$(timeout 8 xdotool search --sync --onlyvisible --name '^ZDesk$' | head -1)"; then
        cat "$fixture/client.log" >&2
        return 1
    fi
    local rendered=false red green blue
    for _ in {1..12}; do
        kill -0 "$desktop"
        read -r red green blue _ < <(ffmpeg -hide_banner -loglevel error -f x11grab -framerate 1 \
            -video_size 2x2 -i "$client_display+205,237" -frames:v 1 -pix_fmt rgb24 -f rawvideo - | od -An -t u1)
        if (( red > 215 && green > 215 && blue > 215 )); then rendered=true; break; fi
    done
    "$rendered"
    xdotool windowfocus "$window"
    xdotool mousemove --window "$window" 470 344 click 1 key b Return
    wait_log "$fixture/received" '^b$'
    grep -qi "connection_type=$mode" "$fixture/host.log"
    DISPLAY="$host_display" XAUTHORITY="$fixture/xauth" xdotool getmouselocation --shell | grep -E '^(X|Y)='
    if [[ "${ZDESK_INTERNET_REVOKE:-0}" == 1 ]]; then
        revoke_route
        wait_log "$fixture/host.log" 'session resources released'
        if ! kill -0 "$desktop" 2>/dev/null; then
            cat "$fixture/client.log" >&2
            return 1
        fi
    fi
    local outcome=0
    if kill -0 "$desktop" 2>/dev/null; then kill "$desktop" 2>/dev/null || true; fi
    wait "$desktop" || outcome=$?
    if [[ "$outcome" != 0 && "$outcome" != 143 ]]; then
        cat "$fixture/client.log" >&2
        printf 'Qt client exited with status %s\n' "$outcome" >&2
        return 1
    fi
}
