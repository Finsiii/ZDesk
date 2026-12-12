#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
${GO:-go} test -mod=readonly -p "${GO_JOBS:-2}" -c -o "$tmp/tsnet.test"

unshare --map-root-user --user --net -- sh -eu -c '
    ip link set lo up
    ip link add lab-peer type veth peer name lab-return
    ip address add 192.0.2.1/30 dev lab-peer
    ip link set lab-peer up
    ip link set lab-return up

    for mode in native direct derp; do
        force=false
        if [ "$mode" = derp ]; then
            force=true
        fi
        env -i PATH="$PATH" TMPDIR="$1" ZDESK_TSNET_LAB_PATH="$mode" TS_DEBUG_ALWAYS_USE_DERP="$force" \
            "$1/tsnet.test" -test.run "^TestUDPPaths$" -test.v -test.timeout=60s
    done
' sh "$tmp"
