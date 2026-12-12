#!/usr/bin/env python3
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time

from PIL import Image, ImageChops, ImageDraw, ImageFont, ImageStat

SIZE = (960, 544)
REGION = (32, 32, 480, 224)
FRAME_BYTES = SIZE[0] * SIZE[1] * 3
FRAME_COUNT = 90
FPS = 30
BACKGROUND = (16, 23, 34)


def workspace():
    image = Image.new("RGB", SIZE, BACKGROUND)
    draw = ImageDraw.Draw(image)
    font = ImageFont.load_default(size=14)
    draw.rectangle(REGION, fill=(24, 30, 46))
    lines = [
        ("$ cargo test --workspace", "#78c9b7"),
        ("   Compiling zdesk-host-linux v0.1.0", "#e8eaf3"),
        ("    Finished test profile in 5.24s", "#e8eaf3"),
        ("test video::reorder_handles_wraparound ... ok", "#b6bbda"),
        ("test workspace::separate_grants ... ok", "#b6bbda"),
        ("test result: ok. 84 passed", "#78c9b7"),
    ]
    for row, (line, color) in enumerate(lines):
        draw.text((45, 49 + row * 24), line, fill=color, font=font)
    draw.rectangle((544, 32, 928, 512), fill=(42, 54, 71))
    return image


def frame(static, index):
    image = static.copy()
    draw = ImageDraw.Draw(image)
    for row in range(7):
        left = 552 + ((index * 9 + row * 37) % 313)
        top = 58 + row * 64
        draw.rectangle((left, top, left + 56, top + 39), fill=(89 + row * 17, 175, 226))
    return image


def encode(path, static):
    command = [
        "ffmpeg", "-v", "error", "-y", "-threads", "2", "-f", "rawvideo", "-pixel_format", "rgb24",
        "-video_size", f"{SIZE[0]}x{SIZE[1]}", "-framerate", str(FPS), "-i", "pipe:0",
        "-c:v", "libx264", "-threads", "2", "-preset", "ultrafast", "-tune", "zerolatency",
        "-crf", "33", "-g", "60", "-pix_fmt", "yuv420p", "-f", "h264", str(path),
    ]
    started = time.monotonic()
    with subprocess.Popen(command, stdin=subprocess.PIPE) as process:
        with process.stdin as sink:
            for index in range(FRAME_COUNT):
                sink.write(frame(static, index).tobytes())
        if process.wait():
            raise RuntimeError("H.264 encode failed")
    return time.monotonic() - started


def inspect(path, expected, patch=None):
    command = [
        "ffmpeg", "-v", "error", "-threads", "2", "-i", str(path),
        "-threads", "2", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
    ]
    count = 0
    error = 0.0
    composite_seconds = 0.0
    with subprocess.Popen(command, stdout=subprocess.PIPE) as process:
        with process.stdout as source:
            while data := source.read(FRAME_BYTES):
                image = Image.frombytes("RGB", SIZE, data)
                if patch is not None:
                    started = time.process_time()
                    image.paste(patch, REGION[:2])
                    composite_seconds += time.process_time() - started
                error += sum(ImageStat.Stat(ImageChops.difference(image.crop(REGION), expected)).mean) / 3
                count += 1
        if process.wait() or count != FRAME_COUNT:
            raise RuntimeError(f"Expected {FRAME_COUNT} decoded frames, received {count}")
    return error / count, composite_seconds * 1000 / count


def run(output):
    output.mkdir(parents=True, exist_ok=True)
    baseline = output / "video-only.h264"
    motion = output / "hybrid-motion.h264"
    static_tile = output / "hybrid-static.png"
    static = workspace()
    expected = static.crop(REGION)
    expected.save(static_tile, optimize=True)
    quantized_only = encode(baseline, static)
    static.paste(BACKGROUND, REGION)
    hybrid = encode(motion, static)
    baseline_error, _ = inspect(baseline, expected)
    with Image.open(static_tile) as patch:
        hybrid_error, composite_ms = inspect(motion, expected, patch)
    if hybrid_error != 0.0:
        raise RuntimeError("The decoded static region did not match the original pixels")
    return {
        "frames": FRAME_COUNT,
        "resolution": SIZE,
        "fps": FPS,
        "static_region": REGION,
        "video_only_bytes": baseline.stat().st_size,
        "hybrid_bytes": motion.stat().st_size + static_tile.stat().st_size,
        "video_only_static_region_mean_absolute_error": round(baseline_error, 4),
        "hybrid_static_region_mean_absolute_error": hybrid_error,
        "video_only_encode_seconds": round(quantized_only, 3),
        "hybrid_motion_encode_seconds": round(hybrid, 3),
        "hybrid_tile_paste_cpu_ms_per_frame": round(composite_ms, 4),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Compare H.264 against H.264 with one lossless static tile")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.output is None:
        with tempfile.TemporaryDirectory(prefix="zdesk-hybrid-") as temporary:
            report = run(Path(temporary))
    else:
        report = run(args.output)
    print(json.dumps(report, indent=2))
