"""Exercise the shared-library ABI against an isolated Tailscale network."""
import ctypes
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile


IPV4 = ctypes.c_uint8 * 4


def load_bridge(path):
    bridge = ctypes.CDLL(path)
    signatures = {
        "start": (ctypes.c_int64, [ctypes.c_char_p, IPV4]),
        "close": (None, [ctypes.c_int64]),
        "dial": (ctypes.c_int, [ctypes.c_int64, ctypes.c_char_p]),
        "listen": (ctypes.c_int64, [ctypes.c_int64, ctypes.c_uint16]),
        "accept": (ctypes.c_int, [ctypes.c_int64, IPV4]),
        "close_listener": (None, [ctypes.c_int64]),
        "udp": (ctypes.c_int, [ctypes.c_int64, IPV4, ctypes.POINTER(ctypes.c_uint16)]),
        "path": (ctypes.c_int, [ctypes.c_int64, IPV4]),
    }
    for name, (result, params) in signatures.items():
        fn = getattr(bridge, "zdesk_tsnet_" + name)
        fn.restype = result
        fn.argtypes = params
        setattr(bridge, name, fn)
    return bridge


def check_stream(bridge, host, client, host_ip, client_ip):
    listener = bridge.listen(host, 47950)
    assert listener > 0
    assert bridge.dial(client, b"127.0.0.1:47950") == -1
    address = (socket.inet_ntoa(bytes(host_ip)) + ":47950").encode()
    outbound_fd = bridge.dial(client, address)
    assert outbound_fd >= 0
    seen = IPV4()
    try:
        inbound_fd = bridge.accept(listener, seen)
        assert inbound_fd >= 0 and bytes(seen) == bytes(client_ip)
        with socket.socket(fileno=outbound_fd) as sender, socket.socket(fileno=inbound_fd) as receiver:
            sender.settimeout(5)
            receiver.settimeout(5)
            sender.sendall(b"request")
            sender.shutdown(socket.SHUT_WR)
            with receiver.makefile("rb") as stream:
                assert stream.read() == b"request"
            receiver.sendall(b"reply")
            receiver.shutdown(socket.SHUT_WR)
            with sender.makefile("rb") as stream:
                assert stream.read() == b"reply"
    finally:
        bridge.close_listener(listener)


def udp_endpoint(bridge, node, peer):
    port = ctypes.c_uint16()
    fd = bridge.udp(node, peer, ctypes.byref(port))
    assert fd >= 0 and port.value != 0
    conn = socket.socket(fileno=fd)
    conn.settimeout(5)
    return conn, port.value.to_bytes(2, "big")


def check_datagrams(bridge, host, client, host_ip, client_ip):
    recv, recv_port = udp_endpoint(bridge, host, client_ip)
    send, send_port = udp_endpoint(bridge, client, host_ip)
    with recv, send:
        # Malformed and oversized local records must never become tailnet packets.
        send.send(b"x")
        send.send(b"\x00\x00ignored")
        send.send(recv_port + b"x" * 2049)
        send.send(recv_port + b"first")
        send.send(recv_port + b"second")
        assert recv.recv(2050) == send_port + b"first"
        assert recv.recv(2050) == send_port + b"second"
        recv.send(send_port + b"reply")
        assert send.recv(2050) == recv_port + b"reply"


def run(fixture_path, library_path):
    assert os.environ.get("ZDESK_TSNET_TEST_NAMESPACE") == "1"
    with tempfile.TemporaryDirectory(prefix="zdesk-tsnet-") as tmp:
        folder = Path(tmp)
        with subprocess.Popen([fixture_path, "-config-dir", tmp], stdout=subprocess.PIPE, text=True) as fixture:
            try:
                assert fixture.stdout.readline() == "Tailscale loopback fixture ready\n"
                bridge = load_bridge(library_path)
                host_ip, client_ip = IPV4(), IPV4()
                host_config = (folder / "host.json").read_bytes()
                host = bridge.start(host_config, host_ip)
                assert host > 0
                try:
                    assert bridge.start(host_config, IPV4()) == -1
                    client = bridge.start((folder / "client.json").read_bytes(), client_ip)
                    assert client > 0 and bytes(host_ip) != bytes(client_ip)
                    try:
                        check_stream(bridge, host, client, host_ip, client_ip)
                        check_datagrams(bridge, host, client, host_ip, client_ip)
                        print(f"Shared bridge TCP and UDP succeeded (path code {bridge.path(client, host_ip)})")
                    finally:
                        bridge.close(client)
                finally:
                    bridge.close(host)
            finally:
                fixture.terminate()
                fixture.wait(timeout=10)


if __name__ == "__main__":
    run(*sys.argv[1:])
