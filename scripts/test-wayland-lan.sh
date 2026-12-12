#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if [[ "${1:-}" != "--inside-session" ]]; then
    if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
        cargo build --locked -p zdesk-host-linux -p zdesk-client
    fi
    exec dbus-run-session -- "$0" --inside-session
fi

fixture="$(mktemp -d)"
pids=()
cleanup() {
    for ((index=${#pids[@]} - 1; index >= 0; index--)); do
        kill "${pids[index]}" 2>/dev/null || true
        wait "${pids[index]}" 2>/dev/null || true
    done
    if mountpoint -q "$fixture/runtime/doc"; then fusermount3 -u "$fixture/runtime/doc"; fi
    rm -rf -- "$fixture"
}
trap cleanup EXIT
export NO_COLOR=1
export XDG_RUNTIME_DIR="$fixture/runtime"
export XDG_CONFIG_HOME="$fixture/config"
export XDG_CURRENT_DESKTOP=sway XDG_SESSION_TYPE=wayland
unset DISPLAY SWAYSOCK WAYLAND_DISPLAY
mkdir -m 700 "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME"
mkdir -p "$XDG_CONFIG_HOME"/{xdg-desktop-portal,xdg-desktop-portal-wlr}

if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    export PATH="$ZDESK_TEST_SYSROOT/usr/bin:$PATH"
    export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export GST_PLUGIN_PATH_1_0="$ZDESK_TEST_SYSROOT/usr/lib/gstreamer-1.0"
    export GST_REGISTRY_1_0="$fixture/gst-registry.bin"
    export XDG_DATA_DIRS="$ZDESK_TEST_SYSROOT/usr/share:/usr/share"
    wlr_portal="$ZDESK_TEST_SYSROOT/usr/lib/xdg-desktop-portal-wlr"
else
    wlr_portal=/usr/lib/xdg-desktop-portal-wlr
fi
printf '[preferred]\ndefault=wlr\norg.freedesktop.impl.portal.ScreenCast=wlr\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf"
printf '[screencast]\nchooser_type=none\noutput_name=HEADLESS-1\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal-wlr/config"
printf 'xwayland disable\noutput HEADLESS-1 mode 960x540@30Hz\n' >"$fixture/sway.conf"
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 WLR_HEADLESS_OUTPUTS=1 \
    "${ZDESK_TEST_SWAY:-sway}" --config "$fixture/sway.conf" >"$fixture/sway.log" 2>&1 &
pids+=("$!")
for _ in {1..60}; do
    socket="$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -print -quit)"
    if [[ -n "$socket" ]]; then break; fi
    if ! kill -0 "${pids[0]}" 2>/dev/null; then cat "$fixture/sway.log"; exit 1; fi
    sleep 0.1
done
test -n "$socket"
export WAYLAND_DISPLAY="${socket##*/}"
dbus-update-activation-environment XDG_RUNTIME_DIR XDG_CONFIG_HOME XDG_CURRENT_DESKTOP XDG_SESSION_TYPE WAYLAND_DISPLAY
pipewire >"$fixture/pipewire.log" 2>&1 &
pids+=("$!")
for _ in {1..50}; do
    if [[ -S "$XDG_RUNTIME_DIR/pipewire-0" ]]; then break; fi
    sleep 0.1
done
wireplumber --profile video-only >"$fixture/wireplumber.log" 2>&1 &
pids+=("$!")
"${ZDESK_TEST_WLR_PORTAL:-$wlr_portal}" --loglevel "${ZDESK_TEST_PORTAL_LOGLEVEL:-WARN}" >"$fixture/wlr-portal.log" 2>&1 &
pids+=("$!")
/usr/lib/xdg-desktop-portal --replace >"$fixture/portal.log" 2>&1 &
pids+=("$!")
foot --title "ZDesk Wayland fixture" -- sh -c 'printf "ZDesk isolated Wayland desktop\n"; exec sh' >"$fixture/foot.log" 2>&1 &
pids+=("$!")
target/debug/zdesk-host identity "$fixture/host.key" >"$fixture/host.cert"
target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
target/debug/zdesk-host serve --bind 127.0.0.1:0 --identity "$fixture/host.key" --viewer "$fixture/client.cert" \
    --wayland --width 960 --height 540 --fps 30 --encoder software \
    --profile "${ZDESK_TEST_PROFILE:-fixed}" >"$fixture/host.log" 2>&1 &
pids+=("$!")
for _ in {1..90}; do
    address="$(sed -nE 's/.*address=(127\.0\.0\.1:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    if [[ -n "$address" ]]; then break; fi
    sleep 0.1
done
: "${address:?Wayland test listener missing}"
duration=(--frames "${ZDESK_TEST_FRAMES:-60}")
unlinks="${ZDESK_TEST_PIPEWIRE_UNLINK:-0}"
[[ "$unlinks" =~ ^[0-3]$ ]] || { printf 'Set ZDESK_TEST_PIPEWIRE_UNLINK to 0–3\n' >&2; exit 2; }
if (( unlinks > 0 )); then
    duration=(--seconds 12)
    (
        for ((attempt=1; attempt<=unlinks; attempt++)); do
            link=
            for _ in {1..40}; do
                if (( $(grep -c 'capture running' "$fixture/host.log") >= attempt )); then
                    link="$(timeout 2 pw-dump | jq -r '
                    [.[] | select(.type == "PipeWire:Interface:Node" and
                        (.info.props."application.name" == "ZDesk" or
                         (.info.props."node.name" | strings | contains("ZDesk")))) | .id] as $nodes
                    | first(.[] | select(.type == "PipeWire:Interface:Link" and
                        (.info."input-node-id" as $node | $nodes | index($node))) | .id)
                    ')"
                    if [[ -n "$link" ]]; then break; fi
                fi
                sleep .15
            done
            if [[ -z "$link" ]]; then
                printf 'No ZDesk capture link found for interruption %d\n' "$attempt" >&2
                exit 1
            fi
            pw-cli destroy "$link"
        done
    ) &
    pids+=("$!")
fi
if ! target/debug/zdesk-client test --address "$address" --identity "$fixture/client.key" --host-cert "$fixture/host.cert" \
    "${duration[@]}" --h264 "$fixture/desktop.h264" >"$fixture/received.log"; then
    for log in "$fixture"/*.log; do tail -50 "$log"; done
    exit 1
fi
if (( unlinks > 0 )); then
    wait "${pids[-1]}"
    unset 'pids[-1]'
    grep 'reopening the authorized PipeWire stream' "$fixture/host.log"
    test "$(grep -c 'capture running' "$fixture/host.log")" = "$((unlinks + 1))"
    test "$(grep -c 'WebRTC session established' "$fixture/host.log")" = 1
    frames="$(sed -nE 's/.* frames=([0-9]+).*/\1/p' "$fixture/received.log")"
    (( frames >= 5 ))
fi
grep 'control=false' "$fixture/received.log"
gst-launch-1.0 -q filesrc location="$fixture/desktop.h264" ! h264parse ! avdec_h264 ! fakesink
grep -E 'opening authorized|capture running' "$fixture/host.log"
