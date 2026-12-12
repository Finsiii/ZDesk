package main

/*
#include <stdint.h>
#include <string.h>
*/
import "C"

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"syscall"
	"time"
	"unsafe"
)

const (
	maxConfigLength  = 8192
	maxAddressLength = 32
	invalidHandle    = -1
	timedOut         = -2
	stateBusy        = -3
)

func main() {}

func boundedString(input *C.char, limit int) string {
	if input == nil {
		return ""
	}
	n := C.strnlen(input, C.size_t(limit+1))
	if n > C.size_t(limit) {
		return ""
	}
	return C.GoStringN(input, C.int(n))
}

//export zdesk_tsnet_start
func zdesk_tsnet_start(configJSON *C.char, ipv4Out *C.uint8_t) C.int64_t {
	if ipv4Out == nil {
		return invalidHandle
	}
	node, err := startNode(boundedString(configJSON, maxConfigLength))
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) {
			return timedOut
		}
		if errors.Is(err, syscall.EWOULDBLOCK) {
			return stateBusy
		}
		return invalidHandle
	}
	writeIPv4(ipv4Out, node.ip)
	return C.int64_t(registerNode(node))
}

//export zdesk_tsnet_login_start
func zdesk_tsnet_login_start(configJSON *C.char) C.int64_t {
	node, err := startHostedNode(boundedString(configJSON, maxConfigLength))
	if err != nil {
		return invalidHandle
	}
	return C.int64_t(registerNode(node))
}

//export zdesk_tsnet_login_poll
func zdesk_tsnet_login_poll(handle C.int64_t, urlOut *C.char, capacity C.size_t) C.int {
	node := findNode(int64(handle))
	if node == nil || node.ip.IsValid() {
		return invalidHandle
	}
	ready, authURL, err := node.hostedLoginStatus()
	if err != nil {
		return invalidHandle
	}
	if ready {
		return 1
	}
	if authURL == "" {
		return 0
	}
	if urlOut == nil || C.size_t(len(authURL)) > capacity {
		return invalidHandle
	}
	copy(unsafe.Slice((*byte)(unsafe.Pointer(urlOut)), len(authURL)), authURL)
	return C.int(len(authURL))
}

//export zdesk_tsnet_close
func zdesk_tsnet_close(handle C.int64_t) {
	closeNode(int64(handle))
}

//export zdesk_tsnet_outage_epoch
func zdesk_tsnet_outage_epoch(handle C.int64_t) C.uint64_t {
	if n := findNode(int64(handle)); n != nil {
		return C.uint64_t(n.outageEpoch.Load())
	}
	return 0
}

//export zdesk_tsnet_refresh_route
func zdesk_tsnet_refresh_route(handle C.int64_t) {
	if n := findNode(int64(handle)); n != nil {
		n.refreshRoute("zdesk-peer-unreachable")
	}
}

//export zdesk_tsnet_dial
func zdesk_tsnet_dial(handle C.int64_t, remoteAddress *C.char) C.int {
	return dial(handle, remoteAddress, dialTimeout)
}

//export zdesk_tsnet_dial_fast
func zdesk_tsnet_dial_fast(handle C.int64_t, remoteAddress *C.char) C.int {
	return dial(handle, remoteAddress, 3*time.Second)
}

func dial(handle C.int64_t, remoteAddress *C.char, deadline time.Duration) C.int {
	node := findNode(int64(handle))
	addr, err := netip.ParseAddrPort(boundedString(remoteAddress, maxAddressLength))
	if node == nil || err != nil || !tailnetIPv4(addr.Addr()) || addr.Port() == 0 {
		return invalidHandle
	}
	fd, err := node.dial(addr, deadline)
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) {
			return timedOut
		}
		return invalidHandle
	}
	return C.int(fd)
}

//export zdesk_tsnet_listen
func zdesk_tsnet_listen(handle C.int64_t, port C.uint16_t) C.int64_t {
	node := findNode(int64(handle))
	if node == nil || port == 0 {
		return invalidHandle
	}
	listener, err := node.listen(uint16(port))
	if err != nil {
		return invalidHandle
	}
	return C.int64_t(registerListener(int64(handle), node, listener))
}

//export zdesk_tsnet_accept
func zdesk_tsnet_accept(handle C.int64_t, remoteIPv4 *C.uint8_t) C.int {
	listener := findListener(int64(handle))
	if listener == nil || remoteIPv4 == nil {
		return invalidHandle
	}
	for {
		conn, err := listener.conn.Accept()
		if err != nil {
			return invalidHandle
		}
		addr, ok := conn.RemoteAddr().(*net.TCPAddr)
		if !ok || !tailnetIPv4(addr.AddrPort().Addr().Unmap()) {
			conn.Close()
			continue
		}

		fd, err := streamSocket(listener.node.ctx, conn)
		if err != nil {
			return invalidHandle
		}
		writeIPv4(remoteIPv4, addr.AddrPort().Addr().Unmap())
		return C.int(fd)
	}
}

//export zdesk_tsnet_close_listener
func zdesk_tsnet_close_listener(handle C.int64_t) {
	closeListener(int64(handle))
}

//export zdesk_tsnet_udp
func zdesk_tsnet_udp(handle C.int64_t, remoteIPv4 *C.uint8_t, localPort *C.uint16_t) C.int {
	node := findNode(int64(handle))
	remote := readIPv4(remoteIPv4)
	if node == nil || localPort == nil || !tailnetIPv4(remote) {
		return invalidHandle
	}
	fd, port, err := node.udp(remote)
	if err != nil {
		return invalidHandle
	}
	*localPort = C.uint16_t(port)
	return C.int(fd)
}

//export zdesk_tsnet_path
func zdesk_tsnet_path(handle C.int64_t, remoteIPv4 *C.uint8_t) C.int {
	node := findNode(int64(handle))
	remote := readIPv4(remoteIPv4)
	if node == nil || !tailnetIPv4(remote) {
		return 0
	}
	return C.int(node.path(remote))
}

// ABI: the caller must supply exactly four accessible bytes for IPv4 arguments.
func readIPv4(input *C.uint8_t) netip.Addr {
	if input == nil {
		return netip.Addr{}
	}
	return netip.AddrFrom4(*(*[4]byte)(unsafe.Pointer(input)))
}

func writeIPv4(output *C.uint8_t, addr netip.Addr) {
	*(*[4]byte)(unsafe.Pointer(output)) = addr.As4()
}
