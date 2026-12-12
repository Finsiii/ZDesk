// Package testfixture runs loopback-only coordination, DERP and STUN servers.
package testfixture

import (
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/hex"
	"errors"
	"math/big"
	"net"
	"net/http/httptest"
	"sync"
	"time"

	"tailscale.com/derp/derpserver"
	"tailscale.com/net/stun"
	"tailscale.com/tailcfg"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
	"tailscale.com/types/logger"
)

const loopback = "127.0.0.1"

type Ports struct {
	Control int `json:"control"`
	DERP    int `json:"derp"`
	STUN    int `json:"stun"`
}

type Network struct {
	URL     string
	AuthKey string
	Ports   Ports
	stop    func()
	once    sync.Once
}

func (n *Network) Close() { n.once.Do(n.stop) }

func Start() (*Network, error) {
	cert, err := certificate()
	if err != nil {
		return nil, err
	}
	relay := derpserver.New(key.NewNode(), logger.Discard)
	derp := httptest.NewUnstartedServer(derpserver.Handler(relay))
	derpPort, err := serverPort(derp)
	if err != nil {
		derp.Close()
		relay.Close()
		return nil, err
	}
	derp.TLS = &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12}
	derp.StartTLS()
	stun, err := stunSocket()
	if err != nil {
		derp.Close()
		relay.Close()
		return nil, err
	}

	var rawKey [24]byte
	rand.Read(rawKey[:])
	authKey := hex.EncodeToString(rawKey[:])
	fingerprint := sha256.Sum256(cert.Certificate[0])
	node := &tailcfg.DERPNode{
		Name:     "zdesk-fixture",
		RegionID: 1,
		HostName: loopback,
		CertName: "sha256-raw:" + hex.EncodeToString(fingerprint[:]),
		IPv4:     loopback,
		IPv6:     "none",
		STUNPort: stun.port,
		DERPPort: derpPort,
	}
	control := &testcontrol.Server{
		DERPMap: &tailcfg.DERPMap{
			Regions: map[tailcfg.DERPRegionID]*tailcfg.DERPRegion{1: {RegionID: 1, RegionCode: "test", Nodes: []*tailcfg.DERPNode{node}}},
		},
		RequireAuthKey: authKey,
		Logf:           logger.Discard,
	}
	server := httptest.NewUnstartedServer(control)
	controlPort, err := serverPort(server)
	closeAll := func() {
		server.Close()
		stun.close()
		derp.Close()
		relay.Close()
	}
	if err != nil {
		closeAll()
		return nil, err
	}
	control.HTTPTestServer = server
	server.Start()

	return &Network{
		URL:     server.URL,
		AuthKey: authKey,
		Ports:   Ports{Control: controlPort, DERP: derpPort, STUN: stun.port},
		stop:    closeAll,
	}, nil
}

func serverPort(server *httptest.Server) (int, error) {
	addr, ok := server.Listener.Addr().(*net.TCPAddr)
	if !ok || addr.IP.String() != loopback {
		return 0, errors.New("fixture requires IPv4 loopback")
	}
	return addr.Port, nil
}

type stunServer struct {
	port  int
	close func()
}

func stunSocket() (stunServer, error) {
	packet, err := (&net.ListenConfig{}).ListenPacket(context.Background(), "udp4", loopback+":0")
	if err != nil {
		return stunServer{}, err
	}
	udp := packet.(*net.UDPConn)
	done := make(chan struct{})
	go func() {
		defer close(done)
		var buf [2048]byte
		for {
			size, from, err := udp.ReadFromUDPAddrPort(buf[:])
			if err != nil {
				return
			}
			transaction, err := stun.ParseBindingRequest(buf[:size])
			if err != nil {
				continue
			}
			if _, err := udp.WriteToUDPAddrPort(stun.Response(transaction, from), from); err != nil {
				return
			}
		}
	}()
	return stunServer{port: udp.LocalAddr().(*net.UDPAddr).Port, close: func() {
		udp.Close()
		<-done
	}}, nil
}

func certificate() (tls.Certificate, error) {
	public, private, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return tls.Certificate{}, err
	}
	now := time.Now()
	leaf := x509.Certificate{
		SerialNumber: big.NewInt(1),
		NotBefore:    now.Add(-time.Minute),
		NotAfter:     now.Add(time.Hour),
		KeyUsage:     x509.KeyUsageDigitalSignature,
		ExtKeyUsage:  []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
		IPAddresses:  []net.IP{net.ParseIP(loopback)},
	}
	raw, err := x509.CreateCertificate(rand.Reader, &leaf, &leaf, public, private)
	if err != nil {
		return tls.Certificate{}, err
	}
	return tls.Certificate{Certificate: [][]byte{raw}, PrivateKey: private}, nil
}
