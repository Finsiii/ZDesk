<p align="center">
  <img src="assets/brand/drawable-nodpi/zdesk_icon.png" width="224" height="224" alt="ZDesk logo">
</p>

# ZDesk

**Your Linux. Anywhere.**

Reach your Linux desktop, shell, files, and system metrics from a native client.
Pair Android with a QR code and choose exactly what that device can access.

**Embedded Tailscale is the default connection.** Use Native LAN on the same
network or a self-hosted VPS with your own ZDesk signaling server.

[![Release 0.1.x preview](https://img.shields.io/badge/release-0.1.x_preview-white?style=flat-square)](https://github.com/Finsiii/ZDesk/releases)
[![Rust](https://img.shields.io/badge/core-Rust-1b1b1b?logo=rust&style=flat-square)](#cargo-workspace)
[![Linux host](https://img.shields.io/badge/host-Linux-1b1b1b?logo=linux&style=flat-square)](#install-from-source)
[![Android client](https://img.shields.io/badge/client-Android-1b1b1b?logo=android&style=flat-square)](#android)

[Download](https://github.com/Finsiii/ZDesk/releases)
· [Pair a phone](#get-connected)
· [Install the Linux archive](#install-the-linux-archive)
· [Networking](#internet-connectivity)
· [Compatibility](docs/compatibility/linux.md)
· [Security](docs/security/review.md)
· [Benchmarks](docs/benchmarks/linux-release-candidate.md)

---

## Remote desktop and Zero Video workspace

| Mode | What it provides |
| --- | --- |
| Remote desktop | Native video and audio, remote controls, monitor selection, trackpad, and stream resolution up to 4K UHD on compatible hardware |
| Terminal | Opens an interactive Linux PTY in Zsh, with Bash or POSIX `sh` as a fallback. Includes ANSI colors, the native Android keyboard, and scrollback. |
| Files and system monitor | File browsing and transfers under the host's access policy, live metrics, an on-demand process list, and CPU/GPU temperatures and fan RPM where the Linux driver exposes sensors |

## Compatibility

Arch Linux x86-64 is the native development and preview packaging target.
Ubuntu 24.04 LTS and Debian 13 passed CLI workspace and software X11 desktop
tests in containers using the Ubuntu-built CI archive. Fedora, openSUSE, and
Linux Mint remain compatibility targets. See the tested compositor, GPU, and
client combinations in the [compatibility matrix](docs/compatibility/linux.md).

## Install the Linux archive

Download `zdesk-0.1.4-linux-x86_64-release.tar.gz` and its matching `.sha256`
file from [GitHub Releases](https://github.com/Finsiii/ZDesk/releases).
The preview bundle is built on Arch Linux for x86-64. It uses the installed
Qt 6 and GStreamer runtime. Wayland capture also needs PipeWire and the
desktop's ScreenCast portal.

If you're upgrading a running host, choose **Stop host** in the dashboard
before extracting the archive. Run these commands from the download folder.

```sh
cd ~/Downloads
archive=zdesk-0.1.4-linux-x86_64-release.tar.gz
sha256sum --check "$archive.sha256" &&
  mkdir -p "$HOME/.local" &&
  tar -xzf "$archive" -C "$HOME/.local" &&
  systemctl --user daemon-reload
```

Run `~/.local/bin/zdesk-dashboard`. You can also open **ZDesk Dashboard** from
your app menu when `~/.local/bin` is on your desktop session's `PATH`. The host
runs under your Linux user account.
The release also provides a signed checksum and the preview public key.
[Release verification and build instructions](docs/deployment/releases.md)

On Android, download `zdesk-0.1.4-android-arm64-v8a.apk` from the same release.
The signed ARM64 APK includes embedded Tailscale. For Waydroid or another
x86-64 Android device, follow the local build instructions below. A previous
APK installed through ADB may use a development signing key. Use the matching
development build to update that installation while keeping its saved pairing.

## Get connected

1. On Linux, install and open **ZDesk Dashboard** from the application menu.
2. Sign in to **Tailscale** in the dashboard. On Android, tap **Sign in to
   Tailscale** from **Devices** or **Add device** to join the same tailnet.
   ZDesk enables **Scan QR** after sign-in.
3. In the dashboard, select **Start host**. Under **Pair a phone**, choose the
   permissions and select **Show pairing QR**.
4. On Android, tap **Add device → Scan QR** and scan the dashboard.
5. Open **Remote desktop**, **Terminal**, **Files**, or **System monitor**, depending on the permissions granted.

For local connections or your own signaling server, see
[Native LAN and self-hosted VPS setup](#internet-connectivity).

If the phone cannot reach the host over Tailscale, check that the dashboard is
running the host and both devices are on the same tailnet. Show a fresh QR
after restarting the host.

Use **Devices → Remove** on the dashboard to revoke a phone. If that phone has an
active session, the host closes it. The owner approves capture through the
Linux desktop portal where required.

The physical Android flow has been used over Tailscale across separate Wi-Fi
networks. Native direct and forced TURN were verified in isolated NAT tests.
Native Windows validation and additional Linux compositor coverage are still in progress.

The process snapshot shows the host account's processes ordered by resident memory.
It includes the process name, PID, and memory usage.

Current hosts carry Terminal, Files, and System Monitor over a mutually
authenticated TLS stream inside Tailscale. Connection Doctor shows the
workspace transport and measured request response time.

## Install from source

Install Rust, CMake, Ninja, Qt 6.5+, GStreamer development packages and Go
matching `integrations/tsnet/go.mod`. From the repository root, run
`scripts/install-dashboard-linux.sh`. The installer puts the app in your
application menu and the service in your user systemd configuration.

## Linux host and test client

Build with Rust, a C toolchain, pkg-config and GStreamer development libraries.

```sh
cargo build --locked --workspace
cargo test --locked --workspace
target/debug/zdesk-host probe
```

Install the runtime plugins for your session and encoder. On Arch the software
X11 path needs GStreamer Base, Good and Ugly plugins and the video parser from
the Bad plugins. The test decoder additionally requires the Libav plugin and
the automated fixture uses Xvfb, xauth, xterm and xdotool. A host configured for
Wayland needs the ScreenCast portal and PipeWire. Wayland input additionally
requires a compositor with the RemoteDesktop portal.

To pair Android, run `target/debug/zdesk-host serve --pair control`, then open
**Scan QR** on the phone. For viewing access, use `--pair view`.

For manual configuration or the Linux test client, generate device identities and
exchange the public certificates with the device owner on a trusted channel.

```sh
umask 077
zdesk-host identity host.identity > host.cert
zdesk-client identity client.identity > client.cert
```

Run the host as the graphical session user. Replace the example with a real
private LAN address and an X display you are authorized to share. For Wayland,
use `--wayland` and select the monitor in the portal when the paired client
connects. Use `--viewer` for viewing permission, or `--controller` for view and
control. The foreground host can be stopped locally with Ctrl+C.

On Wayland, check `zdesk-host probe` before granting control. A portal with
`keyboard_and_pointer_available: true` can request both devices in the local
permission dialog. KDE KWin passed video and input tests with both native
clients. Hyprland 0.56.2 supports view through ScreenCast and control through
the optional ZDesk plugin. For a manually launched host, load the plugin and
pass `--wayland --hyprland-input --controller client.cert`.

```sh
zdesk-host serve --bind 192.168.1.10:47950 --identity host.identity \
  --controller client.cert --x11-display :99
zdesk-client test --address 192.168.1.10:47950 \
  --identity client.identity --host-cert host.cert --frames 60
```

The example systemd user unit in `deployment/systemd` uses files under
`~/.config/zdesk`. Put a numeric private bind address in `host.env` using
`ZDESK_BIND=192.168.1.10:47950`. Run it from the authorized graphical login
session. Stop the foreground host or user service before revoking a device.
Remove its trusted certificate from the host configuration and restart the
host to accept only the remaining devices.

## Android

The debug build requires JDK 17, Android SDK 36, NDK 27.0.12077973 and Rust
targets `x86_64-linux-android` and `aarch64-linux-android`.

```sh
rustup target add x86_64-linux-android aarch64-linux-android
ZDESK_BUILD_TSNET=1 scripts/build-android.sh
adb install -r clients/android/app/build/outputs/apk/debug/app-debug.apk
```

Add `ZDESK_ANDROID_ABI=arm64-v8a` to the build command for a smaller APK
for most physical Android devices. Use `x86_64` for that architecture, or leave
the variable unset to package both. Enroll the phone from Android settings.

To build an optimized release APK, set `ZDESK_ANDROID_VARIANT=release` and the
target `ZDESK_ANDROID_ABI`. The APK is written
to `clients/android/app/build/outputs/apk/release/app-release-unsigned.apk`.
Sign it with the Android release key using the SDK's [apksigner](https://developer.android.com/tools/apksigner).

```sh
ZDESK_ANDROID_VARIANT=release ZDESK_ANDROID_ABI=arm64-v8a ZDESK_BUILD_TSNET=1 scripts/build-android.sh
apksigner sign --ks release.jks --out zdesk-android-arm64-v8a.apk \
  clients/android/app/build/outputs/apk/release/app-release-unsigned.apk
apksigner verify --print-certs zdesk-android-arm64-v8a.apk
```

Use **Share my certificate** once to send the Android public certificate to the
host owner. The host must authorize that certificate for the requested access.

Add `--show-lan-link` to the Linux host’s `serve` command to print a LAN link
when it starts. For a host already running, export the same link with its actual
listening address and identity file.

```sh
zdesk-host lan-link --address 192.168.1.10:47950 --identity host.identity
```

Open the link from the host owner in Android, or copy it and choose
**Devices → Add device → Paste connection link**. Check the address and tap
**Connect**. Once authentication succeeds, the device appears on the Devices
screen. You can also enter the address and certificate manually from Add device.
**Forget device** removes that local entry. To revoke the phone’s access,
remove its certificate from the host allowlist.

The Android platform decoder is MediaCodec with Surface output. The debug APK's
Waydroid compatibility path uses OpenH264 with an Android native window.
Waydroid software decoding is separate from physical hardware verification.

For a local Waydroid demo, install the debug APK and run the launcher. It finds
a single connected Waydroid ADB device and its Linux bridge automatically. It verifies the app's
certificate, starts a Wayland host scoped to the bridge, and connects the app
at 1920×1080, 30 FPS, with an 8 Mbps encoder target.

```sh
scripts/run-waydroid-desktop.sh
```

Select a monitor in the system dialog. In ZDesk choose **Options → Full
screen** to hide the controls and system bars, then use Android Back to
return. Pass `controller` to request keyboard and pointer control on a compatible
desktop. If auto-detection fails, pass `ADB_SERIAL HOST_BRIDGE_IP` before the
optional access mode. On systems with locally staged GStreamer
plugins, set `ZDESK_TEST_SYSROOT` to that runtime directory.

Hyprland 0.56.2 can opt into the ZDesk input plugin when its portal offers
ScreenCast only. Build with headers that match the running compositor, load
the plugin in the graphical session, then opt into it for the controller:

```sh
make -C integrations/hyprland
hyprctl plugin load "$PWD/integrations/hyprland/zdesk-hyprland.so"
ZDESK_HYPRLAND_INPUT=1 scripts/run-waydroid-desktop.sh WAYDROID_ADB_SERIAL HOST_BRIDGE_IP controller
```

Choose one whole monitor in the ScreenCast dialog. For mirrored displays,
select the source monitor. Input ends when the desktop locks, the selected
monitor changes geometry, or the session ends.
Run `hyprctl dispatch zdesk-stop` to stop input locally. The plugin is built
for the exact Hyprland ABI and is loaded explicitly for the current login.
Normal RemoteDesktop portal control remains available on compatible desktops.

### Remember a monitor on Hyprland

Run this from the laptop's Hyprland desktop to approve a monitor before
connecting remotely.

```sh
mkdir -p "$HOME/.config/zdesk"
./target/debug/zdesk-host authorize-monitor \
  --token-file "$HOME/.config/zdesk/monitor-permission"
```

In the local picker, tick **Allow a restore token** before selecting the whole
monitor. Add `--monitor-permission "$HOME/.config/zdesk/monitor-permission"` to
the host command alongside `--wayland --hyprland-input`. If the file does not
exist yet, you can give the same approval during the first authenticated
controller session. ZDesk saves the portal token privately and rotates it
after each successful restore.

If Hyprland requests fresh approval after an output or permission change,
select the monitor locally again. To stop using saved approval, stop the host
and restart it without `--monitor-permission`. Keep the laptop's authorized
graphical session active for unattended control.

## Headless application workspace

`zdesk-headless` launches a Linux application in a fresh Xvfb display with its
own Xauthority cookie and D-Bus session. It requires Python with `os.pidfd_open`,
Linux 5.3 or newer, Xvfb, xauth, dbus-run-session, and the GStreamer x264 plugins.
In a source checkout, put the built host on PATH before launching it.

```sh
PATH="$PWD/target/debug:$PATH" deployment/linux/zdesk-headless \
  --bind 192.168.1.10:47950 --identity host.identity \
  --controller client.cert --size 1280x720 -- xterm
```

Use an address owned by the host. The default listener is loopback. Repeat
`--controller` or `--viewer` for each authorized client, and connect with the
same host certificate workflow used for LAN. Closing the application or
pressing Ctrl+C stops the workspace and removes the virtual display.
Ordinary headless workspaces can access the launching user's files. Add
`--private` to launch a packaged Linux application with a temporary home,
isolated network namespace and private D-Bus session. Private mode requires
bubblewrap and enabled user namespaces. The host keeps its network listener,
and the application receives only its dedicated X11 display. Private mode
does not share the user's home or retain application data after exit.

## Isolated tests

See the [Linux benchmark results](docs/benchmarks/linux-release-candidate.md)
for the measured workloads and replay commands.

```sh
scripts/test-linux-lan.sh
scripts/test-headless.sh
scripts/test-private-workspace.sh
ZDESK_TEST_ITERATIONS=10 ZDESK_TEST_FRAMES=180 scripts/test-linux-lan.sh
ZDESK_TEST_ENCODER=nvenc scripts/test-linux-lan.sh
scripts/test-netem.sh
scripts/test-input-release.sh
scripts/test-wayland-lan.sh
ZDESK_TEST_PIPEWIRE_UNLINK=2 scripts/test-wayland-lan.sh
scripts/test-waydroid.sh WAYDROID_ADB_SERIAL HOST_BRIDGE_IP
```

The X11 tests use a separate X server and Xauthority file. The Wayland test
starts a headless Sway and a private PipeWire instance. Set
`ZDESK_TEST_PIPEWIRE_UNLINK` to 1–3 to verify recovery from repeated link loss
within one WebRTC session. This requires `jq` and the PipeWire command-line
tools. The network impairment
test uses an isolated user and network namespace with configured subordinate IDs.
The Waydroid test listens on the explicit bridge address and authorizes only the
installed test app certificate. Run `scripts/benchmark-lan.sh` for
connection and first-frame percentiles. The optional Wine test runs the Windows
transport binary on Linux with `scripts/test-windows-wine.sh`.

## Internet connectivity

1. **Tailscale** is the default for new setups. The Android app and Linux host
   join the same tailnet using the embedded provider.
2. **Native LAN** connects devices on the same network. Select **Local network**
   in ZDesk Dashboard before starting the host, then pair the phone by QR.
3. **Self-hosted VPS** uses a connection profile from your own ZDesk signaling
   server. Choose it on Android under **Add device → Enter address and certificate
   manually** and paste the profile.

Outbound rendezvous supports direct connections and a Coturn fallback.
`scripts/test-internet.sh direct` and `scripts/test-internet.sh relay` exercise
those paths in an isolated network fixture. See the
[public relay setup](docs/deployment/internet.md) for the service units,
Coturn template, and endpoint profiles.

### Start the Linux host at graphical login

Turn on **This computer → Start at graphical login** in the installed
dashboard. The host uses the connection and account from its last start.
It can serve paired devices after graphical login, including after a reboot.

On Hyprland, `ZDESK_INSTALL_HYPRLAND_INPUT=1 scripts/install-dashboard-linux.sh`
builds and installs the compositor input plugin for the local Hyprland ABI.
The host starts the plugin when needed and the dashboard reports input
availability and whether a monitor permission has been saved. The portal
still decides whether the saved permission can be restored. If Hyprland runs
without an XDG autostart runner, add the login hook to its configuration.

```ini
exec-once = ~/.local/lib/zdesk/zdesk-dashboard-host --login
exec-shutdown = systemctl --user stop zdesk-dashboard-host.service
```

The hook checks the same dashboard toggle. Screen lock and compositor
authorization still apply.

When another trusted device opens a desktop session while the dashboard host
is busy, **This computer** displays the waiting device. Choose **Hand off**
to release the first session and admit the waiting device. The host continues
to share the same desktop and authorized monitor. The new client establishes
its own media connection and viewport.

In Android remote desktop, open **Options → Stream resolution** to select the
host default, 540p, 720p, 1080p, 1440p, or 4K UHD. The session reconnects
using the existing pairing. This changes the video canvas and leaves the Linux
display mode untouched. 1440p and 4K UHD run at up to 30 FPS and require a
compatible H.264 decoder. Lower-resolution sources are scaled up. Linux CLI
clients can test a preset using `zdesk-client test --stream-height 2160`.

On Linux with GStreamer Vulkan Video support, `zdesk-host serve --encoder vulkan`
selects the optional Vulkan H.264 path. The NVENC and software paths are also
available. See the [encoder comparison](docs/benchmarks/linux-release-candidate.md#1080p60-encoder-comparison).

## Desktop clients

Desktop clients share the Rust session core and Qt 6/QML interface. Install Qt
6.5 or later with Quick Widgets and Quick Controls, plus GStreamer 1.22 or later
with app, video and H.264 parser support.

On Linux, install a GStreamer H.264 decoder and the X11 video sink. The app
uses X11 or XWayland for video embedding. Use these commands from the repository
root.

```sh
cargo build --locked -p zdesk-client --lib
cmake -S clients/desktop -B target/desktop -G Ninja \
  -DZDESK_CORE_LIBRARY="$PWD/target/debug/libzdesk_client.so"
cmake --build target/desktop
target/desktop/zdesk-desktop
```

On Windows, use MinGW with Qt, GStreamer and the Rust GNU target from the same
architecture. With the Qt and GStreamer installations visible to CMake and
pkg-config, run the following in a MinGW shell.

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --locked -p zdesk-client --lib --target x86_64-pc-windows-gnu
cmake -S clients/desktop -B target/desktop-windows -G Ninja \
  -DZDESK_CORE_LIBRARY="$PWD/target/x86_64-pc-windows-gnu/debug/zdesk_client.dll" \
  -DZDESK_CORE_IMPLIB="$PWD/target/x86_64-pc-windows-gnu/debug/libzdesk_client.dll.a"
cmake --build target/desktop-windows
```

The Windows pipeline uses the GStreamer D3D11 sink and prefers the D3D11 H.264
decoder. It can use the Libav decoder when hardware decoding is unavailable.
Run the executable with the Qt and GStreamer runtime directories on its path.

## Build a Linux archive

Build on the Linux distribution you intend to run on. The archive includes
the Rust host, Qt client and dashboard, signaling binary, headless launcher,
desktop entries, and systemd user units. Install compatible Qt, GStreamer and runtime plugins
on the destination machine.

```sh
cargo build --locked --workspace --release --lib --bins
ZDESK_PACKAGE_TSNET=1 scripts/package-linux.sh
```

The script prints the archive path and writes a matching `.sha256` file.
For a signed distribution, set `ZDESK_SIGNING_KEY` to a key in your GPG keyring
before packaging. Verify the signed checksum with the expected signer’s
public key before checking or extracting the archive.

```sh
gpg --verify "$archive.sha256.asc" "$archive.sha256"
sha256sum --check "$archive.sha256"
```

Run these commands in the archive directory with `archive` set to its filename.
For desktop menu and user-service integration, follow [Install the Linux
archive](#install-the-linux-archive). For removal, stop the service and remove
the paths listed in the archive. Device certificates and settings are stored
separately under the user's configuration directory.

## Cargo workspace

| Crate | Responsibility |
| --- | --- |
| `zdesk-protocol` | Wire records and protocol validation |
| `zdesk-security` | Device identity and credential storage |
| `zdesk-session` | Bounded workspace request ordering |
| `zdesk-core` | Shared pairing, signaling, transports, and WebRTC media |
| `zdesk-host-linux` | Linux daemon, capture, input, encoding, and workspace operations |
| `zdesk-client` | Shared client lifecycle, native FFI, Android JNI, and CLI |
| `zdesk-signaling` | Self-hosted rendezvous server |

## License and credits

ZDesk's source code uses the [Apache License 2.0](LICENSE). See
[third-party credits](THIRD_PARTY.md) for Tailscale, Qt, GStreamer, OpenH264,
Instrument Sans, and other components. Report security issues privately using
the [security policy](SECURITY.md).
