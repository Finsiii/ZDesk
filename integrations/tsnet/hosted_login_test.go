package main

import "testing"

func TestHostedLoginURL(t *testing.T) {
	for _, tc := range []struct {
		url  string
		want bool
	}{
		{"https://login.tailscale.com/a/device123", true},
		{"http://login.tailscale.com/a/device123", false},
		{"https://login.tailscale.com.attacker.invalid/a/device123", false},
		{"https://attacker.invalid@login.tailscale.com/a/device123", false},
		{"https://login.tailscale.com:444/a/device123", false},
		{"https://login.tailscale.com/a/device123?redirect_to=https://attacker.invalid", false},
		{"https://login.tailscale.com/a/device123#other", false},
		{"https://login.tailscale.com/a/oauth_authorize", false},
		{"https://login.tailscale.com/a/%2e%2e/admin", false},
		{"https://login.tailscale.com/a/", false},
	} {
		if got := validHostedLoginURL(tc.url); got != tc.want {
			t.Errorf("validHostedLoginURL(%q) = %t, want %t", tc.url, got, tc.want)
		}
	}
}
