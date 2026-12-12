#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

mode="${1:-qt}"
case "$mode" in
    qt|waydroid|tailscale) ;;
    *) printf 'Usage: %s [qt [CLIENT]|waydroid SERIAL BRIDGE_IP|tailscale SERIAL]\n' "$0" >&2; exit 2 ;;
esac
if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    export GST_PLUGIN_PATH_1_0="$ZDESK_TEST_SYSROOT/usr/lib/gstreamer-1.0"
    export LD_LIBRARY_PATH="$ZDESK_TEST_SYSROOT/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi
gst-inspect-1.0 pulsesrc >/dev/null
gst-inspect-1.0 opusdec >/dev/null

fixture="$(mktemp -d)"
tone=
monitor=
capture_module=
playback_module=
cleanup() {
    for pid in "$monitor" "$tone"; do
        if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    done
    for module in "$playback_module" "$capture_module"; do
        if [[ -n "$module" ]]; then pactl unload-module "$module" || true; fi
    done
    rm -rf -- "$fixture"
}
trap cleanup EXIT
capture_sink="zdesk_capture_$$"
playback_sink="zdesk_playback_$$"
capture_module="$(pactl load-module module-null-sink sink_name="$capture_sink" channels=2 rate=48000)"
export ZDESK_TEST_AUDIO_SOURCE="$capture_sink.monitor"
gst-launch-1.0 -q audiotestsrc is-live=true wave=sine freq=437 volume=0.04 \
    ! audioconvert ! audioresample ! pulsesink device="$capture_sink" >"$fixture/tone.log" 2>&1 &
tone=$!

if [[ "$mode" == qt ]]; then
    playback_module="$(pactl load-module module-null-sink sink_name="$playback_sink" channels=2 rate=48000)"
    export PULSE_SINK="$playback_sink"
    export GST_PLUGIN_FEATURE_RANK=pulsesink:500
    export ZDESK_TEST_AUDIO_PCM_LOG="$fixture/playback.log"
    gst-launch-1.0 -m pulsesrc device="$playback_sink.monitor" \
        ! level interval=100000000 ! fakesink >"$fixture/playback.log" 2>&1 &
    monitor=$!
    if ! scripts/test-desktop-linux.sh "${2:-target/desktop/zdesk-desktop}"; then
        tail -20 "$fixture/playback.log" >&2
        exit 1
    fi
    printf 'Linux Qt emitted non-silent PCM into the isolated playback sink\n'
elif [[ "$mode" == waydroid ]]; then
    ZDESK_WAYDROID_MODE=lan scripts/test-waydroid.sh "${2:?Waydroid serial required}" "${3:?Bridge IP required}"
else
    integrations/tsnet/test-waydroid.sh "${2:?Android serial required}"
fi
