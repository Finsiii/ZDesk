package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"

	"zdesk.dev/integrations/tsnet/internal/testfixture"
)

type nodeConfig struct {
	StateDir   string `json:"state_dir"`
	Hostname   string `json:"hostname"`
	ControlURL string `json:"control_url"`
	AuthKey    string `json:"auth_key"`
}

func writePrivate(path string, value any) error {
	file, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	writeErr := json.NewEncoder(file).Encode(value)
	return errors.Join(writeErr, file.Close())
}

func run(dir string) error {
	if !filepath.IsAbs(dir) {
		return errors.New("provide an absolute fixture config directory")
	}
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	info, err := os.Lstat(dir)
	if err != nil {
		return err
	}
	if stat, ok := info.Sys().(*syscall.Stat_t); !ok || !info.IsDir() || stat.Uid != uint32(os.Geteuid()) || info.Mode().Perm()&077 != 0 {
		return errors.New("the fixture config directory must be owner-only")
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	network, err := testfixture.Start()
	if err != nil {
		return err
	}
	defer network.Close()

	for _, role := range []string{"host", "client"} {
		config := nodeConfig{
			StateDir:   filepath.Join(dir, role+"-state"),
			Hostname:   "zdesk-fixture-" + role,
			ControlURL: network.URL,
			AuthKey:    network.AuthKey,
		}
		if err := writePrivate(filepath.Join(dir, role+".json"), config); err != nil {
			return err
		}
	}
	if err := writePrivate(filepath.Join(dir, "ports.json"), network.Ports); err != nil {
		return err
	}
	fmt.Println("Tailscale loopback fixture ready")
	<-ctx.Done()
	return nil
}

func main() {
	dir := flag.String("config-dir", "", "absolute owner-only directory for the generated configs")
	flag.Parse()
	if err := run(*dir); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
