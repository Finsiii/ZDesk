# Preview releases

## Verify a downloaded Linux archive

Download the archive, its `.sha256` file, the `.sha256.asc` signature and
`zdesk-preview-linux-public.asc` from the same release. Check the public key's
fingerprint against the Linux signing fingerprint in the release notes, then
run these commands in the download folder.

```sh
archive=zdesk-0.1.4-linux-x86_64-release.tar.gz
gpg --show-keys --with-fingerprint zdesk-preview-linux-public.asc
gpg --import zdesk-preview-linux-public.asc
gpg --verify "$archive.sha256.asc" "$archive.sha256" &&
  sha256sum --check "$archive.sha256"
```

## Build and publish

The build workflow compiles and tests Linux and builds Android on GitHub's
runners. A `v0.1.x` tag must match the Cargo and Android versions. CI uploads
the Linux bundle and one unsigned Android APK per architecture as workflow
artifacts. Android release builds use R8 and resource shrinking. The
OpenH264 software decoder is included in debug builds for Waydroid.

Build release assets from the tagged revision. Use project release keys
stored outside the repository. Sign the Linux checksum with GPG and the APK
with the Android SDK's `apksigner`. Run `apksigner verify --print-certs` and
`sha256sum --check` before uploading the signed artifacts to a GitHub
prerelease. Name Android assets `zdesk-<version>-android-arm64-v8a.apk` and
`zdesk-<version>-android-x86_64.apk`, and keep the APK signing key consistent
across releases. Keep each architecture's R8 mapping file with the private
build records for interpreting crash reports.

The repository pins the portable Dalek backend on x86-64 through
`.cargo/config.toml`. RustSec documents this configuration as a mitigation
for the AVX-512 issue. Preserve those build flags when packaging and review the
exception when WebRTC updates its Curve25519 dependency. The audit still
reports the transitive maintenance notice for `pin-utils`.
[Dalek advisory](https://rustsec.org/advisories/RUSTSEC-2026-0620)
· [pin-utils advisory](https://rustsec.org/advisories/RUSTSEC-2026-0441)
