import json
from pathlib import Path
from secrets import token_hex
import sys

directory, gateway, host_peer, client_peer = sys.argv[1:]
directory = Path(directory)
host = (directory / "host.cert").read_text().strip()
client = (directory / "client.cert").read_text().strip()
pin = (directory / "signal.cert").read_text().strip()
password = token_hex(24)

def profile(peer):
    return {
        "rendezvous_certificate": pin,
        "ice": {
            "stun": f"{gateway}:3478",
            "relay_only": not peer,
            "trusted_private_addresses": [peer] if peer else [],
            "turn": {
                "server": f"{gateway}:3478",
                "username": "fixture",
                "password": password,
                "relay_address": gateway,
                "min_port": 49170,
                "max_port": 49200,
            },
        },
    }

(directory / "routes.json").write_text(json.dumps([{"host": host, "clients": [client]}]))
(directory / "host.json").write_text(json.dumps(profile(host_peer)))
(directory / "client.json").write_text(
    json.dumps({"host_certificate": host, "internet": profile(client_peer)}, separators=(",", ":"))
)
(directory / "turn.conf").write_text(f"""listening-ip={gateway}
relay-ip={gateway}
listening-port=3478
min-port=49170
max-port=49200
realm=zdesk.test
lt-cred-mech
user=fixture:{password}
userdb={directory}/turn.db
pidfile={directory}/turn.pid
no-cli
no-tcp
no-tls
no-multicast-peers
no-tcp-relay
relay-threads=1
log-file=stdout
""")
