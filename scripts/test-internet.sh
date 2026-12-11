#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
mode="${1:-direct}"
case "$mode" in direct|relay) ;; *) printf 'Usage: %s [direct|relay]\n' "$0" >&2; exit 2 ;; esac
if [[ "${ZDESK_INTERNET_WORKSPACE:-0}" == 1 && -n "${ZDESK_INTERNET_QT:-}" ]]; then
    printf 'Choose either the workspace or the Qt desktop fixture\n' >&2
    exit 2
fi
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --workspace --locked
fi
export NO_COLOR=1
export ZDESK_TEST_DISPLAY="${ZDESK_TEST_DISPLAY:-:168}"
stage="$(mktemp -d /tmp/zdesk-internet.XXXXXXXX)"
trap 'rm -rf -- "$stage"' EXIT
chmod 755 "$stage"
mkdir -p "$stage"/{target/debug,scripts/lib}
cp target/debug/{zdesk-client,zdesk-host,zdesk-signaling} "$stage/target/debug/"
cp scripts/lib/isolated-x11.sh "$stage/scripts/lib/"
cp scripts/lib/{internet-fixture.py,internet-netns.sh} "$stage/scripts/lib/"
if [[ -n "${ZDESK_INTERNET_QT:-}" ]]; then
    cp -- "$ZDESK_INTERNET_QT" "$stage/zdesk-desktop"
    cp target/debug/libzdesk_client.so "$stage/"
    cp scripts/lib/internet-desktop.sh "$stage/scripts/lib/"
    export ZDESK_INTERNET_QT="$stage/zdesk-desktop"
fi
if [[ "${ZDESK_INTERNET_WORKSPACE:-0}" != 1 && -n "${ZDESK_TEST_SYSROOT:-}" ]]; then
    cp -a -- "$ZDESK_TEST_SYSROOT" "$stage/sysroot"
    export ZDESK_TEST_SYSROOT="$stage/sysroot"
fi
turnserver="$(command -v "${ZDESK_TEST_TURNSERVER:-turnserver}")"
cp -- "$turnserver" "$stage/turnserver"
export ZDESK_TEST_TURNSERVER="$stage/turnserver"
if [[ -n "${ZDESK_TEST_TURN_LIBS:-}" ]]; then
    cp -a -- "$ZDESK_TEST_TURN_LIBS" "$stage/turn-libs"
    export ZDESK_TEST_TURN_LIBS="$stage/turn-libs"
else
    export ZDESK_TEST_TURN_LIBS=
fi
cd "$stage"
unshare --map-auto --map-root-user --user --mount --net -- bash scripts/lib/internet-netns.sh "$mode"
