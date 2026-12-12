package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"golang.org/x/sys/unix"
	"tailscale.com/ipn"
	"tailscale.com/net/tsaddr"
	"tailscale.com/tsnet"
	"tailscale.com/types/logger"
)

const (
	startTimeout      = 15 * time.Second
	dialTimeout       = 6 * time.Second
	statusTimeout     = time.Second
	defaultControlURL = "https://controlplane.tailscale.com"
)

type config struct {
	StateDir   string `json:"state_dir"`
	Hostname   string `json:"hostname"`
	ControlURL string `json:"control_url"`
	AuthKey    string `json:"auth_key"`
}

type node struct {
	server *tsnet.Server
	ip     netip.Addr
	ctx    context.Context
	cancel context.CancelFunc
	lock   *os.File

	listenerEpoch atomic.Uint64
	outageEpoch   atomic.Uint64
}

type listener struct {
	owner int64
	node  *node
	conn  net.Listener
}

var handles = struct {
	sync.Mutex
	next      int64
	nodes     map[int64]*node
	listeners map[int64]*listener
}{nodes: make(map[int64]*node), listeners: make(map[int64]*listener)}

func tailnetIPv4(ip netip.Addr) bool { return tsaddr.IsTailscaleIPv4(ip) }

func parseConfig(raw string) (config, error) {
	var cfg config
	dec := json.NewDecoder(strings.NewReader(raw))
	dec.DisallowUnknownFields()
	err := dec.Decode(&cfg)
	if err != nil || dec.Decode(new(json.RawMessage)) != io.EOF {
		return config{}, errors.New("invalid Tailscale configuration")
	}
	if !filepath.IsAbs(cfg.StateDir) || cfg.Hostname == "" || len(cfg.Hostname) > 63 {
		return config{}, errors.New("Tailscale requires an absolute state path and hostname")
	}
	if cfg.ControlURL == "" {
		cfg.ControlURL = defaultControlURL
	}
	control, err := url.Parse(cfg.ControlURL)
	if err != nil || control.Hostname() == "" || control.User != nil || control.RawQuery != "" || control.Fragment != "" {
		return config{}, errors.New("invalid Tailscale coordination URL")
	}
	if control.Scheme != "https" {
		loopback, err := netip.ParseAddr(control.Hostname())
		if control.Scheme != "http" || err != nil || !loopback.IsLoopback() {
			return config{}, errors.New("the coordination URL must use HTTPS outside loopback")
		}
	}
	return cfg, nil
}

func startNode(raw string) (*node, error) {
	cfg, err := parseConfig(raw)
	if err != nil {
		return nil, err
	}
	n, err := newNode(cfg)
	if err != nil {
		return nil, err
	}
	deadline, stop := context.WithTimeout(n.ctx, startTimeout)
	defer stop()
	if _, err = n.server.Up(deadline); err != nil {
		n.close()
		return nil, err
	}
	n.ip, _ = n.server.TailscaleIPs()
	if !tailnetIPv4(n.ip) {
		n.close()
		return nil, errors.New("the Tailscale node did not receive an overlay IPv4 address")
	}
	n.watchDefaultRoute()
	return n, nil
}

func newNode(cfg config) (*node, error) {
	// The embedded node must never inherit credentials belonging to another service.
	for _, key := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN", "TS_AUDIENCE", "TSNET_FORCE_LOGIN"} {
		if os.Getenv(key) != "" {
			return nil, errors.New("ambient Tailscale enrollment settings are unsupported")
		}
	}
	lock, err := lockState(cfg.StateDir)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithCancel(context.Background())
	return &node{
		server: &tsnet.Server{
			Dir: cfg.StateDir, Hostname: cfg.Hostname, ControlURL: cfg.ControlURL,
			AuthKey: cfg.AuthKey, UserLogf: logger.Discard, Logf: logger.Discard,
		},
		ctx:    ctx,
		cancel: cancel,
		lock:   lock,
	}, nil
}

func startHostedNode(raw string) (*node, error) {
	cfg, err := parseConfig(raw)
	if err != nil {
		return nil, err
	}
	if cfg.AuthKey != "" || cfg.ControlURL != defaultControlURL {
		return nil, errors.New("interactive login requires the hosted Tailscale coordinator")
	}
	n, err := newNode(cfg)
	if err != nil {
		return nil, err
	}
	if err = n.server.Start(); err != nil {
		n.close()
		return nil, err
	}
	return n, nil
}

func (n *node) hostedLoginStatus() (bool, string, error) {
	client, err := n.server.LocalClient()
	if err != nil {
		return false, "", err
	}
	ctx, stop := context.WithTimeout(n.ctx, statusTimeout)
	defer stop()
	status, err := client.StatusWithoutPeers(ctx)
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) {
			return false, "", nil
		}
		return false, "", err
	}
	if status.BackendState == ipn.Running.String() {
		for _, ip := range status.TailscaleIPs {
			if tailnetIPv4(ip) {
				return true, "", nil
			}
		}
		return false, "", errors.New("the Tailscale node did not receive an overlay IPv4 address")
	}
	if status.AuthURL != "" && !validHostedLoginURL(status.AuthURL) {
		return false, "", errors.New("invalid Tailscale login URL")
	}
	return false, status.AuthURL, nil
}

func validHostedLoginURL(raw string) bool {
	token, ok := strings.CutPrefix(raw, "https://login.tailscale.com/a/")
	if !ok || len(token) == 0 || len(token) > 256 {
		return false
	}
	for _, c := range token {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

func lockState(dir string) (*os.File, error) {
	if err := os.MkdirAll(dir, 0700); err != nil {
		return nil, err
	}
	info, err := os.Lstat(dir)
	if err != nil {
		return nil, err
	}
	if stat, ok := info.Sys().(*syscall.Stat_t); !ok || !info.IsDir() || stat.Uid != uint32(os.Geteuid()) || info.Mode().Perm()&077 != 0 {
		return nil, errors.New("Tailscale state must use an owner-only directory")
	}
	path := filepath.Join(dir, "zdesk.lock")
	fd, err := unix.Open(path, unix.O_RDWR|unix.O_CREAT|unix.O_CLOEXEC|unix.O_NOFOLLOW|unix.O_NONBLOCK, 0600)
	if err != nil {
		return nil, err
	}
	var stat unix.Stat_t
	err = unix.Fstat(fd, &stat)
	if err != nil || stat.Mode&unix.S_IFMT != unix.S_IFREG || stat.Mode&077 != 0 || stat.Uid != uint32(os.Geteuid()) {
		unix.Close(fd)
		return nil, errors.New("invalid Tailscale state lock")
	}
	if err := unix.Flock(fd, unix.LOCK_EX|unix.LOCK_NB); err != nil {
		unix.Close(fd)
		return nil, err
	}
	return os.NewFile(uintptr(fd), path), nil
}

func (n *node) close() {
	n.cancel()
	n.server.Close()
	n.lock.Close()
}

func (n *node) dial(addr netip.AddrPort) (int, error) {
	ctx, stop := context.WithTimeout(n.ctx, dialTimeout)
	defer stop()
	conn, err := n.server.Dial(ctx, "tcp4", addr.String())
	if err != nil {
		return -1, err
	}
	return streamSocket(n.ctx, conn)
}

func (n *node) listen(port uint16) (net.Listener, error) {
	return n.server.Listen("tcp4", netip.AddrPortFrom(n.ip, port).String())
}

func (n *node) udp(remote netip.Addr) (int, uint16, error) {
	conn, err := n.server.ListenPacket("udp4", netip.AddrPortFrom(n.ip, 0).String())
	if err != nil {
		return -1, 0, err
	}
	addr, ok := conn.LocalAddr().(*net.UDPAddr)
	if !ok || addr.Port <= 0 || addr.Port > 65535 {
		conn.Close()
		return -1, 0, errors.New("invalid Tailscale UDP address")
	}
	fd, err := packetSocket(n.ctx, conn, remote)
	return fd, uint16(addr.Port), err
}

func (n *node) path(remote netip.Addr) int {
	client, err := n.server.LocalClient()
	if err != nil {
		return 0
	}
	ctx, stop := context.WithTimeout(n.ctx, statusTimeout)
	defer stop()
	status, err := client.Status(ctx)
	if err != nil {
		return 0
	}
	for _, peer := range status.Peer {
		if !slices.Contains(peer.TailscaleIPs, remote) || !peer.Active || peer.Protocol == "" {
			continue
		}
		switch {
		case peer.PeerRelay != "":
			return 3
		case peer.CurAddr != "":
			return 1
		case peer.Relay != "":
			return 2
		}
	}
	return 0
}

func registerNode(n *node) int64 {
	handles.Lock()
	defer handles.Unlock()
	handles.next++
	handles.nodes[handles.next] = n
	return handles.next
}

func findNode(handle int64) *node {
	handles.Lock()
	defer handles.Unlock()
	return handles.nodes[handle]
}

func closeNode(handle int64) {
	handles.Lock()
	n := handles.nodes[handle]
	delete(handles.nodes, handle)
	for key, listener := range handles.listeners {
		if listener.owner == handle {
			delete(handles.listeners, key)
		}
	}
	handles.Unlock()
	if n != nil {
		n.close()
	}
}

func registerListener(owner int64, n *node, conn net.Listener) int64 {
	handles.Lock()
	if handles.nodes[owner] != n {
		handles.Unlock()
		conn.Close()
		return -1
	}
	defer handles.Unlock()
	handles.next++
	handles.listeners[handles.next] = &listener{owner: owner, node: n, conn: conn}
	return handles.next
}

func findListener(handle int64) *listener {
	handles.Lock()
	defer handles.Unlock()
	return handles.listeners[handle]
}

func closeListener(handle int64) {
	handles.Lock()
	l := handles.listeners[handle]
	delete(handles.listeners, handle)
	handles.Unlock()
	if l != nil {
		l.conn.Close()
	}
}
