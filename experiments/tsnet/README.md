# Local tsnet UDP experiment

Run on Linux with Go 1.27.4, iproute2, and util-linux. The kernel must allow
unprivileged user namespaces and virtual Ethernet interfaces.

```sh
./experiments/tsnet/run.sh
```

The build uses Go module checksums. Once the toolchain and modules are cached,
set `GOPROXY=off` to build without outside network access. Test execution
always uses a fresh namespace with loopback and an isolated virtual Ethernet
pair. Both overlay nodes, the control fixture, STUN, and DERP all run in the test
process. State lives in temporary directories. The test control requires a
random enrollment key generated for each fixture and issues distinct node
identities.

The native run measures plain OS UDP on loopback. The overlay runs exchange
the same 128 echo datagrams of 1,024 bytes through tsnet. Each run excludes one
warm-up exchange and reports median and 95th percentile application RTT.
Discovery must identify the expected path. Direct measurements start after
both peers report a trusted direct send address. WireGuard packet counters
must account for the entire echo workload on the expected path.

The lab relay run uses the pinned SDK's debug flag to turn off direct UDP.
The DERP fixture generates an ephemeral Ed25519 TLS certificate for the
loopback address. The control fixture supplies the SHA-256 fingerprint through
the SDK's certificate pin field. The relay test checks that a mismatched pin
is rejected, then verifies encrypted WireGuard traffic through the pinned TLS
connection. [Upstream certificate pin API](https://github.com/tailscale/tailscale/blob/v1.106.5/tailcfg/derpmap.go)
[Upstream transport debug flags](https://github.com/tailscale/tailscale/blob/v1.106.5/wgengine/magicsock/debugknobs.go)

Two offline runs on Arch Linux x86-64, kernel 7.2.6-zen2-1-zen, Intel Core
i5-12450H, Go 1.27.4, and Tailscale v1.106.5 produced the following RTTs.

| Path | Run 1 p50 / p95 | Run 2 p50 / p95 |
| --- | ---: | ---: |
| Native UDP loopback | 3.563 / 4.632 µs | 4.766 / 6.806 µs |
| tsnet Direct IPv4 | 47.370 / 154.513 µs | 85.252 / 159.279 µs |
| tsnet local DERP | 150.608 / 240.230 µs | 161.470 / 290.124 µs |

Each overlay run recorded 128 transmitted and 128 received packets on its
expected WireGuard path. This measurement covers userspace UDP on one machine.
Production enrollment, cross-device interoperability, Internet NAT traversal,
WebRTC, video, throughput, CPU and battery overhead, and access to hosted
services require separate verification.

## Android build and Waydroid runtime

The same test compiled with NDK 27.0.12077973 targeting Android API 26 for
x86-64 and AArch64. From this directory, set `ANDROID_NDK_HOME` to the NDK path
and build the x86-64 executable.

```sh
out=$(mktemp -d)
toolchain="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
GOOS=android GOARCH=amd64 CGO_ENABLED=1 CC="$toolchain/x86_64-linux-android26-clang" \
    go test -mod=readonly -p 2 -c -o "$out/tsnet.test"
```

For AArch64, set `GOARCH=arm64` and point `CC` to
`aarch64-linux-android26-clang` in that toolchain. AArch64 is build-only.

To reproduce the Waydroid run, point `serial` at an x86-64 Waydroid device with
unprivileged network namespaces. The following creates a temporary directory
for the binary and private node state. It aborts if the namespace reports a
default route.

```sh
set -eu
remote=$(adb -s "$serial" shell 'mktemp -d /data/local/tmp/zdesk-tsnet.XXXXXXXX')
case "$remote" in
    /data/local/tmp/zdesk-tsnet.[A-Za-z0-9]*) ;;
    *) exit 1 ;;
esac
trap 'adb -s "$serial" shell "rm -rf $remote"' EXIT
adb -s "$serial" push "$out/tsnet.test" "$remote/tsnet.test"
adb -s "$serial" shell "chmod 700 '$remote/tsnet.test'"
adb -s "$serial" shell "unshare -r -n sh -s '$remote'" <<'ANDROID_LAB'
set -eu
ip link set lo up
ip link add lab-peer type veth peer name lab-return
ip address add 192.0.2.1/30 dev lab-peer
ip link set lab-peer up
ip link set lab-return up
if ip route show | grep -q '^default ' || ip -6 route show | grep -q '^default '; then
    exit 1
fi
for mode in native direct derp; do
    force=false
    if [ "$mode" = derp ]; then
        force=true
    fi
    env -i PATH=/system/bin TMPDIR="$1" ZDESK_TSNET_LAB_PATH="$mode" TS_DEBUG_ALWAYS_USE_DERP="$force" \
        "$1/tsnet.test" -test.run '^TestUDPPaths$' -test.v -test.timeout=60s
done
ANDROID_LAB
```

Waydroid x86-64 passed all three paths with the pinned DERP fixture, including
the rejection of a mismatched certificate fingerprint. Native p50/p95 was
4.078/6.394 µs, Direct IPv4 was 99.720/179.823 µs, and local DERP was
80.066/196.275 µs. Each overlay run recorded 128 transmitted and received
packets on its expected WireGuard path. Both peers ran in the same isolated
Waydroid instance, so these timings measure local execution and scheduling.
