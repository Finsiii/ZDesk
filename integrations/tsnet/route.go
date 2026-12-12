package main

import (
	"runtime"
	"sync"
	"sync/atomic"
	"time"

	"tailscale.com/net/netmon"
)

type routeRecovery struct {
	name     string
	sequence uint64
}

func (r *routeRecovery) change(name string, viable bool) uint64 {
	if !viable {
		r.name = ""
		return 0
	}
	if name == "" || name == r.name {
		return 0
	}
	r.name = name
	r.sequence++
	return r.sequence
}

func (n *node) watchDefaultRoute() {
	if runtime.GOOS != "linux" {
		return
	}
	system := n.server.Sys()
	monitor, monitored := system.NetMon.GetOK()
	magicsock, available := system.MagicSock.GetOK()
	if !monitored || !available {
		return
	}
	var mu sync.Mutex
	var pending atomic.Uint64
	state := routeRecovery{name: monitor.InterfaceState().DefaultRouteInterface}
	monitor.RegisterChangeCallback(func(delta *netmon.ChangeDelta) {
		mu.Lock()
		sequence := state.change(delta.DefaultRouteInterface, delta.DefaultInterfaceMaybeViable)
		if !delta.DefaultInterfaceMaybeViable || sequence != 0 {
			pending.Store(sequence)
		}
		mu.Unlock()
		if sequence == 0 {
			return
		}
		time.AfterFunc(time.Second, func() {
			if n.ctx.Err() == nil && pending.Load() == sequence {
				magicsock.Rebind()
				magicsock.ReSTUN("zdesk-default-route-restored")
				n.listenerEpoch.Store(sequence)
			}
		})
	})
}
