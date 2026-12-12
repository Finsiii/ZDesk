#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")"
moddir="$PWD"
output="../.."/target/tsnet
mkdir -p "$output"
output="$(cd "$output" && pwd)"
./build.sh "$output/libzdesk_tsnet.so"
"${GO:-go}" build -mod=readonly -p "${GO_JOBS:-2}" -tags ts_omit_logtail -o "$output/zdesk-tsnet-fixture" ./cmd/fixture

unshare --map-root-user --user --net -- sh -eu -c '
    ip link set lo up
    ip link add lab-peer type veth peer name lab-return
    ip address add 192.0.2.1/30 dev lab-peer
    ip link set lab-peer up
    ip link set lab-return up
    for relay in false true; do
        timeout 50 env -i PATH="$PATH" ZDESK_TSNET_TEST_NAMESPACE=1 TS_DEBUG_ALWAYS_USE_DERP="$relay" \
            python3 "$1/test_bridge.py" "$2/zdesk-tsnet-fixture" "$2/libzdesk_tsnet.so"
    done
' sh "$moddir" "$output"
