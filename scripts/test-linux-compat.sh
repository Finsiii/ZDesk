#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
archive="$(realpath -- "${1:?Pass a Linux archive with its adjacent .sha256 file}")"
case "${2:?Select ubuntu or debian}" in
    ubuntu) image=ubuntu:24.04 ;;
    debian) image=debian:13-slim ;;
    *) printf 'Select ubuntu or debian.\n' >&2; exit 2 ;;
esac
(cd "$(dirname -- "$archive")" && sha256sum --check "$(basename -- "$archive").sha256")
stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
chmod 755 "$stage"
mkdir -p "$stage"/{bundle,scripts/lib,target/debug}
tar -xzf "$archive" -C "$stage/bundle"
cp scripts/{test-workspace.sh,test-desktop-handoff.sh} "$stage/scripts/"
cp scripts/lib/isolated-x11.sh "$stage/scripts/lib/"
ln -s ../../bundle/bin/zdesk-host "$stage/target/debug/zdesk-host"
ln -s ../../bundle/bin/zdesk-client "$stage/target/debug/zdesk-client"

docker run --rm -i --mount "type=bind,source=$stage,target=/fixture,readonly" "$image" bash -se <<'CONTAINER'
export DEBIAN_FRONTEND=noninteractive
apt-get -qq update
apt-get -qq install -y --no-install-recommends \
    gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav xvfb \
    xauth xterm xdotool jq python-is-python3 fonts-dejavu-core >/tmp/fixture-packages.log
useradd --create-home --shell /bin/sh zdesk-fixture
. /etc/os-release
printf '%s (%s)\n' "$PRETTY_NAME" "$(uname -m)"
cd /fixture
bundle/bin/zdesk-host --version
runuser -u zdesk-fixture -- bash scripts/test-workspace.sh cli
runuser -u zdesk-fixture -- env ZDESK_SKIP_BUILD=1 bash scripts/test-desktop-handoff.sh
CONTAINER
