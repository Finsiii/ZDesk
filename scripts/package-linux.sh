#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

profile="${1:-release}"
case "$profile" in debug|release) ;; *) printf 'Usage: %s [debug|release]\n' "$0" >&2; exit 2 ;; esac
root=$PWD
binaries="$root/target/$profile"
out="${ZDESK_PACKAGE_OUTPUT:-$root/target/distribution}"
if [[ "$(uname -s)" != Linux ]]; then
    printf 'Build this bundle on the target Linux distribution.\n' >&2
    exit 1
fi
for file in zdesk-host zdesk-client zdesk-signaling libzdesk_client.so; do
    if [[ ! -f "$binaries/$file" ]]; then
        printf 'Missing %s. Build the Cargo workspace before packaging.\n' "$binaries/$file" >&2
        exit 1
    fi
done
version="$("$binaries/zdesk-host" --version | awk 'NR == 1 {print $NF}')"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][a-zA-Z0-9.-]+)?$ ]]
archive="zdesk-$version-linux-$(uname -m)-$profile.tar.gz"
mkdir -p -- "$out"
out="$(realpath -- "$out")"
exec {output_lock}>"$out/.zdesk-package.lock"
flock -x "$output_lock"
for suffix in '' .sha256 .sha256.asc; do
    if [[ -e "$out/$archive$suffix" || -L "$out/$archive$suffix" ]]; then
        printf 'Artifact already exists: %s\n' "$out/$archive$suffix" >&2
        exit 1
    fi
done
work="$(mktemp -d "$out/.zdesk-stage.XXXXXX")"
trap 'rm -rf -- "$work"' EXIT
stage="$work/root"
cmake -S clients/desktop -B "$work/build" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_BINDIR=bin -DCMAKE_INSTALL_LIBDIR=lib \
    -DZDESK_CORE_LIBRARY="$binaries/libzdesk_client.so"
cmake --build "$work/build" --parallel "${CMAKE_BUILD_PARALLEL_LEVEL:-2}"
cmake --install "$work/build" --prefix "$stage"
install -m 755 -t "$stage/bin" "$binaries"/{zdesk-host,zdesk-client,zdesk-signaling} deployment/linux/zdesk-headless
install -D -m 644 deployment/linux/com.zerobits.zdesk.desktop "$stage/share/applications/com.zerobits.zdesk.desktop"
install -D -m 644 deployment/systemd/zdesk-host.service "$stage/share/systemd/user/zdesk-host.service"
install -D -m 644 README.md "$stage/share/doc/zdesk/README.md"
install -D -m 644 STATUS.md "$stage/share/doc/zdesk/STATUS.md"

epoch="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || date +%s)}"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$epoch" -C "$stage" -cf - . |
    gzip -n >"$work/$archive"
(
    cd "$work"
    sha256sum "$archive" >"$archive.sha256"
    if [[ -n "${ZDESK_SIGNING_KEY:-}" ]]; then
        gpg --batch --local-user "$ZDESK_SIGNING_KEY" --armor --detach-sign "$archive.sha256"
        gpg --batch --verify "$archive.sha256.asc" "$archive.sha256"
        mv -- "$archive.sha256.asc" "$out/"
    fi
    mv -- "$archive" "$archive.sha256" "$out/"
)
printf '%s\n' "$out/$archive"
