#!/usr/bin/env bash
set -euo pipefail

: "${BRIGHTON_NDK:?set BRIGHTON_NDK to an android ndk root}"
BRIGHTON_ANDROID_API=${BRIGHTON_ANDROID_API:-28}
BRIGHTON_JOBS=${BRIGHTON_JOBS:-4}
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
case "$BRIGHTON_ANDROID_API" in *[!0-9]*|'') echo 'invalid android api' >&2; exit 1 ;; esac
prebuilt=("$BRIGHTON_NDK"/toolchains/llvm/prebuilt/*)
[[ ${#prebuilt[@]} == 1 && -d ${prebuilt[0]}/sysroot ]] || { echo 'expected one ndk sysroot' >&2; exit 1; }
linker="${prebuilt[0]}/bin/clang"
if [[ -x "${prebuilt[0]}/bin/clang.exe" ]]; then
    linker="${prebuilt[0]}/bin/clang.exe"
fi
[[ -x $linker ]] || { echo "missing ndk clang: $linker" >&2; exit 1; }
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$linker"
export BRIGHTON_CC="${BRIGHTON_CC:-$linker}"
# the plain clang driver needs the android target explicitly (the per-api
# wrapper scripts only exist as shell scripts on unix hosts)
export RUSTFLAGS="${RUSTFLAGS:-} -Clink-arg=--target=aarch64-linux-android${BRIGHTON_ANDROID_API} -Clink-arg=-Wl,-z,max-page-size=16384"
cd "$root"
bash "$root/scripts/build_core_rust.sh" android
python3 scripts/stage_android_core.py \
    --core build/rust/android/libbrighton_core.so \
    --ndk-libs "${prebuilt[0]}/sysroot/usr/lib/aarch64-linux-android" \
    --output build/android --api "$BRIGHTON_ANDROID_API" \
    --readelf "${BRIGHTON_READELF:-${prebuilt[0]}/bin/llvm-readelf}"
