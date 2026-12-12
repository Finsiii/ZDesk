package main

import (
	"testing"
	"time"
)

func TestRouteRecoveryOnlyAfterDefaultRouteReturnsOrChanges(t *testing.T) {
	state := routeRecovery{name: "wifi"}
	t0 := time.Unix(1, 0)
	for second, step := range []struct {
		name   string
		up     bool
		want   uint64
		outage bool
	}{
		{"wifi", true, 0, false},
		{"", false, 0, false},
		{"wifi", false, 0, false},
		{"wifi", true, 1, false},
		{"wifi", true, 0, false},
		{"ethernet", true, 2, false},
		{"", false, 0, false},
		{"", false, 0, false},
		{"", false, 0, false},
		{"ethernet", true, 3, true},
	} {
		if got, outage := state.change(step.name, step.up, t0.Add(time.Duration(second)*time.Second)); got != step.want || outage != step.outage {
			t.Fatalf("route %q, up=%v: epoch=%d outage=%t, want %d %t", step.name, step.up, got, outage, step.want, step.outage)
		}
	}
}
