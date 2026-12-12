package main

import "C"

import (
	_ "tailscale.com/feature/androidbin"
	"tailscale.com/net/netmon"
)

//export zdesk_tsnet_android_network_changed
func zdesk_tsnet_android_network_changed(interfaceName *C.char) {
	if interfaceName == nil {
		return
	}
	netmon.UpdateLastKnownDefaultRouteInterface(boundedString(interfaceName, 64))
	handles.Lock()
	defer handles.Unlock()
	for _, n := range handles.nodes {
		if n.ctx.Err() != nil {
			continue
		}
		// Sys exposes the monitor for the pinned tsnet version. The monitor debounces events.
		if system := n.server.Sys(); system != nil {
			if monitor, ok := system.NetMon.GetOK(); ok {
				monitor.InjectEvent()
			}
		}
	}
}
