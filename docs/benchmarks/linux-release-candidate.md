# ZDesk 0.1.0 Linux release candidate

Measurements were taken on Arch Linux x86-64 with 12 logical CPUs and an
NVIDIA RTX 4050 Laptop GPU. The tests use synthetic X11 desktops and isolated
networks. Connection and first-frame times start when the CLI begins its
connection attempt. Host PSS is proportionally shared memory sampled from
Linux procfs. These figures do not measure one-way capture-to-display latency.

| Workload | Result |
| --- | --- |
| Software H.264, 960×540, headless X11, 105 s | 3,152 frames, 85 ms to connect, 168 ms to first frame |
| Software H.264, 960×540, direct WebRTC across two isolated NATs | 60 frames, 1,062 ms to connect, 3,326 ms to first frame |
| Software H.264, 960×540, forced TURN across two isolated NATs | 60 frames, 2,068 ms to connect, 3,477 ms to first frame |
| Software H.264, 960×540, 140 ms netem delay, 10 ms jitter, 0.5% loss | 90 frames, 2,983 ms to connect, 4,239 ms to first frame, 20,959 KiB idle PSS |
| NVENC, 1920×1080 at 60 FPS, two 4 s static runs | 252,756 KiB peak sampled host PSS, 2.55% mean host CPU across 12 logical CPUs |

The NVENC sample exceeded the project's 150 MB memory target. The sample size
is too small for a stable latency percentile. The TURN figures are from a
local relay fixture. They do not characterize public relay performance.

```sh
cargo build --locked --workspace --lib --bins
ZDESK_HEADLESS_TEST_SECONDS=105 scripts/test-headless.sh
ZDESK_SKIP_BUILD=1 scripts/test-internet.sh direct
ZDESK_SKIP_BUILD=1 scripts/test-internet.sh relay
ZDESK_NETEM_DELAY=140ms ZDESK_NETEM_JITTER=10ms ZDESK_NETEM_LOSS=0.5% \
  ZDESK_TEST_FRAMES=90 scripts/test-netem.sh
ZDESK_TEST_WIDTH=1920 ZDESK_TEST_HEIGHT=1080 ZDESK_TEST_FPS=60 \
  ZDESK_TEST_ENCODER=nvenc ZDESK_TEST_SECONDS=4 ZDESK_TEST_ITERATIONS=2 \
  scripts/benchmark-lan.sh
```

For direct and TURN tests, install Coturn and enable user and network
namespaces. For the NVENC run, supply an NVIDIA driver and a GStreamer build
with `nvh264enc`. Set the test-specific `ZDESK_TEST_SYSROOT` only if the test
dependencies live outside system directories.

## 1080p60 encoder comparison

The same isolated X11 motion workload ran for two six-second sessions per
encoder on the RTX 4050. Both used the Fixed profile and a 3,000 kbit/s target.

| Encoder | Peak sampled host PSS | Mean host CPU across 12 logical CPUs | Delivered video payload per session |
| --- | ---: | ---: | ---: |
| NVENC | 266,258 KiB | 3.71% | 2.32–2.35 MB |
| Vulkan Video | 148,481 KiB | 6.77% | 9.55 MB |

Both paths delivered 362 frames per session. Vulkan Video reduced host
memory by 44%. Its measured payload was about four times larger despite the
same bitrate target. The Vulkan path remains opt-in while driver rate
control and wider device compatibility are evaluated.

```sh
ZDESK_TEST_WIDTH=1920 ZDESK_TEST_HEIGHT=1080 ZDESK_TEST_FPS=60 \
  ZDESK_TEST_WORKLOAD=motion ZDESK_TEST_SECONDS=6 ZDESK_TEST_ITERATIONS=2 \
  ZDESK_TEST_ENCODER=vulkan scripts/benchmark-lan.sh
```

## Hybrid static region prototype

`python3 experiments/hybrid/compare.py` generates 90 synthetic workspace
frames and compares H.264 with H.264 plus one lossless PNG region. The
measured prototype used 42,747 bytes against 51,913 bytes for the H.264
baseline. The reconstructed terminal region matched the original pixels.
Its RGB mean absolute error fell from 1.586 to zero. The test does not
model changing terminal content, WebRTC signaling overhead, or transport
loss. It runs outside the live encoder and clients.
