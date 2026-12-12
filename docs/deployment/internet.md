# Self-hosted Internet connectivity

Run the rendezvous broker and Coturn on a server you administer with a public
IPv4 address. The desktop host and Android client connect outbound to that
server. Admit only the endpoint certificates you intend to serve.

| Listener | Purpose |
| --- | --- |
| TCP 47951 | ZDesk certificate-pinned rendezvous |
| UDP 3478 | STUN and authenticated TURN allocation |
| UDP 49170–49200 | TURN media sent to allocated relay ports |

1. Build `zdesk-signaling` with `cargo build --release --locked -p zdesk-signaling`.
   Install it at `/usr/local/bin/zdesk-signaling`. Create a system user and group
   named `zdesk-signaling`. Create `/etc/zdesk` owned by root and accessible to
   that group.
2. On the relay server install the
   [systemd unit](../../deployment/systemd/zdesk-signaling.service). Generate
   the broker identity with `zdesk-host identity /etc/zdesk/rendezvous.key`.
   The command prints the public certificate to share with the endpoints.
   Keep the private identity on the relay server. If you change the binding or
   port, set `ZDESK_RENDEZVOUS_BIND` in `/etc/zdesk/rendezvous.env`.
3. Put the host and client public certificates in `/etc/zdesk/routes.json` as
   shown below. Set ownership to root and the `zdesk-signaling` group with mode
   `0640`. Run `systemctl enable --now zdesk-signaling.service`. Reload the
   service after replacing the route file.
4. Configure Coturn with the [UDP template](../../deployment/coturn/turnserver.conf.example).
   Set the local address and realm. If the relay uses 1:1 NAT, configure
   `external-ip=PUBLIC_IP/LOCAL_IP` and map the same UDP port range without
   translation. Add separate long-term users for both endpoints to the
   configured Coturn user database. Protect those credentials and route
   profiles with owner-only access. Use the [Coturn configuration reference](https://github.com/coturn/coturn/blob/master/examples/etc/turnserver.conf).
5. Import the Android Internet profile and start the host with the matching
   rendezvous and ICE settings. Test from a second physical network. Record
   **Direct** from Connection Doctor when ICE selects a peer path. Repeat
   with `relay_only` enabled on both endpoint profiles and record **TURN relay**.

Broker routes:

```json
[{"host":"HOST_PUBLIC_CERTIFICATE","clients":["ANDROID_PUBLIC_CERTIFICATE"]}]
```

Host profile `internet.json`:

```json
{
  "rendezvous_certificate": "BROKER_PUBLIC_CERTIFICATE",
  "ice": {
    "stun": "203.0.113.10:3478",
    "relay_only": false,
    "trusted_private_addresses": [],
    "turn": {
      "server": "203.0.113.10:3478",
      "username": "HOST_TURN_USER",
      "password": "HOST_TURN_PASSWORD",
      "relay_address": "203.0.113.10",
      "min_port": 49170,
      "max_port": 49200
    }
  }
}
```

The Android profile wraps the same structure in
`{"host_certificate":"HOST_PUBLIC_CERTIFICATE","internet":{…}}` and uses the
Android TURN username and password. The host starts with its existing identity
and controller certificate:

```sh
zdesk-host serve --rendezvous 203.0.113.10:47951 --internet-profile internet.json \
  --identity host.key --controller android.cert --wayland
```

`203.0.113.10` is an example address. Replace it throughout with the owned
server's public IPv4. The Android connection address is the broker's address
with its TCP port. The broker authenticates both devices. WebRTC media and
input use endpoint encryption on the selected media path.
