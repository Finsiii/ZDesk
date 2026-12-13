# Third-party credits

ZDesk's own source code is distributed under [Apache-2.0](LICENSE). The
components below have their own licenses and notices.

| Component | Use in ZDesk | Upstream notice |
| --- | --- | --- |
| Tailscale Inc and contributors | Embedded `tsnet` networking and DERP support | [BSD-3-Clause](licenses/Tailscale.txt) |
| The Go Authors | Go runtime in the `tsnet` bridge | [BSD-3-Clause](licenses/Go.txt) |
| Cisco Systems and contributors | OpenH264 software decoding in the Android debug Waydroid path | [BSD-2-Clause](licenses/OpenH264.txt) |
| Instrument Sans Project Authors | Interface font on Android and Linux | [SIL OFL 1.1](licenses/InstrumentSans.txt) |
| webrtc-rs contributors | Native WebRTC sessions and media | [MIT or Apache-2.0](https://github.com/webrtc-rs/webrtc) |
| GStreamer contributors | Linux capture, encoding, and decoding through system libraries and plugins | [GStreamer licensing](https://gstreamer.freedesktop.org/documentation/frequently-asked-questions/licensing.html) |
| NVIDIA | Optional sensor reads through the system NVIDIA Management Library | [NVML documentation](https://docs.nvidia.com/deploy/nvml-api/latest/index.html) |
| The Qt Company and Qt contributors | Native desktop UI linked against the system Qt runtime | [Qt licensing](https://www.qt.io/licensing/) |
| Android Open Source Project and AndroidX contributors | Jetpack Compose and Android integrations | [AndroidX licenses](https://android.googlesource.com/platform/frameworks/support/+/androidx-main/LICENSE.txt) |
| ZXing contributors | Android QR scanning and decoding | [Apache-2.0](https://github.com/zxing/zxing/blob/master/LICENSE) |
| Rust project and library contributors | Native client and host libraries | [Rust licenses](https://github.com/rust-lang/rust#license) |

The manifests and lockfiles record the dependency versions. Review the
licenses of transitive packages and the selected system plugins when
redistributing a bundle, especially if it includes Qt, GStreamer, or codecs.
