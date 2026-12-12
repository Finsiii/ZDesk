# Preview releases

The build workflow compiles and tests Linux and builds Android on GitHub's
runners. A `v0.1.x` tag must match the Cargo and Android versions. CI uploads
the Linux bundle and unsigned Android candidate as workflow artifacts.

Build release assets from the tagged revision. Use project release keys
stored outside the repository. Sign the Linux checksum with GPG and the APK
with the Android SDK's `apksigner`. Run `apksigner verify --print-certs` and
`sha256sum --check` before uploading the signed artifacts to a GitHub
prerelease.

The repository pins the portable Dalek backend on x86-64 through
`.cargo/config.toml`. RustSec documents this configuration as a mitigation
for the AVX-512 issue. Preserve those build flags when packaging and review the
exception when WebRTC updates its Curve25519 dependency. The audit still
reports the transitive maintenance notice for `pin-utils`.
[Dalek advisory](https://rustsec.org/advisories/RUSTSEC-2026-0620)
· [pin-utils advisory](https://rustsec.org/advisories/RUSTSEC-2026-0441)
