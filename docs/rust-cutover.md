# rust cutover

`rust/crates/brighton-core` is the pure-Rust drop-in for the Swift
`BrightonEngine` / `BrightonCore` library. It exports the unchanged C session
ABI (`core/session/brighton_session.h`) and produces:

- Windows: `brighton_core.lib` (staticlib), `brighton_core.dll` + `brighton_core.dll.lib` (cdylib)
- Unix: `libbrighton_core.a` (staticlib), `libbrighton_core.so` / `libbrighton_core.dylib` (cdylib)

## building the rust core

Standalone staging scripts (both run
`cargo build --release -p brighton-core --manifest-path rust/Cargo.toml` with
`CARGO_TARGET_DIR=build/rust/core-target`):

```powershell
./scripts/build_core_rust.ps1                    # -> build/rust/host/
./scripts/build_core_rust.ps1 -OutDir build/windows/bin
```

```bash
./scripts/build_core_rust.sh host                # -> build/rust/host/
./scripts/build_core_rust.sh android             # -> build/rust/android/ (aarch64-linux-android)
./scripts/build_core_rust.sh x86_64-unknown-linux-gnu
BRIGHTON_CORE_OUT=build/windows/bin ./scripts/build_core_rust.sh host
```

`BRIGHTON_CARGO` picks cargo and `BRIGHTON_RUST_FLAGS` adds rustc flags.

`build.py` also builds `brighton-core` itself in its per-target work directory
(`<work>/<target>/rust-core`) when the Rust engine is selected.

## selecting the engine in build.py

`build.py` keeps the Swift engine as the default. Select Rust with
`--engine rust` or `BRIGHTON_ENGINE=rust`.

```powershell
# Windows desktop host only, linked directly against brighton-core (no Swift)
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB" `
    --engine rust --desktop-only

# full native runtime (brighton-desktop uses Rust core; the two Swift CLI
# tools still build against the Swift engine for now)
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB" `
    --engine rust
```

- `--desktop-only` skips `BrightonIOSPrep` and `BrightonDiskTool`. Together
  with `--engine rust` this needs neither `swiftc` nor the Swift engine and
  stages no Swift runtime DLLs. On Windows `build.py` links the C desktop
  objects with `clang` against `brighton_core.lib`, plus the Windows system
  libraries Rust std needs (`synchronization`, `userenv`, `advapi32`, `ole32`,
  `oleaut32`, `uuid`, `ntdll`, `shell32`).
- Without `--desktop-only`, Rust mode still compiles the Swift engine for
  `BrightonIOSPrep` and `BrightonDiskTool`, which are Swift executables that
  `import BrightonEngine`. Their runtime therefore still needs the Swift
  libraries until those tools are ported.
- `--rust-core <path>` or `BRIGHTON_CORE_LIB` points `build.py` at a prebuilt
  `brighton_core.lib` / `brighton_core.dll.lib` / `libbrighton_core.a` /
  `libbrighton_core.so` / `libbrighton_core.dylib` instead of building cargo.
- Static libraries are preferred. If only the shared library is produced,
  `build.py` stages `brighton_core.dll` (Windows) or the `.so` (Linux) and uses
  `$ORIGIN`; on macOS the dylib is copied and ad-hoc signed.
- `windows/__init__.py` accepts `brighton_core.dll` as a runtime DLL so the
  shared path is copied by `windows_libraries`.

### Makefile

```bash
make core-rust                         # scripts/build_core_rust.sh host
make desktop-rust                      # build/rust/host/brighton-desktop
BRIGHTON_ENGINE=rust make desktop      # same as desktop-rust
```

`make desktop-rust` compiles `tools/desktop/main.c`, `core/display/brighton_frame.c`
and the `app/native` GL driver sources and links `build/rust/host/libbrighton_core.a`
(plus `-lpthread -ldl -lm`). The Swift CLI tools still come from `make ios-prep`
until they are replaced.

## verification

- `cargo test --release -p brighton-core --manifest-path rust/Cargo.toml`
- `./scripts/build_core_rust.ps1` (or `.sh host`) and confirm the libraries in
  `build/rust/host/`
- `py -3 -B -m windows ... --engine rust --desktop-only` and confirm the smoke
  test passes (`brighton-desktop.exe` with no arguments exits 2 and prints
  `usage: brighton-desktop`)
- `dumpbin /dependents brighton-desktop.exe`: in `--desktop-only` Rust mode the
  only non-system DLLs should be `libEGL.dll` and `libGLESv2.dll` (no
  `swiftCore.dll`, `Foundation.dll`, `dispatch.dll`)
- C ABI against Rust core (Windows, from a developer shell):

  ```powershell
  clang -std=c99 -Icore/session tests/session_abi.c build/rust/host/brighton_core.lib `
      -lbcrypt -lws2_32 -lsynchronization -luserenv -ladvapi32 -lole32 `
      -loleaut32 -luuid -lntdll -lshell32 -o session-abi.exe
  ./session-abi.exe   # prints "session c abi passed"
  ```

  On Unix link `tests/session_abi.c build/rust/host/libbrighton_core.a -lpthread -ldl -lm`.

## remaining steps to remove Swift

1. Replace or port the two Swift CLI tools that still `import BrightonEngine`:
   `tools/ios-prep/main.swift` (`BrightonIOSPrep`) and `tools/disk-tool/main.swift`
   (`BrightonDiskTool`). They are required by the Flutter app
   (`desktop_guest.dart` runs `BrightonIOSPrep`, `desktop.dart` runs
   `BrightonDiskTool`). `brighton_ios_prepare*`, `brighton_ios_resize`,
   `brighton_disk_apps` and `brighton_disk_apply` already exist in the C ABI;
   the disk editor CLI operations (install/remove/put/ls/cat/rm) still need a
   Rust/C entry point or a Rust port. Once these are not Swift, drop the
   Swift-engine branch from `build.py` entirely (`need_swift` always false) and
   remove `--desktop-only` from the normal flow.
2. Remove Swift from `build.py` for the Rust path: stop requiring `swiftc`,
   `--swift`, `--swift-runtime`, `-print-target-info`, `runtime_paths`, the
   `engine/**/*.swift` compile and the `core/rust` (`brighton_rs`) cargo
   build. `swift_target` can come from the target triple computed from the host.
3. Drop Swift runtime staging: `windows/__init__.py` can remove the
   `swift`/`foundation`/`dispatch` patterns once no binary imports them;
   `linux/__init__.py`, `macos/__init__.py` no longer need Swift runtime search
   paths. Update `scripts/package_windows.ps1` (it currently locates `swiftCore.dll`
   to pass `--swift-runtime`), `package_linux.sh`, `package_macos.sh`.
4. Make Rust the default: flip `BRIGHTON_ENGINE` default in `build.py` and the
   `Makefile`, update `.github/workflows/build.yml` (remove Swift install/setup
   where possible), `docs/hosts/build.md`, `docs/hosts/desktop.md`, `windows/README.md`
   and `linux`/`macos` READMEs.
5. Android: `scripts/build_core_android.sh` and `scripts/build_jni_android.sh`
   still build/stage Swift `BrightonCore` plus `libbrighton_rs.a`; switch them to
   `scripts/build_core_rust.sh android`, stage `libbrighton_core.so` into
   `build/android/arm64-v8a/`, and update `scripts/stage_android_core.py`
   manifest/ELF checks and `scripts/package_android.sh`.
6. Delete the Swift implementation and SwiftPM engine targets (`engine/`,
   Swift `tools` mains, `Package.swift` engine targets, `tests/swift/`, old
   `core/rust` helper) after the ported Rust tests and the C ABI test pass
   against `brighton-core`. Keep `core/session/brighton_session.h` unchanged.

## notes

- `brighton-session` builds the existing C lwIP stack (`core/net/*.c`,
  `core/net/lwip/src/core/*.c`, `core/net/lwip/src/core/ipv4/*.c`) in its
  `build.rs` with `clang` and `llvm-lib`/`llvm-ar` (plus `ws2_32` and `bcrypt`
  on Windows) and wraps `brighton_net_*` as `CNetworkBackend`. Keeping the old
  C network stack avoids a second lwIP implementation; `MemoryNetworkBackend`
  remains for tests.
- The session installs `brighton-display`'s `BrightonIOSGL` into the guest
  hook table in `brighton-session/src/gl_session.rs`. The GL driver's
  synchronous `IOSCall` adapter runs guest routines (`malloc`, `memset`,
  `memcmp`, IOSurface locks) on the real CPU until `RETURN_ADDRESS`, restoring
  hook CPU state around the nested run.
- `scripts/build_rust.sh` and the SwiftPM `BrightonRust` target are untouched;
  they still build the legacy `core/rust` (`brighton_rs`) helper used by the
  Swift engine during the transition.
- `tests/session_abi.c` passes against the Rust static library on Windows
  (verified). The Swift engine build was not verified on the Windows host used
  for this cutover because its Swift toolchain fails to load the `Dispatch`
  module (`cannot load underlying module for 'Dispatch'`).
