#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --locked -p zdesk-host-linux -p zdesk-client
fi
stage="$(mktemp -d /tmp/zdesk-netem.XXXXXXXX)"
trap 'rm -rf -- "$stage"' EXIT
chmod a+rx "$stage"
mkdir -p "$stage"/{target/debug,scripts/lib}
cp target/debug/{zdesk-client,zdesk-host} "$stage/target/debug/"
cp scripts/test-linux-lan.sh "$stage/scripts/"
cp scripts/lib/isolated-x11.sh "$stage/scripts/lib/"
if [[ -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    cp -a "$ZDESK_TEST_SYSROOT" "$stage/sysroot"
    export ZDESK_TEST_SYSROOT="$stage/sysroot"
fi
export ZDESK_SKIP_BUILD=1
export ZDESK_TEST_DISPLAY="${ZDESK_TEST_DISPLAY:-:130}"
export ZDESK_TEST_FRAMES="${ZDESK_TEST_FRAMES:-120}"
unshare --map-auto --map-root-user --user --net -- bash -ec '
    ip link set lo up
    tc qdisc add dev lo root netem delay "$2" "$3" loss "$4"
    tc qdisc show dev lo
    cd "$1"
    setpriv --reuid 1 --regid 1 --clear-groups -- scripts/test-linux-lan.sh
' zdesk "$stage" "${ZDESK_NETEM_DELAY:-20ms}" "${ZDESK_NETEM_JITTER:-4ms}" "${ZDESK_NETEM_LOSS:-0.5%}"
