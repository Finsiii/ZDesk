#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
source scripts/lib/isolated-x11.sh
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --locked -p zdesk-host-linux -p zdesk-client
fi
fixture_start
if [[ "${ZDESK_TEST_WORKLOAD:-static}" == motion ]]; then
    gst-launch-1.0 -q videotestsrc is-live=true pattern=snow \
        ! video/x-raw,width=320,height=240,framerate=30/1 ! ximagesink sync=false \
        >"$fixture/motion.log" 2>&1 &
    fixture_workload=$!
    if ! timeout 5 xdotool search --sync --onlyvisible --name 'gst-launch' >/dev/null; then
        cat "$fixture/motion.log" >&2
        exit 1
    fi
    # Keep the centered input target above the motion window.
    xdotool windowraise "$window" windowfocus "$window"
fi
target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
fixture_serve 127.0.0.1
awk '/^Pss:/ {printf "idle_pss_kib=%s\n", $2}' "/proc/$fixture_host/smaps_rollup"
if [[ "${ZDESK_MEASURE_HOST:-0}" = 1 ]]; then
    before_ticks="$(awk '{print $14+$15}' "/proc/$fixture_host/stat")"
    before_time="$(awk '{print $1}' /proc/uptime)"
    (
        while kill -0 "$fixture_host" 2>/dev/null; do
            awk '/^Pss:/ {print $2}' "/proc/$fixture_host/smaps_rollup" >>"$fixture/pss"
            sleep 0.5
        done
    ) &
    fixture_observer=$!
fi
for ((iteration=0; iteration<${ZDESK_TEST_ITERATIONS:-1}; iteration++)); do
    if [[ -n "${ZDESK_TEST_SECONDS:-}" ]]; then
        limit=(--seconds "$ZDESK_TEST_SECONDS")
    else
        limit=(--frames "${ZDESK_TEST_FRAMES:-60}")
    fi
    if ! target/debug/zdesk-client test --address "$fixture_address" --identity "$fixture/client.key" --host-cert "$fixture/host.cert" \
        "${limit[@]}" --h264 "$fixture/desktop.h264" --exercise-input; then
        cat "$fixture/host.log"
        exit 1
    fi
    grep -qx a "$fixture/received"
    xdotool getmouselocation --shell | grep -qx "X=$((fixture_width / 2))"
    xdotool getmouselocation --shell | grep -qx "Y=$((fixture_height / 2))"
    rm "$fixture/received"
    for _ in {1..50}; do
        count="$(grep -c 'session resources released' "$fixture/host.log" || true)"
        if (( count > iteration )); then break; fi
        sleep 0.1
    done
done
if [[ "${ZDESK_MEASURE_HOST:-0}" = 1 ]]; then
    after_ticks="$(awk '{print $14+$15}' "/proc/$fixture_host/stat")"
    after_time="$(awk '{print $1}' /proc/uptime)"
    kill "$fixture_observer"
    wait "$fixture_observer" 2>/dev/null || true
    fixture_observer=
    awk -v before="$before_ticks" -v after="$after_ticks" -v seconds="$after_time" -v started="$before_time" \
        -v hz="$(getconf CLK_TCK)" -v cpus="$(nproc)" \
        'BEGIN {printf "host_mean_cpu_total_pct=%.2f logical_cpus=%d\n", 100*(after-before)/(seconds-started)/hz/cpus, cpus}'
    awk '$1 > peak {peak=$1} END {printf "host_peak_sampled_pss_kib=%d\n", peak}' "$fixture/pss"
fi
gst-launch-1.0 -q filesrc location="$fixture/desktop.h264" ! h264parse ! avdec_h264 ! fakesink
awk '/^Pss:/ {printf "post_session_pss_kib=%s\n", $2}' "/proc/$fixture_host/smaps_rollup"
grep -E 'capture running|session resources released' "$fixture/host.log"
