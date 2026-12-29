#!/usr/bin/env bash
# builds the pure-rust engine (rust/crates/brighton-core), its libraries and
# the Rust CLI tools (brighton-tools), staging them where build.py and the
# makefile expect them:
#   scripts/build_core_rust.sh host                 build/rust/host/
#   scripts/build_core_rust.sh android              build/rust/android/
#   scripts/build_core_rust.sh <rust-target-triple> build/rust/<triple>/
# BRIGHTON_CARGO picks cargo, BRIGHTON_RUST_FLAGS adds rustc flags, and
# BRIGHTON_CORE_OUT copies the staged files into an extra directory
# (for example build/windows/bin).
set -euo pipefail
kind=${1:-host}
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH"
cargo=${BRIGHTON_CARGO:-cargo}
command -v "$cargo" >/dev/null || { echo 'cargo not found, install rust with rustup' >&2; exit 1; }
cd "$root"
export CARGO_TARGET_DIR="$root/build/rust/core-target"
arguments=(build --release -p brighton-core --manifest-path rust/Cargo.toml)
tool_arguments=(build --release -p brighton-tools --bins --manifest-path rust/Cargo.toml)
case "$kind" in
    host) built="$CARGO_TARGET_DIR/release" ;;
    android)
        arguments+=(--target aarch64-linux-android)
        tool_arguments+=(--target aarch64-linux-android)
        built="$CARGO_TARGET_DIR/aarch64-linux-android/release" ;;
    *)
        case "$kind" in */*|.*) echo "invalid target: $kind" >&2; exit 1 ;; esac
        arguments+=(--target "$kind")
        tool_arguments+=(--target "$kind")
        built="$CARGO_TARGET_DIR/$kind/release" ;;
esac
RUSTFLAGS="${BRIGHTON_RUST_FLAGS:-${RUSTFLAGS:-}}" "$cargo" "${arguments[@]}"
if [ "$kind" != android ]; then
    RUSTFLAGS="${BRIGHTON_RUST_FLAGS:-${RUSTFLAGS:-}}" "$cargo" "${tool_arguments[@]}"
fi

names=(libbrighton_core.a libbrighton_core.so libbrighton_core.dylib
       brighton_core.lib brighton_core.dll brighton_core.dll.lib)
staged=()
for name in "${names[@]}"; do
    [ -f "$built/$name" ] || continue
    mkdir -p "build/rust/$kind"
    install -m 0644 "$built/$name" "build/rust/$kind/$name"
    staged+=("build/rust/$kind/$name")
done
if [ ${#staged[@]} -eq 0 ]; then
    echo "cargo did not produce brighton_core libraries in $built" >&2
    exit 1
fi
if [ "$kind" != android ]; then
    for name in BrightonIOSPrep BrightonDiskTool; do
        source="$built/$name"
        if [ -f "$built/$name.exe" ]; then source="$built/$name.exe"; fi
        if [ ! -f "$source" ]; then
            echo "cargo did not produce $name in $built" >&2
            exit 1
        fi
        install -m 0755 "$source" "build/rust/$kind/$(basename "$source")"
        staged+=("build/rust/$kind/$(basename "$source")")
    done
fi
for path in "${staged[@]}"; do
    echo "$path"
done
if [ -n "${BRIGHTON_CORE_OUT:-}" ]; then
    mkdir -p "$BRIGHTON_CORE_OUT"
    for path in "${staged[@]}"; do
        case "$(basename "$path")" in
            BrightonIOSPrep|BrightonDiskTool|BrightonIOSPrep.exe|BrightonDiskTool.exe) mode=0755 ;;
            *) mode=0644 ;;
        esac
        install -m "$mode" "$path" "$BRIGHTON_CORE_OUT/$(basename "$path")"
        echo "$BRIGHTON_CORE_OUT/$(basename "$path")"
    done
fi
