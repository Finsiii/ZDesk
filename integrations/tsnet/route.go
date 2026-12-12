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
	lostAt   time.Time
}

func (r *routeRecovery) change(name string, viable bool, now time.Time) (uint64, bool) {
	if !viable {
		if r.lostAt.IsZero() {
			r.lostAt = now
		}
		r.name = ""
		return 0, false
	}
	if name == "" || name == r.name {
		return 0, false
	}
	interrupted := !r.lostAt.IsZero() && now.Sub(r.lostAt) >= 3*time.Second
	r.lostAt = time.Time{}
	r.name = name
	r.sequence++
	return r.sequence, interrupted
}

func (n *node) watchDefaultRoute() {
	if runtime.GOOS != "linux" {
		return
	}
	system := n.server.Sys()
	monitor, monitored := system.NetMon.GetOK()
	if !monitored {
		return
	}
	var mu sync.Mutex
	var pending atomic.Uint64
	state := routeRecovery{name: monitor.InterfaceState().DefaultRouteInterface}
	monitor.RegisterChangeCallback(func(delta *netmon.ChangeDelta) {
		mu.Lock()
		sequence, interrupted := state.change(delta.DefaultRouteInterface, delta.DefaultInterfaceMaybeViable, time.Now())
		if delta.TimeJumped() && delta.DefaultInterfaceMaybeViable {
			if sequence == 0 {
				state.sequence++
				sequence = state.sequence
			}
			interrupted = true
		}
		if !delta.DefaultInterfaceMaybeViable || sequence != 0 {
			pending.Store(sequence)
		}
		mu.Unlock()
		if sequence == 0 {
			return
		}
		time.AfterFunc(time.Second, func() {
			if n.ctx.Err() != nil || pending.Load() != sequence {
				return
			}
			if interrupted {
				mu.Lock()
				defer mu.Unlock()
				if pending.Load() != sequence {
					return
				}
				n.outageEpoch.Store(sequence)
				return
			}
			n.refreshRoute("zdesk-default-route-restored")
		})
	})
}

func (n *node) refreshRoute(reason string) {
	if magicsock, ok := n.server.Sys().MagicSock.GetOK(); ok && n.ctx.Err() == nil {
		magicsock.Rebind()
		magicsock.ReSTUN(reason)
	}
}
