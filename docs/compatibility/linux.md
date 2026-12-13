# Compatibility matrix

ZDesk supports Linux hosts. The rows below describe what was actually
exercised, with the test environment called out. The published preview
archive is built on Arch Linux x86-64. The Ubuntu-built CI archive is a
different artifact and is the one used for the container tests below.

## Linux distributions

| Distribution | Architecture | Evidence | Open coverage |
| --- | --- | --- | --- |
| Arch Linux | x86-64 | Native dashboard and host on a physical Hyprland laptop. Wayland capture, input, NVENC, Android pairing, and workspace have been exercised. X11 software H.264 was tested separately. | Other Arch hardware and compositor versions. |
| Ubuntu 24.04 LTS | x86-64 | GitHub Actions builds the host and Qt client and runs X11, handoff and workspace checks. The Ubuntu CI archive was also tested in an Ubuntu 24.04 container. | Native graphical login, Wayland portals, GPU acceleration, and installation of the Arch-built archive. |
| Debian 13 | x86-64 | The Ubuntu CI archive was tested in a Debian 13 container for headless workspace and an Xvfb desktop with software H.264 and input. | Building a Debian-specific archive, graphical login, Wayland portals, and GPU acceleration. |
| Fedora, openSUSE, Linux Mint | x86-64 | Compatibility targets. | Runtime and package verification pending. |
| Linux host on ARM64 | ARM64 | Compatibility target. | Native build and runtime verification pending. |

The container tests used the [Ubuntu CI build for commit `613d745`](https://github.com/Finsiii/ZDesk/actions/runs/49055466601).
They bring their own X server and use the laptop's Linux kernel through the
container. They check starting the binaries, authenticated terminal and file
operations, desktop video and input, handoff, and active workspace revocation.

```sh
gh run download 49055466601 -n linux-x86_64
scripts/test-linux-compat.sh zdesk-0.1.3-linux-x86_64-release.tar.gz ubuntu
scripts/test-linux-compat.sh zdesk-0.1.3-linux-x86_64-release.tar.gz debian
```

## Compositor and hardware

| Configuration | Verified coverage |
| --- | --- |
| X11 and Xvfb | Software H.264, keyboard and pointer input, and session handoff. |
| Hyprland 0.56.2 | Wayland ScreenCast and PipeWire. Remote control was exercised with the optional ZDesk input plugin built for the local Hyprland ABI. |
| KDE Plasma KWin | Previous isolated Wayland video and input tests passed with Linux and Android clients. |
| Sway with private PipeWire | Previous private workspace fixture passed. Standalone Wayland input and portal combinations still need broader coverage. |
| GNOME and COSMIC | Portal and remote input coverage pending. |
| NVIDIA RTX 4050 Laptop GPU | NVENC and the optional Vulkan H.264 path benchmarked on Arch. [Encoder measurements](../benchmarks/linux-release-candidate.md) |
| Software encoder | x264 exercised on Arch and in the Ubuntu and Debian X11 fixtures. |
| Intel and AMD hardware encoding | VA-API is detected when available. Current full-session measurements across these devices are pending. |
| Host sensors | CPU and GPU temperatures and fan RPM depend on read-only Linux sensors. ZDesk can also read an NVIDIA GPU temperature through NVML when Linux reports that device active. Fan RPM depends on firmware and driver support. [Linux hwmon interface](https://docs.kernel.org/hwmon/sysfs-interface.html) · [NVIDIA NVML](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html) |

## Clients

| Configuration | Verified coverage |
| --- | --- |
| Android ARM64 | Physical Realme RMX3521, hardware MediaCodec H.264, remote input and workspace over Tailscale in earlier live tests. |
| Android x86-64 Waydroid | Debug build with OpenH264, QR pairing, video, input, and workspace tests. |
| Native Linux desktop and CLI | Qt and CLI smoke tests on Linux. Container rows above cover the CLI rather than a desktop login. |
| Windows x86-64 | Client core CI builds and tests. Native graphical and GPU validation is pending. |
