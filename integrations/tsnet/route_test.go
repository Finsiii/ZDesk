package main

import "testing"

func TestRouteRecoveryOnlyAfterDefaultRouteReturnsOrChanges(t *testing.T) {
	state := routeRecovery{name: "wifi"}
	for _, step := range []struct {
		name string
		up   bool
		want uint64
	}{
		{"wifi", true, 0},
		{"", false, 0},
		{"wifi", false, 0},
		{"wifi", true, 1},
		{"wifi", true, 0},
		{"ethernet", true, 2},
	} {
		if got := state.change(step.name, step.up); got != step.want {
			t.Fatalf("route %q, up=%v: epoch=%d, want %d", step.name, step.up, got, step.want)
		}
	}
}
