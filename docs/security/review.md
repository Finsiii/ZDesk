# Security review

Review date 2026-12-13. Scope includes the ZDesk 0.1.x Linux host, Android
client, workspace requests, desktop control, and the embedded Tailscale
bridge. This is a maintainer review with independent advisory databases.
An external audit of the application is pending.

## Findings and evidence

| Area | Evidence | Status |
| --- | --- | --- |
| Rust dependencies | `cargo-audit 0.22.2` scanned 410 crates. The unfiltered scan reported `curve25519-dalek 4.1.3` under [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620). The x86-64 build selects the advisory's serial backend workaround in `.cargo/config.toml`. The transitive `pin-utils 0.1.1` maintenance warning [RUSTSEC-2026-0441](https://rustsec.org/advisories/RUSTSEC-2026-0441) is still open. | Mitigated for standard builds. Keep the workaround until upstream upgrades the dependency. |
| Embedded Tailscale | `govulncheck v1.11.0 -mode=binary` reported no known vulnerabilities in the Linux `libzdesk_tsnet.so` tested. | Linux binary scanned. Android native builds, vendor GPU libraries, Qt and system packages need separate coverage. |
| Pairing and desktop control | Tests cover mutual certificate pinning, one-time QR redemption, wrong host and unknown client rejection, capability-specific authorization, and revocation of a connected device. Capture requires the compositor authorization path or the user's authorized X11 session. | Covered by automated tests and source review. Portal behavior varies by compositor. |
| Remote shell | The host requires an explicit terminal grant. Tests cover grant denial, TTY dimensions, Unicode, Ctrl input, and cleanup. The PTY opens a supported installed shell under the Linux host account. Root execution is refused by the PTY implementation. | A terminal grant carries the privileges of that Linux account, including any privileges already available to it. |
| File access | Tests cover rooted path confinement, symlink and hard-link restrictions, read-only grants, transfer integrity, and revocation before an upload is published. | Covered by automated tests. |
| Local dashboard | The Unix socket lives in an owner-only directory, uses mode `0600`, and checks the caller's Unix UID. | Reviewed in source. |
| Android distribution | Release pairing and deep links use explicit trust and confirmation. Development builds expose debug-only test entry points. | Distribute signed release builds to ordinary users. |

Re-run the source and dependency checks with the pinned project toolchains.

```sh
cargo test --locked --workspace
cargo audit --deny yanked
cargo audit --deny yanked --ignore RUSTSEC-2026-0620
(cd integrations/tsnet &&
  go run golang.org/x/vuln/cmd/govulncheck@v1.11.0 -mode=binary ../../target/tsnet/libzdesk_tsnet.so)
```

The unfiltered Rust command reports the advisory above. The next command
evaluates the rest of the Rust dependency tree with that mitigation recorded.
The Go command requires a bridge built from the same checkout.

## Independent audit scope

A reviewer outside the development team should verify the exact source
revision and signed binaries. Prioritize device enrollment and revocation,
terminal and file authorization, desktop input and portal permissions, and
network and IPC resource limits. Include native JNI and Go boundaries and
review the release key and build workflows. Prefer isolated fixtures and
sanitized evidence. Use the [private security reporting policy](../../SECURITY.md)
for findings and record the reviewer, scope, version, and remediation status
once the review has happened.
