#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export NO_COLOR=1
cargo build --locked -p zdesk-host-linux -p zdesk-client
source scripts/lib/isolated-x11.sh
fixture_start
target/debug/zdesk-client identity "$fixture/client.key" >"$fixture/client.cert"
fixture_serve 127.0.0.1
target/debug/zdesk-client test --address "$fixture_address" --identity "$fixture/client.key" \
    --host-cert "$fixture/host.cert" --frames 1 --hold-input &
client=$!
release_cleanup() {
    if [[ -n "$client" ]]; then kill "$client" 2>/dev/null || true; wait "$client" 2>/dev/null || true; fi
    fixture_cleanup
}
trap release_cleanup EXIT
python - "$client" <<'PY'
import ctypes as c
import os
import signal
import sys
import time

xlib = c.CDLL("libX11.so.6")
xlib.XOpenDisplay.argtypes = [c.c_char_p]
xlib.XOpenDisplay.restype = c.c_void_p
xlib.XDefaultRootWindow.argtypes = [c.c_void_p]
xlib.XDefaultRootWindow.restype = c.c_ulong
xlib.XQueryPointer.argtypes = [c.c_void_p, c.c_ulong, c.POINTER(c.c_ulong), c.POINTER(c.c_ulong),
                              *[c.POINTER(c.c_int)] * 4, c.POINTER(c.c_uint)]
xlib.XCloseDisplay.argtypes = [c.c_void_p]
pid = int(sys.argv[1])
display = xlib.XOpenDisplay(None)
if not display:
    raise SystemExit("Cannot read isolated display input state")
window = xlib.XDefaultRootWindow(display)
shift_and_left = 1 | (1 << 8)

def state():
    root, child = c.c_ulong(), c.c_ulong()
    x, y, wx, wy = (c.c_int() for _ in range(4))
    mask = c.c_uint()
    assert xlib.XQueryPointer(display, window, c.byref(root), c.byref(child), c.byref(x),
                              c.byref(y), c.byref(wx), c.byref(wy), c.byref(mask))
    return mask.value & shift_and_left

def wait_for(expected, message):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        if state() == expected:
            return
        time.sleep(.03)
    raise SystemExit(message)

try:
    wait_for(shift_and_left, "Remote Shift and left mouse button did not become pressed")
    os.kill(pid, signal.SIGTERM)
    wait_for(0, "Host left input pressed after client termination")
    print("Host released held Shift and left mouse button after abrupt client termination")
finally:
    xlib.XCloseDisplay(display)
PY
wait "$client" 2>/dev/null || true
client=
