package main

import (
	"context"
	"encoding/binary"
	"io"
	"net"
	"net/netip"
	"os"

	"golang.org/x/sys/unix"
)

const (
	packetHeaderSize = 2
	maxDatagramSize  = 2048
)

func makeSocketPair(socketType int) (int, *net.UnixConn, error) {
	fds, err := unix.Socketpair(unix.AF_UNIX, socketType|unix.SOCK_CLOEXEC|unix.SOCK_NONBLOCK, 0)
	if err != nil {
		return -1, nil, err
	}
	goFile := os.NewFile(uintptr(fds[1]), "zdesk-tsnet")
	local, err := net.FileConn(goFile)
	goFile.Close()
	if err != nil {
		unix.Close(fds[0])
		return -1, nil, err
	}
	return fds[0], local.(*net.UnixConn), nil
}

func streamSocket(ctx context.Context, remote net.Conn) (int, error) {
	fd, local, err := makeSocketPair(unix.SOCK_STREAM)
	if err != nil {
		remote.Close()
		return -1, err
	}
	go relayStream(ctx, local, remote)
	return fd, nil
}

func relayStream(ctx context.Context, local, remote net.Conn) {
	closePair := func() {
		local.Close()
		remote.Close()
	}
	stop := context.AfterFunc(ctx, closePair)
	defer stop()
	defer closePair()
	done := make(chan struct{})
	copyHalf := func(dst, src net.Conn) {
		if _, err := io.Copy(dst, src); err != nil {
			closePair()
		} else if half, ok := dst.(interface{ CloseWrite() error }); ok {
			half.CloseWrite()
		} else {
			dst.Close()
		}
	}
	go func() {
		defer close(done)
		copyHalf(remote, local)
	}()
	copyHalf(local, remote)
	<-done
}

func packetSocket(ctx context.Context, packet net.PacketConn, remote netip.Addr) (int, error) {
	fd, local, err := makeSocketPair(unix.SOCK_SEQPACKET)
	if err != nil {
		packet.Close()
		return -1, err
	}
	go relayPackets(ctx, local, packet, remote)
	return fd, nil
}

func relayPackets(ctx context.Context, local *net.UnixConn, packet net.PacketConn, remote netip.Addr) {
	closePair := func() {
		local.Close()
		packet.Close()
	}
	stop := context.AfterFunc(ctx, closePair)
	defer stop()
	done := make(chan struct{})
	go func() {
		defer close(done)
		defer closePair()
		var frame [packetHeaderSize + maxDatagramSize + 1]byte
		for {
			size, sender, err := packet.ReadFrom(frame[packetHeaderSize:])
			if err != nil {
				return
			}
			addr, ok := sender.(*net.UDPAddr)
			if !ok || addr.AddrPort().Addr().Unmap() != remote || addr.Port <= 0 || addr.Port > 65535 || size > maxDatagramSize {
				continue
			}
			binary.BigEndian.PutUint16(frame[:], uint16(addr.Port))
			if _, err := local.Write(frame[:packetHeaderSize+size]); err != nil {
				return
			}
		}
	}()

	var frame [packetHeaderSize + maxDatagramSize + 1]byte
	for {
		size, err := local.Read(frame[:])
		if err != nil || size == 0 {
			break
		}
		if size < packetHeaderSize || size > packetHeaderSize+maxDatagramSize {
			continue
		}
		port := binary.BigEndian.Uint16(frame[:])
		if port == 0 {
			continue
		}
		addr := net.UDPAddrFromAddrPort(netip.AddrPortFrom(remote, port))
		if _, err := packet.WriteTo(frame[packetHeaderSize:size], addr); err != nil {
			break
		}
	}
	closePair()
	<-done
}
