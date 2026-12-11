#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
root="$PWD"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
: "${sdk:?Set ANDROID_HOME to the Android SDK directory}"
ndk="${ZDESK_ANDROID_NDK:-$sdk/ndk/27.0.12077973}"
toolchain="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
: "${CARGO_BUILD_JOBS:=3}"
export CARGO_BUILD_JOBS
for entry in "x86_64-linux-android:x86_64" "aarch64-linux-android:arm64-v8a"; do
    target="${entry%:*}"
    abi="${entry#*:}"
    compiler="$toolchain/${target}26-clang"
    test -x "$compiler"
    cargo_target="${target^^}"
    cargo_target="${cargo_target//-/_}"
    cc_target="${target//-/_}"
    env "CARGO_TARGET_${cargo_target}_LINKER=$compiler" "CC_${cc_target}=$compiler" \
        "CXX_${cc_target}=$toolchain/${target}26-clang++" "AR_${cc_target}=$toolchain/llvm-ar" \
        cargo build --locked -p zdesk-client --lib --target "$target" --release --features waydroid-software
    install -D "target/$target/release/libzdesk_client.so" \
        "clients/android/app/build/rust/jniLibs/$abi/libzdesk_client.so"
    install -D "$toolchain/../sysroot/usr/lib/$target/libc++_shared.so" \
        "clients/android/app/build/rust/jniLibs/$abi/libc++_shared.so"
done
cd "$root/clients/android"
"${ZDESK_GRADLE:-./gradlew}" --no-daemon :app:assembleDebug
