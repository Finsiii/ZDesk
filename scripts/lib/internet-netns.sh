#!/usr/bin/env bash
set -Eeuo pipefail
mode=$1
workspace="${ZDESK_INTERNET_WORKSPACE:-0}"
source scripts/lib/isolated-x11.sh
owned=()
cleanup() {
    for ((index=${#owned[@]}-1; index>=0; index--)); do
        kill "${owned[index]}" 2>/dev/null || true
        wait "${owned[index]}" 2>/dev/null || true
    done
    fixture_cleanup
}
trap cleanup EXIT

namespace() {
    local result=$1 process
    unshare --net -- sleep infinity &
    process=$!
    owned+=("$process")
    local parent
    parent="$(readlink /proc/self/ns/net)"
    for _ in {1..50}; do
        if [[ "$(readlink "/proc/$process/ns/net" 2>/dev/null || true)" != "$parent" &&
              -r "/proc/$process/ns/net" ]]; then
            printf -v "$result" %s "$process"
            nsenter -t "$process" -n -- ip link set lo up
            return
        fi
        sleep 0.05
    done
    return 1
}

in_ns() {
    nsenter -t "$1" -n -- "${@:2}"
}

run_user() {
    exec setpriv --reuid 1 --regid 1 --clear-groups -- "$@"
}

endpoint() {
    local peer=$1 gateway=$2 index=$3
    ip link add "wan$index" type veth peer name external netns "$gateway"
    ip address add "10.89.1$index.1/24" dev "wan$index"
    ip link set "wan$index" up
    in_ns "$gateway" ip address add "10.89.1$index.2/24" dev external
    in_ns "$gateway" ip link set external up
    in_ns "$gateway" ip route add default via "10.89.1$index.1"
    in_ns "$gateway" ip link add internal type veth peer name uplink netns "$peer"
    in_ns "$gateway" ip address add "10.89.$index.1/24" dev internal
    in_ns "$gateway" ip link set internal up
    in_ns "$peer" ip addr add "10.89.$index.2/24" dev uplink
    in_ns "$peer" ip link set uplink up
    in_ns "$peer" ip route add default via "10.89.$index.1"
    in_ns "$gateway" sysctl -qw net.ipv4.ip_forward=1
    in_ns "$gateway" nft -f - <<RULES
table ip fixture {
    chain ingress {
        type nat hook prerouting priority dstnat;
        iifname "external" ip daddr 10.89.1$index.2 ip protocol udp dnat to 10.89.$index.2
    }
    chain egress {
        type nat hook postrouting priority srcnat;
        oifname "external" ip saddr 10.89.$index.2 snat to 10.89.1$index.2
    }
}
RULES
}

wait_log() {
    local path=$1 marker=$2
    for _ in {1..100}; do
        if [[ -f "$path" ]] && grep -q "$marker" "$path"; then return; fi
        sleep 0.1
    done
    cat "$path"
    return 1
}

if [[ "$workspace" == 1 ]]; then
    unset DISPLAY WAYLAND_DISPLAY XAUTHORITY
    target/debug/zdesk-host identity "$fixture/host.key" >"$fixture/host.cert"
else
    fixture_start
fi
ip link set lo up
ip address add 10.89.99.1/32 dev lo
sysctl -qw net.ipv4.ip_forward=1
namespace host_ns
namespace host_router
namespace client_ns
namespace client_router
endpoint "$host_ns" "$host_router" 1
endpoint "$client_ns" "$client_router" 2
if [[ "$mode" == relay ]]; then
    nft -f - <<'RULES'
table ip fixture {
    chain forwarding {
        type filter hook forward priority filter; policy drop;
    }
}
RULES
fi
in_ns "$host_ns" ip route get 10.89.99.1
in_ns "$client_ns" ip route get 10.89.99.1

keydir="$(mktemp -d "$fixture/keys.XXXXXX")"
target/debug/zdesk-client identity "$keydir/client.key" >"$keydir/client.cert"
target/debug/zdesk-client identity "$keydir/signal.key" >"$keydir/signal.cert"
cp "$fixture/host.cert" "$keydir/"
python scripts/lib/internet-fixture.py "$keydir" 10.89.99.1 10.89.12.2 10.89.11.2
chown 1:1 "$fixture" "$fixture/host.key"
if [[ "$workspace" != 1 ]]; then chown 1:1 "$XAUTHORITY"; fi
chown -R 1:1 "$keydir"

trap 'printf "Internet %s test failed at line %s\n" "$mode" "$LINENO"; tail -35 "$fixture/signal.log" "$fixture/host.log" "$fixture/client.log" 2>/dev/null || true' ERR
run_user target/debug/zdesk-signaling --bind 10.89.99.1:47951 --identity "$keydir/signal.key" \
    --routes "$keydir/routes.json" >"$fixture/signal.log" 2>&1 &
signaling_pid=$!
owned+=("$signaling_pid")
wait_log "$fixture/signal.log" 'rendezvous listening'
run_user env "LD_LIBRARY_PATH=$ZDESK_TEST_TURN_LIBS${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    "$ZDESK_TEST_TURNSERVER" -c "$keydir/turn.conf" >"$fixture/turn.log" 2>&1 &
owned+=("$!")
wait_log "$fixture/turn.log" 'Relay ports initialization done'
if [[ "$workspace" == 1 ]]; then
    host_args=(--metrics "$keydir/client.cert")
else
    host_args=(--controller "$keydir/client.cert" --x11-display "$DISPLAY" --width 960 --height 540
        --encoder software --profile "${ZDESK_TEST_PROFILE:-fixed}")
fi
nsenter -t "$host_ns" -n -- setpriv --reuid 1 --regid 1 --clear-groups target/debug/zdesk-host serve \
    --rendezvous 10.89.99.1:47951 --internet-profile "$keydir/host.json" --identity "$fixture/host.key" \
    "${host_args[@]}" >"$fixture/host.log" 2>&1 &
owned+=("$!")
wait_log "$fixture/host.log" 'rendezvous registered'

client=(nsenter -t "$client_ns" -n -- setpriv --reuid 1 --regid 1 --clear-groups target/debug/zdesk-client)
client_args=(--address 10.89.99.1:47951 --identity "$keydir/client.key" --host-cert "$keydir/client.json")
if [[ "$workspace" == 1 ]]; then
    revoked_client=("${client[@]}" workspace "${client_args[@]}" --request '{"op":"metrics"}')
else
    revoked_client=("${client[@]}" test "${client_args[@]}" --frames 1)
fi

revoke_route() {
    setpriv --reuid 1 --regid 1 --clear-groups python - "$keydir/routes.json" <<'PY'
import json
from pathlib import Path
import sys

path = Path(sys.argv[1])
routes = json.loads(path.read_text())
routes[0]["clients"] = []
replacement = path.with_suffix(".next")
replacement.write_text(json.dumps(routes))
replacement.replace(path)
PY
    kill -HUP "$signaling_pid"
    wait_log "$fixture/signal.log" 'routes reloaded'
    if "${revoked_client[@]}" >"$fixture/revoked.log" 2>&1; then
        printf 'Revoked route unexpectedly admitted the client\n' >&2
        return 1
    fi
    printf 'Rendezvous denied the revoked client after route reload\n'
}

if [[ "$workspace" == 1 ]]; then
    workspace_client=("${client[@]}" workspace "${client_args[@]}" --request '{"op":"metrics"}')
    if [[ "${ZDESK_INTERNET_REVOKE:-0}" == 1 ]]; then
        timeout 25s "${workspace_client[@]}" --hold >"$fixture/client.log" 2>&1 &
        workspace_pid=$!
        owned+=("$workspace_pid")
        wait_log "$fixture/client.log" '"memory_total_kib"'
        kill -0 "$workspace_pid"
        revoke_route
        outcome=0
        wait "$workspace_pid" || outcome=$?
        if [[ "$outcome" == 0 || "$outcome" == 124 ]]; then
            printf 'Active workspace client exited unexpectedly with status %s\n' "$outcome" >&2
            exit 1
        fi
        grep -Eq 'workspace (signaling lease closed|peer disconnected|channel closed)' "$fixture/client.log"
        printf 'Revocation closed the active Zero Video session\n'
    else
        timeout 25s "${workspace_client[@]}" | tee "$fixture/client.log"
    fi
    python - "$fixture/client.log" <<'PY'
import json
from pathlib import Path
import sys

reply = json.loads(Path(sys.argv[1]).read_text().splitlines()[0])
assert reply["ok"] is True and reply["memory_total_kib"] > 0, reply
PY
    grep 'Zero Video session opened' "$fixture/host.log" | grep -qi "path=$mode"
    wait_log "$fixture/host.log" 'Zero Video session closed'
    if grep -E 'capture running|opening authorized desktop session' "$fixture/host.log"; then
        printf 'Workspace host unexpectedly started desktop capture\n' >&2
        exit 1
    fi
    printf 'Zero Video %s delivered host metrics across two isolated NATs\n' "$mode"
    exit 0
fi

if [[ -n "${ZDESK_INTERNET_QT:-}" ]]; then
    source scripts/lib/internet-desktop.sh
    desktop_session
    wait_log "$fixture/host.log" 'session resources released'
    printf 'Linux Qt %s video and input passed across two isolated NATs\n' "$mode"
    exit 0
fi
if [[ "${ZDESK_TEST_NETWORK_BUDGET:-0}" == 1 ]]; then
    "${client[@]}" test "${client_args[@]}" --seconds 22 --exercise-input --h264 "$keydir/desktop.h264" \
        >"$fixture/client.log" 2>&1 &
    video_pid=$!
    owned+=("$video_pid")
    wait_log "$fixture/received" '^a$'
    gst-launch-1.0 -q videotestsrc is-live=true pattern=ball \
        ! video/x-raw,width=640,height=360,framerate=30/1 ! ximagesink >"$fixture/motion.log" 2>&1 &
    fixture_workload=$!
    in_ns "$client_router" tc qdisc add dev internal root netem loss 25%
    wait_log "$fixture/host.log" 'applied_kbps=2250'
    in_ns "$client_router" tc qdisc del dev internal root
    wait_log "$fixture/host.log" 'applied_kbps=3000'
    wait "$video_pid"
    grep 'updated streaming budget' "$fixture/host.log"
    cat "$fixture/client.log"
else
    "${client[@]}" test "${client_args[@]}" \
        --frames "${ZDESK_TEST_FRAMES:-60}" --exercise-input --h264 "$keydir/desktop.h264" | tee "$fixture/client.log"
fi
grep -qi "path=$mode" "$fixture/client.log"
grep -qx a "$fixture/received"
gst-launch-1.0 -q filesrc location="$keydir/desktop.h264" ! h264parse ! avdec_h264 ! fakesink
wait_log "$fixture/host.log" 'session resources released'
if [[ "${ZDESK_INTERNET_REVOKE:-0}" == 1 ]]; then revoke_route; fi
printf 'Internet %s delivered video and input across two isolated NATs\n' "$mode"
