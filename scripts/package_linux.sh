#!/usr/bin/env bash
set -euo pipefail
version=$(awk '/^version: / {print $2}' app/flutter/pubspec.yaml)
case "$(uname -m)" in
  aarch64) arch=arm64 ;;
  x86_64) arch=x64 ;;
  *) echo 'unsupported linux architecture' >&2; exit 1 ;;
esac
name="Brighton-v${version:?missing app version}-linux-$arch"
mkdir -p build/dist
stage=$(mktemp -d "$PWD/build/dist/linux.XXXXXX")

build_args=(--output "$stage/runtime" --engine "${BRIGHTON_ENGINE:-rust}")
if [[ ${BRIGHTON_DESKTOP_ONLY:-0} == 1 ]]; then
  build_args+=(--desktop-only)
fi
python3 -B -m linux "${build_args[@]}"
(cd app/flutter && flutter build linux --release)
cp -a "app/flutter/build/linux/$arch/release/bundle" "$stage/$name"
mv "$stage/runtime" "$stage/$name/runtime"
test -x "$stage/$name/brighton"
test -x "$stage/$name/runtime/brighton-desktop"
# the Rust CLI tools are included unless the bundle is desktop-only
if [[ ${BRIGHTON_DESKTOP_ONLY:-0} != 1 ]]; then
  test -x "$stage/$name/runtime/BrightonIOSPrep"
  test -x "$stage/$name/runtime/BrightonDiskTool"
fi

tar -czf "$stage/$name.tar.gz" -C "$stage" "$name"
tar -tzf "$stage/$name.tar.gz"
mv "$stage/$name.tar.gz" "build/dist/$name.tar.gz"
