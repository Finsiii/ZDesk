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
gradle_properties=()
native_features=()
variant="${ZDESK_ANDROID_VARIANT:-debug}"
case "$variant" in
    debug) native_features+=(--features waydroid-software) ;;
    release) ;;
    *) printf 'ZDESK_ANDROID_VARIANT must be debug or release\n' >&2; exit 2 ;;
esac
target_abi="${ZDESK_ANDROID_ABI:-}"
case "$target_abi" in
    '') ;;
    arm64-v8a|x86_64) gradle_properties+=("-PzdeskAbi=$target_abi") ;;
    *) printf 'ZDESK_ANDROID_ABI must be arm64-v8a or x86_64\n' >&2; exit 2 ;;
esac
if [[ "${ZDESK_BUILD_TSNET:-0}" == 1 ]]; then
    gradle_properties+=(-PzdeskWithTsnet=true)
fi
for entry in "x86_64-linux-android:x86_64:amd64" "aarch64-linux-android:arm64-v8a:arm64"; do
    IFS=: read -r target abi go_arch <<< "$entry"
    if [[ -n "$target_abi" && "$abi" != "$target_abi" ]]; then continue; fi
    compiler="$toolchain/${target}26-clang"
    test -x "$compiler"
    cargo_target="${target^^}"
    cargo_target="${cargo_target//-/_}"
    cc_target="${target//-/_}"
    env "CARGO_TARGET_${cargo_target}_LINKER=$compiler" "CC_${cc_target}=$compiler" \
        "CXX_${cc_target}=$toolchain/${target}26-clang++" "AR_${cc_target}=$toolchain/llvm-ar" \
        cargo build --locked -p zdesk-client --lib --target "$target" --release "${native_features[@]}"
    jni_dir="clients/android/app/build/rust/$variant/jniLibs/$abi"
    install -D "target/$target/release/libzdesk_client.so" \
        "$jni_dir/libzdesk_client.so"
    if [[ "$variant" == debug ]]; then
        install -D "$toolchain/../sysroot/usr/lib/$target/libc++_shared.so" "$jni_dir/libc++_shared.so"
    fi
    if [[ "${ZDESK_BUILD_TSNET:-0}" == 1 ]]; then
        tsnet_library="$root/target/tsnet/android/$abi/libzdesk_tsnet.so"
        GOOS=android GOARCH="$go_arch" CC="$compiler" \
            CGO_LDFLAGS="${CGO_LDFLAGS:+$CGO_LDFLAGS }-Wl,-z,max-page-size=16384" \
            integrations/tsnet/build.sh "$tsnet_library"
        install -D "$tsnet_library" "clients/android/app/build/tsnet/jniLibs/$abi/libzdesk_tsnet.so"
    fi
done
notices="clients/android/app/build/notices/assets/licenses"
install -d "$notices"
install -m 644 -t "$notices" LICENSE NOTICE THIRD_PARTY.md licenses/*.txt
cd "$root/clients/android"
"${ZDESK_GRADLE:-./gradlew}" --no-daemon "${gradle_properties[@]}" ":app:assemble${variant^}"
