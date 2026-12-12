#!/usr/bin/env sh
set -eu

if [ "$#" -ne 1 ]; then
    printf '%s\n' 'usage: build.sh /absolute/path/libzdesk_tsnet.so' >&2
    exit 2
fi
case "$1" in
    /*) output="$1";;
    *) printf '%s\n' 'the output path must be absolute' >&2; exit 2;;
esac

cd "$(dirname "$0")"
mkdir -p "$(dirname "$output")"
CGO_ENABLED=1 "${GO:-go}" build -mod=readonly -p "${GO_JOBS:-2}" -tags ts_omit_logtail -buildmode=c-shared -o "$output" .
