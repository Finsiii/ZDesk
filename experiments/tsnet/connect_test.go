package tsnetlab

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"math/big"
	"net"
	"net/http/httptest"
	"net/netip"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/prometheus/common/expfmt"
	"github.com/prometheus/common/model"
	"tailscale.com/client/local"
	"tailscale.com/derp/derphttp"
	"tailscale.com/derp/derpserver"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/net/netmon"
	"tailscale.com/net/netns"
	"tailscale.com/net/stun/stuntest"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
	"tailscale.com/types/logger"
)

const (
	samples     = 128
	payloadSize = 1024
	relayHost   = "127.0.0.1"
)

func TestUDPPaths(t *testing.T) {
	mode := os.Getenv("ZDESK_TSNET_LAB_PATH")
	if mode == "" {
		t.Skip("use run.sh to create the isolated network")
	}
	if mode != "native" && mode != "direct" && mode != "derp" {
		t.Fatalf("unknown lab mode %q", mode)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	if mode == "native" {
		nativeUDP(t, ctx)
		return
	}
	netns.SetEnabled(false)
	t.Cleanup(func() { netns.SetEnabled(true) })
	control := startControl(t)
	if mode == "derp" {
		assertRelayRejectsMismatchedCert(t, ctx, control.DERPMap.Regions[1])
	}
	host, hostState := startNode(t, ctx, control, "zdesk-lab-host")
	client, clientState := startNode(t, ctx, control, "zdesk-lab-client")
	hostIP, clientIP := overlayIPv4(t, hostState), overlayIPv4(t, clientState)
	if hostIP == clientIP || hostState.Self.PublicKey == clientState.Self.PublicKey {
		t.Fatal("the two lab nodes must have distinct addresses and public keys")
	}

	lc, err := client.LocalClient()
	if err != nil {
		t.Fatal(err)
	}
	path := waitForPath(t, ctx, lc, hostIP, mode)
	server, err := host.ListenPacket("udp4", netip.AddrPortFrom(hostIP, 0).String())
	if err != nil {
		t.Fatal(err)
	}
	defer server.Close()
	conn, err := client.Dial(ctx, "udp4", server.LocalAddr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()

	// Warm up the WireGuard session before collecting RTTs and packet counters.
	roundTrips(t, ctx, server, conn, clientIP, 1)
	if mode == "direct" {
		hostLC, err := host.LocalClient()
		if err != nil {
			t.Fatal(err)
		}
		waitForPath(t, ctx, hostLC, clientIP, mode)
		waitForTrustedDirect(t, ctx, lc, hostState.Self.PublicKey)
		waitForTrustedDirect(t, ctx, hostLC, clientState.Self.PublicKey)
	}
	before := readPathCounters(t, ctx, lc)
	times := roundTrips(t, ctx, server, conn, clientIP, samples)
	after := readPathCounters(t, ctx, lc)
	assertPacketPath(t, path, before, after)
	current := waitForPath(t, ctx, lc, hostIP, mode)
	if current != path {
		t.Fatalf("path changed during measurement: %s to %s", path, current)
	}
	report(t, path, times)
}

func startControl(t *testing.T) *testcontrol.Server {
	t.Helper()
	var enrollmentKey [24]byte
	rand.Read(enrollmentKey[:])
	control := &testcontrol.Server{
		DERPMap:        startRelay(t),
		RequireAuthKey: hex.EncodeToString(enrollmentKey[:]),
		Logf:           logger.Discard,
	}
	control.HTTPTestServer = httptest.NewServer(control)
	t.Cleanup(control.HTTPTestServer.Close)
	return control
}

type loopbackPackets struct{}

func (loopbackPackets) ListenPacket(ctx context.Context, network, _ string) (net.PacketConn, error) {
	return (&net.ListenConfig{}).ListenPacket(ctx, network, net.JoinHostPort(relayHost, "0"))
}

func startRelay(t *testing.T) *tailcfg.DERPMap {
	t.Helper()
	relay := derpserver.New(key.NewNode(), logger.Discard)
	t.Cleanup(func() {
		if err := relay.Close(); err != nil {
			t.Errorf("close lab DERP: %v", err)
		}
	})
	cert := relayCertificate(t)
	tlsServer := httptest.NewUnstartedServer(derpserver.Handler(relay))
	tlsServer.TLS = &tls.Config{Certificates: []tls.Certificate{cert}}
	addr := tlsServer.Listener.Addr().(*net.TCPAddr)
	if addr.IP.String() != relayHost {
		tlsServer.Close()
		t.Fatal("the lab DERP listener must be IPv4 loopback")
	}
	tlsServer.StartTLS()
	t.Cleanup(tlsServer.Close)
	stun, closeSTUN := stuntest.ServeWithPacketListener(t, loopbackPackets{})
	t.Cleanup(closeSTUN)
	fingerprint := sha256.Sum256(cert.Certificate[0])
	node := &tailcfg.DERPNode{
		Name:     "zdesk-lab-derp",
		RegionID: 1,
		HostName: addr.IP.String(),
		CertName: "sha256-raw:" + hex.EncodeToString(fingerprint[:]),
		IPv4:     addr.IP.String(),
		IPv6:     "none",
		STUNPort: stun.Port,
		DERPPort: addr.Port,
	}
	return &tailcfg.DERPMap{
		Regions: map[tailcfg.DERPRegionID]*tailcfg.DERPRegion{
			1: {RegionID: 1, RegionCode: "test", Nodes: []*tailcfg.DERPNode{node}},
		},
	}
}

func relayCertificate(t *testing.T) tls.Certificate {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now()
	leaf := x509.Certificate{
		SerialNumber: big.NewInt(1),
		NotBefore:    now.Add(-time.Minute),
		NotAfter:     now.Add(time.Hour),
		KeyUsage:     x509.KeyUsageDigitalSignature,
		ExtKeyUsage:  []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
		IPAddresses:  []net.IP{net.ParseIP(relayHost)},
	}
	raw, err := x509.CreateCertificate(rand.Reader, &leaf, &leaf, pub, priv)
	if err != nil {
		t.Fatal(err)
	}
	return tls.Certificate{Certificate: [][]byte{raw}, PrivateKey: priv}
}

func assertRelayRejectsMismatchedCert(t *testing.T, ctx context.Context, region *tailcfg.DERPRegion) {
	t.Helper()
	mismatchedRegion := *region
	node := *region.Nodes[0]
	node.CertName = "sha256-raw:" + strings.Repeat("0", sha256.Size*2)
	mismatchedRegion.Nodes = []*tailcfg.DERPNode{&node}
	client := derphttp.NewNetcheckClient(logger.Discard, netmon.NewStatic())
	deadline, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	_, conn, _, err := client.DialRegionTLS(deadline, &mismatchedRegion)
	if conn != nil {
		conn.Close()
	}
	if err == nil || !strings.Contains(err.Error(), "cert hash does not match expected cert hash") {
		t.Fatalf("DERP did not reject the mismatched certificate pin: %v", err)
	}
	t.Log("DERP TLS rejected a mismatched pin")
}

func startNode(t *testing.T, ctx context.Context, control *testcontrol.Server, name string) (*tsnet.Server, *ipnstate.Status) {
	t.Helper()
	node := &tsnet.Server{
		Dir:        t.TempDir(),
		ControlURL: control.HTTPTestServer.URL,
		Hostname:   name,
		AuthKey:    control.RequireAuthKey,
		UserLogf:   logger.Discard,
	}
	t.Cleanup(func() {
		if err := node.Close(); err != nil {
			t.Errorf("close lab node %s: %v", name, err)
		}
	})
	state, err := node.Up(ctx)
	if err != nil {
		t.Fatalf("enroll %s: %v", name, err)
	}
	if state.Self == nil || state.Self.PublicKey.IsZero() {
		t.Fatalf("%s has no node identity", name)
	}
	return node, state
}

func overlayIPv4(t *testing.T, state *ipnstate.Status) netip.Addr {
	t.Helper()
	for _, addr := range state.TailscaleIPs {
		if addr.Is4() {
			return addr
		}
	}
	t.Fatal("the control fixture did not assign an IPv4 address")
	return netip.Addr{}
}

func waitForPath(t *testing.T, ctx context.Context, client *local.Client, dest netip.Addr, mode string) string {
	t.Helper()
	var lastErr error
	timer := time.NewTicker(100 * time.Millisecond)
	defer timer.Stop()
	for {
		attempt, stop := context.WithTimeout(ctx, time.Second)
		result, err := client.Ping(attempt, dest, tailcfg.PingDisco)
		stop()
		if err == nil && result.Err == "" && result.PeerRelay == "" {
			if result.Endpoint != "" && mode == "direct" {
				addr, err := netip.ParseAddrPort(result.Endpoint)
				if err != nil {
					t.Fatalf("invalid direct endpoint in discovery result: %v", err)
				}
				if addr.Addr().Is4() {
					return "direct_ipv4"
				}
				return "direct_ipv6"
			}
			if result.DERPRegionID != 0 && mode == "derp" {
				if result.DERPRegionCode != "test" {
					t.Fatalf("unexpected DERP region %q", result.DERPRegionCode)
				}
				return "derp"
			}
		}
		lastErr = err
		select {
		case <-ctx.Done():
			t.Fatalf("no %s discovery result: %v (last ping error: %v)", mode, ctx.Err(), lastErr)
		case <-timer.C:
		}
	}
}

func waitForTrustedDirect(t *testing.T, ctx context.Context, client *local.Client, peer key.NodePublic) {
	t.Helper()
	ticker := time.NewTicker(100 * time.Millisecond)
	defer ticker.Stop()
	for {
		status, err := client.Status(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if p := status.Peer[peer]; p != nil && p.CurAddr != "" && p.PeerRelay == "" {
			return
		}
		select {
		case <-ctx.Done():
			t.Fatalf("no trusted direct send path: %v", ctx.Err())
		case <-ticker.C:
		}
	}
}

type packetCounts struct {
	sent     uint64
	received uint64
}

func readPathCounters(t *testing.T, ctx context.Context, client *local.Client) map[string]packetCounts {
	t.Helper()
	metrics, err := client.UserMetrics(ctx)
	if err != nil {
		t.Fatal(err)
	}
	parser := expfmt.NewTextParser(model.LegacyValidation)
	families, err := parser.TextToMetricFamilies(bytes.NewReader(metrics))
	if err != nil {
		t.Fatal(err)
	}
	counts := make(map[string]packetCounts)
	for _, metric := range []struct {
		name    string
		inbound bool
	}{
		{"tailscaled_inbound_packets_total", true},
		{"tailscaled_outbound_packets_total", false},
	} {
		family, ok := families[metric.name]
		if !ok {
			t.Fatalf("missing metric %s", metric.name)
		}
		for _, sample := range family.Metric {
			for _, label := range sample.Label {
				if label.GetName() != "path" {
					continue
				}
				path := label.GetValue()
				count := counts[path]
				value := uint64(sample.GetCounter().GetValue())
				if metric.inbound {
					count.received = value
				} else {
					count.sent = value
				}
				counts[path] = count
			}
		}
	}
	return counts
}

func assertPacketPath(t *testing.T, expected string, before, after map[string]packetCounts) {
	t.Helper()
	for path, final := range after {
		start := before[path]
		if final.sent < start.sent || final.received < start.received {
			t.Fatalf("WireGuard packet counters decreased for %s", path)
		}
		sent, received := final.sent-start.sent, final.received-start.received
		if path == expected {
			if sent < samples || received < samples {
				t.Fatalf("%s counters increased by tx=%d rx=%d, need at least %d", path, sent, received, samples)
			}
			t.Logf("WireGuard packet counter deltas: %s tx=%d rx=%d", path, sent, received)
		} else if sent != 0 || received != 0 {
			t.Fatalf("unexpected %s WireGuard packets: tx=%d rx=%d", path, sent, received)
		}
	}
	if _, ok := after[expected]; !ok {
		t.Fatalf("missing WireGuard packet counters for %s", expected)
	}
}

func nativeUDP(t *testing.T, ctx context.Context) {
	t.Helper()
	addr := netip.MustParseAddr("127.0.0.1")
	server, err := net.ListenUDP("udp4", net.UDPAddrFromAddrPort(netip.AddrPortFrom(addr, 0)))
	if err != nil {
		t.Fatal(err)
	}
	defer server.Close()
	conn, err := net.DialUDP("udp4", nil, server.LocalAddr().(*net.UDPAddr))
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	roundTrips(t, ctx, server, conn, addr, 1)
	report(t, "native_loopback", roundTrips(t, ctx, server, conn, addr, samples))
}

func roundTrips(t *testing.T, ctx context.Context, server net.PacketConn, client net.Conn, peer netip.Addr, count int) []time.Duration {
	t.Helper()
	end, ok := ctx.Deadline()
	if !ok {
		t.Fatal("packet exchange requires a deadline")
	}
	if err := errors.Join(server.SetDeadline(end), client.SetDeadline(end)); err != nil {
		t.Fatal(err)
	}
	times := make([]time.Duration, count)
	var want, got [payloadSize]byte
	rand.Read(want[:])
	for i := range times {
		binary.LittleEndian.PutUint64(want[:8], uint64(i))
		start := time.Now()
		if n, err := client.Write(want[:]); err != nil || n != len(want) {
			t.Fatalf("send datagram %d: bytes=%d error=%v", i, n, err)
		}
		n, src, err := server.ReadFrom(got[:])
		if err != nil || n != len(want) || got != want {
			t.Fatalf("receive datagram %d: bytes=%d error=%v", i, n, err)
		}
		addr, ok := src.(*net.UDPAddr)
		if !ok || addr.AddrPort().Addr() != peer {
			t.Fatalf("unexpected UDP sender %v", src)
		}
		if n, err := server.WriteTo(got[:], src); err != nil || n != len(got) {
			t.Fatalf("echo datagram %d: bytes=%d error=%v", i, n, err)
		}
		n, err = client.Read(got[:])
		times[i] = time.Since(start)
		if err != nil || n != len(want) || got != want {
			t.Fatalf("receive response %d: bytes=%d error=%v", i, n, err)
		}
	}
	return times
}

func report(t *testing.T, path string, times []time.Duration) {
	t.Helper()
	slices.Sort(times)
	t.Logf("path=%s exchanges=%d payload_bytes=%d rtt_p50=%s rtt_p95=%s",
		path, len(times), payloadSize, times[(len(times)+1)/2-1], times[(len(times)*95+99)/100-1])
}
