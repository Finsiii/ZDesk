#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."

if [[ "${1:-}" != --inside ]]; then
    if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
        cargo build --workspace --locked
        integrations/tsnet/build.sh "$PWD/target/tsnet/libzdesk_tsnet.so"
        (
            cd integrations/tsnet
            "${GO:-go}" build -mod=readonly -p "${GO_JOBS:-2}" -tags ts_omit_logtail \
                -o ../../target/tsnet/zdesk-tsnet-fixture ./cmd/fixture
        )
    fi
    stage="$(mktemp -d)"
    trap 'rm -rf -- "$stage"' EXIT
    chmod 755 "$stage"
    mkdir -p "$stage"/{integrations/tsnet,scripts/lib,target/debug,target/tsnet}
    cp integrations/tsnet/test-sessions.sh "$stage/integrations/tsnet/"
    cp scripts/lib/isolated-x11.sh "$stage/scripts/lib/"
    cp target/debug/{zdesk-client,zdesk-host} "$stage/target/debug/"
    cp target/tsnet/{zdesk-tsnet-fixture,libzdesk_tsnet.so} "$stage/target/tsnet/"
    if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
        cp -a "$ZDESK_TEST_SYSROOT" "$stage/sysroot"
    fi
    cd "$stage"
    for relay in false true; do
        unshare --fork --kill-child --pid --map-auto --map-root-user --user --net -- bash -eu -c '
            ip link set lo up
            ip link add lab-peer type veth peer name lab-return
            ip address add 192.0.2.1/30 dev lab-peer
            ip link set lab-peer up
            ip link set lab-return up
            export TS_DEBUG_ALWAYS_USE_DERP="$1"
            if [[ -d sysroot ]]; then export ZDESK_TEST_SYSROOT="$PWD/sysroot"; fi
            if [[ "${ZDESK_TEST_ROUTE_RECOVERY:-0}" == 1 ]]; then
                ZDESK_ROUTE_TEST="$(mktemp -d)"
                export ZDESK_ROUTE_TEST
                chmod 777 "$ZDESK_ROUTE_TEST"
                ip route add default dev lab-peer
                setpriv --reuid 1 --regid 1 --clear-groups -- integrations/tsnet/test-sessions.sh --inside &
                child=$!
                trap '"'"'kill "$child" 2>/dev/null || true; rm -rf -- "$ZDESK_ROUTE_TEST"'"'"' EXIT
                for cycle in 1 2; do
                    for _ in {1..400}; do
                        if [[ -e "$ZDESK_ROUTE_TEST/ready-$cycle" ]]; then break; fi
                        kill -0 "$child" 2>/dev/null || break
                        sleep .1
                    done
                    [[ -e "$ZDESK_ROUTE_TEST/ready-$cycle" ]] || break
                    nft add table inet zdesk_fixture
                    nft "add chain inet zdesk_fixture output { type filter hook output priority 0; policy accept; }"
                    nft "add rule inet zdesk_fixture output meta l4proto { tcp, udp } drop"
                    ip link set lab-peer down
                    touch "$ZDESK_ROUTE_TEST/blocked-$cycle"
                    sleep 6
                    nft delete table inet zdesk_fixture
                    ip link set lab-peer up
                    ip route replace default dev lab-peer
                done
                wait "$child"
                exit
            fi
            exec setpriv --reuid 1 --regid 1 --clear-groups -- integrations/tsnet/test-sessions.sh --inside
        ' zdesk "$relay"
    done
    exit
fi

umask 077
export NO_COLOR=1
export ZDESK_TEST_DISPLAY="${ZDESK_TEST_DISPLAY:-:177}"
export ZDESK_TSNET_LIBRARY="$PWD/target/tsnet/libzdesk_tsnet.so"
source scripts/lib/isolated-x11.sh
coordinator=
held_client=
cleanup() {
    if [[ -n "$held_client" ]]; then kill "$held_client" 2>/dev/null || true; wait "$held_client" 2>/dev/null || true; fi
    if [[ -n "$fixture_host" ]]; then
        kill "$fixture_host" 2>/dev/null || true
        wait "$fixture_host" 2>/dev/null || true
        fixture_host=
    fi
    if [[ -n "$coordinator" ]]; then kill "$coordinator" 2>/dev/null || true; wait "$coordinator" 2>/dev/null || true; fi
    fixture_cleanup
}
trap cleanup EXIT
set -E
trap 'tail -30 "$fixture/host.log" 2>/dev/null || true' ERR
if [[ -z "${ZDESK_ROUTE_TEST:-}" ]]; then
    fixture_start
else
    target/debug/zdesk-host identity "$fixture/host.key" >"$fixture/host.cert"
fi
target/tsnet/zdesk-tsnet-fixture -config-dir "$fixture" >"$fixture/control.log" 2>&1 &
coordinator=$!
for _ in {1..100}; do
    if grep -q 'fixture ready' "$fixture/control.log"; then break; fi
    kill -0 "$coordinator"
    sleep 0.1
done
grep -q 'fixture ready' "$fixture/control.log"
python3 - "$fixture" <<'PY'
import json
import sys
from pathlib import Path

folder = Path(sys.argv[1])
for role in ("host", "client"):
    data = json.loads((folder / f"{role}.json").read_text())
    del data["state_dir"]
    (folder / role).mkdir()
    (folder / role / "tailscale.json").write_text(json.dumps(data))
    if role == "client":
        data["hostname"] = "zdesk-fixture-reconnect"
        (folder / "reconnect").mkdir()
        (folder / "reconnect" / "tailscale.json").write_text(json.dumps(data))
PY
target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
desktop=()
if [[ -z "${ZDESK_ROUTE_TEST:-}" ]]; then
    desktop=(--controller "$fixture/client.cert" --x11-display "$DISPLAY"
        --width "$fixture_width" --height "$fixture_height" --encoder software)
fi
HOME="$fixture" RUST_LOG=zdesk_host=debug target/debug/zdesk-host serve --tailscale-config "$fixture/host/tailscale.json" \
    --identity "$fixture/host.key" --metrics "$fixture/client.cert" --terminal "$fixture/client.cert" "${desktop[@]}" \
    >"$fixture/host.log" 2>&1 &
fixture_host=$!
address=
for _ in {1..180}; do
    address="$(sed -nE '/ZDesk Tailscale listener ready/s/.*address=([0-9.]+:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    if [[ -n "$address" ]]; then break; fi
    kill -0 "$fixture_host"
    sleep 0.1
done
: "${address:?No Tailscale listener}"
endpoint=(--address "$address" --identity "$fixture/client.key" --host-cert "$fixture/host.cert")
client=("${endpoint[@]}" --tailscale-config "$fixture/client/tailscale.json")
check_metrics() {
    timeout 40 target/debug/zdesk-client workspace "${endpoint[@]}" \
        --tailscale-config "${1:-$fixture/client/tailscale.json}" --request '{"op":"metrics"}' \
        | python3 -c 'import json,sys; report=json.load(sys.stdin); assert report["ok"] and report["memory_total_kib"] > 0'
}
check_terminal() {
    local polls=()
    for _ in {1..20}; do polls+=(--request '{"op":"terminal_poll"}'); done
    timeout 40 target/debug/zdesk-client workspace "${client[@]}" \
        --request '{"op":"terminal_open","rows":24,"cols":80,"shell":"sh"}' \
        --request '{"op":"terminal_send","text":"echo ZDESK-PTY-$((30+2))\n"}' \
        "${polls[@]}" \
        | python3 -c 'import json,sys; replies=[json.loads(s) for s in sys.stdin]; assert len(replies)==22 and all(r["ok"] for r in replies); assert any("ZDESK-PTY-32" in r["view"] for r in replies), "missing terminal output"'
}
check_terminal
grep -q 'Zero Video session opened path=Tailscale transport="tls_stream"' "$fixture/host.log"
if [[ -n "${ZDESK_ROUTE_TEST:-}" ]]; then
    check_metrics
    for cycle in 1 2; do
        touch "$ZDESK_ROUTE_TEST/ready-$cycle"
        for _ in {1..60}; do
            if [[ -e "$ZDESK_ROUTE_TEST/blocked-$cycle" ]]; then break; fi
            sleep .1
        done
        test -e "$ZDESK_ROUTE_TEST/blocked-$cycle"
        if timeout --foreground --kill-after=1s 2s target/debug/zdesk-client workspace "${client[@]}" --request '{"op":"metrics"}' \
            >"$fixture/interrupted-client.log" 2>&1; then
            printf 'Fixture traffic remained reachable during a simulated outage\n' >&2
            exit 1
        fi
        for _ in {1..240}; do
            if (( $(grep -c 'ZDesk Tailscale listener ready' "$fixture/host.log") >= cycle + 1 )); then break; fi
            kill -0 "$fixture_host"
            sleep .1
        done
        (( $(grep -c 'restarting the embedded Tailscale host transport' "$fixture/host.log") == cycle ))
        latest="$(sed -nE '/ZDesk Tailscale listener ready/s/.*address=([0-9.]+:[0-9]+).*/\1/p' "$fixture/host.log" | tail -1)"
        [[ "$latest" == "$address" ]]
        check_metrics
        printf 'Cycle %s rebuilt the host overlay and accepted the existing device grant\n' "$cycle"
    done
    exit
fi
timeout 40 target/debug/zdesk-client test "${client[@]}" --exercise-input --frames 30 \
    --h264 "$fixture/desktop.h264" | tee "$fixture/client.log"
grep -qx a "$fixture/received"
gst-launch-1.0 -q filesrc location="$fixture/desktop.h264" ! h264parse ! avdec_h264 ! fakesink
path=Direct
if [[ "$TS_DEBUG_ALWAYS_USE_DERP" == true ]]; then path=Derp; fi
grep -qx "tailscale_path=Some($path)" "$fixture/client.log"
target/debug/zdesk-client identity "$fixture/untrusted.key" > "$fixture/untrusted.cert"
opened="$(grep -c 'WebRTC session established' "$fixture/host.log")"
rejected="$(grep -c 'connection rejected' "$fixture/host.log" || true)"
if timeout 40 target/debug/zdesk-client test --address "$address" --identity "$fixture/untrusted.key" \
    --host-cert "$fixture/host.cert" --tailscale-config "$fixture/client/tailscale.json" \
    --frames 1 >"$fixture/untrusted.log" 2>&1; then
    printf 'Tailscale admitted a client without a ZDesk desktop grant\n' >&2
    exit 1
else
    status=$?
    if [[ "$status" != 1 ]]; then cat "$fixture/untrusted.log" >&2; exit "$status"; fi
fi
[[ "$(grep -c 'connection rejected' "$fixture/host.log" || true)" -gt "$rejected" ]]
[[ "$(grep -c 'WebRTC session established' "$fixture/host.log")" == "$opened" ]]
check_metrics
printf 'Embedded Tailscale %s delivered video, input and metrics and rejected an untrusted device\n' "$path"

captures="$(grep -c 'capture running' "$fixture/host.log")"
timeout 35 target/debug/zdesk-client test "${client[@]}" --frames 1 --hold-input >"$fixture/held.log" 2>&1 &
held_client=$!
for _ in {1..160}; do
    if (( $(grep -c 'capture running' "$fixture/host.log") > captures )); then break; fi
    kill -0 "$held_client"
    sleep .1
done
(( $(grep -c 'capture running' "$fixture/host.log") > captures ))
check_metrics "$fixture/reconnect/tailscale.json"
printf 'Embedded Tailscale %s replaced a held desktop session with workspace access for the same device\n' "$path"
