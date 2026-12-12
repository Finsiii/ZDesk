#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
if [[ "${ZDESK_SKIP_BUILD:-0}" != 1 ]]; then
    cargo build --locked -p zdesk-host-linux -p zdesk-client -j 2
fi

source scripts/lib/isolated-x11.sh
first=
second=
cleanup() {
    local status=$?
    for pid in "$first" "$second"; do
        if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    done
    if (( status != 0 )); then tail -30 "$fixture"/{host,first,second}.log 2>/dev/null || true; fi
    fixture_cleanup
}
trap cleanup EXIT
fixture_start

for device in first second; do
    target/debug/zdesk-client identity "$fixture/$device.key" >"$fixture/$device.cert"
done
jq -Rn '[{certificate: input, control: true, workspace: {metrics: true, files: false, terminal: false}}]' \
    <"$fixture/first.cert" >"$fixture/host.paired.json"
chmod 600 "$fixture/host.paired.json"
target/debug/zdesk-host serve --bind 127.0.0.1:0 --identity "$fixture/host.key" \
    --controller "$fixture/second.cert" \
    --x11-display "$DISPLAY" --width "$fixture_width" --height "$fixture_height" --encoder software \
    --pair control --dashboard-socket "$fixture/dashboard.sock" >"$fixture/host.log" 2>&1 &
fixture_host=$!
for _ in {1..60}; do
    address="$(sed -nE 's/.*address=(127\.0\.0\.1:[0-9]+).*/\1/p' "$fixture/host.log" | head -1)"
    if [[ -n "$address" && -S "$fixture/dashboard.sock" ]]; then break; fi
    kill -0 "$fixture_host"
    sleep .1
done
test -S "$fixture/dashboard.sock"
client=(target/debug/zdesk-client test --address "${address:?Host listener missing}" --host-cert "$fixture/host.cert")
"${client[@]}" --identity "$fixture/first.key" --seconds 12 >"$fixture/first.log" 2>&1 &
first=$!
for _ in {1..60}; do
    if grep -q 'capture running' "$fixture/host.log"; then break; fi
    kill -0 "$first"
    sleep .1
done
grep -q 'capture running' "$fixture/host.log"
"${client[@]}" --identity "$fixture/second.key" --frames 60 --exercise-input --h264 "$fixture/desktop.h264" \
    >"$fixture/second.log" 2>&1 &
second=$!

python3 - "$fixture/dashboard.sock" "$fixture/second.cert" <<'PY'
import base64
import hashlib
import json
from pathlib import Path
import socket
import sys
import time

def command(value):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(sys.argv[1])
        client.sendall(json.dumps(value).encode() + b"\n")
        return json.load(client.makefile())

cert = base64.b64decode(Path(sys.argv[2]).read_text().strip() + "===")
expected = base64.urlsafe_b64encode(hashlib.sha256(cert).digest()).rstrip(b"=").decode()
for _ in range(50):
    current = command({"op": "status"})
    if current.get("handoff_device"):
        break
    time.sleep(0.1)
assert current["in_use"] and current["handoff_device"] == expected
assert not command({"op": "handoff", "id": "wrong device"})["ok"]
assert command({"op": "handoff", "id": expected})["ok"]
PY

wait "$second"
second=
wait "$first" || true
first=
grep -qx a "$fixture/received"
gst-launch-1.0 -q filesrc location="$fixture/desktop.h264" ! h264parse ! avdec_h264 ! fakesink
awk '/capture running/ && !first { first=NR; next } /session resources released/ && first && !released { released=NR; next } /capture running/ && released { second=NR } END { exit !(first && released && second && first < released && released < second) }' "$fixture/host.log"
cat "$fixture/second.log"
printf 'The owner released the first session and the approved device rendered and controlled the same desktop.\n'

workspace=(target/debug/zdesk-client workspace --address "$address" --host-cert "$fixture/host.cert"
    --identity "$fixture/first.key" --request '{"op":"metrics"}')
"${workspace[@]}" --hold >"$fixture/workspace.log" 2>&1 &
first=$!
for _ in {1..60}; do
    if grep -Fq 'memory_total_kib' "$fixture/workspace.log"; then break; fi
    kill -0 "$first"
    sleep .1
done
grep -Fq 'memory_total_kib' "$fixture/workspace.log"
python3 - "$fixture/dashboard.sock" <<'PY'
import json
import socket
import sys

def command(value):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(sys.argv[1])
        client.sendall(json.dumps(value).encode() + b"\n")
        return json.load(client.makefile())

current = command({"op": "status"})
assert current["in_use"] and current["paired"] == 1
assert current["active_device"] == current["devices"][0]["id"]
assert command({"op": "revoke", "id": current["active_device"]})["paired"] == 0
PY
for _ in {1..50}; do
    if ! kill -0 "$first" 2>/dev/null; then break; fi
    sleep .1
done
! kill -0 "$first" 2>/dev/null
wait "$first" || true
first=
if "${workspace[@]}" >"$fixture/revoked.log" 2>&1; then
    printf 'Revoked device reconnected to the workspace\n' >&2
    exit 1
fi
printf 'The owner revoked an active workspace client and its certificate could no longer connect.\n'
