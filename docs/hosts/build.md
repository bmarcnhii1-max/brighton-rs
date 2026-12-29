# build

the desktop engine is now the pure-Rust `rust/crates/brighton-core`
(`docs/rust-cutover.md`). `build.py` and the `Makefile` default to the Rust
engine; the legacy Swift engine stays selectable with
`BRIGHTON_ENGINE=swift` / `--engine swift` while its sources are removed.

## rust desktop runtime

install rust (cargo), clang, openssl, zlib, egl and gles, python 3, curl,
dpkg-deb and openssh. swift is only needed for the legacy `--engine swift`
fallback; the default Rust build (core, `brighton-desktop` and the Rust CLI
tools `BrightonIOSPrep`/`BrightonDiskTool` from `brighton-tools`) needs no
Swift toolchain.

```bash
cargo test --manifest-path rust/Cargo.toml --workspace   # 149 suites, 891 tests pass
cargo test --release -p brighton-core --manifest-path rust/Cargo.toml
./scripts/build_core_rust.sh host        # -> build/rust/host/ (core + CLI tools)
make desktop                             # brighton-desktop + Rust CLI tools
make desktop-rust                        # brighton-desktop only, explicit target
```

- `make desktop` builds `brighton-desktop` against the Rust static library and
  runs `make ios-prep` (cargo build of `brighton-tools`) for the CLI tools;
  set `BRIGHTON_ENGINE=swift` for the legacy Swift build.
- `make test` runs the C, Rust (`brighton-core` cargo), Python and remaining
  Swift tests. the jit tests need arm64.
- `make core-rust` stages the Rust core and CLI tools via
  `scripts/build_core_rust.sh host`.
- see [rust cutover](../rust-cutover.md) for the full build/packaging matrix,
  verification status and the Swift removal checklist.

on windows and macos use the host entry points instead of make:

```powershell
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB" `
    --desktop-only          # brighton-desktop only, skips the CLI tools
```

```bash
python3 -B -m macos --output build/macos/bin \
  --cc "$(xcrun --find clang)" --graphics "$BRIGHTON_GRAPHICS" --desktop-only
```

omit `--desktop-only` to also build the Rust `BrightonIOSPrep` and
`BrightonDiskTool` tools (built with cargo from `brighton-tools`; no Swift
toolchain needed). set `BRIGHTON_HOST_CC` or `BRIGHTON_JOBS` to pick tools or
change the job count. see [desktop packaging](desktop.md) for a bundle with
meow.

> guest verification status (Windows x86-64, 10B500): both engines boot to the
> SpringBoard lock screen with real host GL/EGL (ANGLE) and answer guest SSH on
> the forwarded port. Interpreter (`BRIGHTON_NO_DBT=1`): 500 s combined run,
> 240/240 RUNNING, SSH banner at 209.06 s, boot screen off at 381.27 s.
> DBT/x86-64 JIT: full-boot crash fixed (local extended-TLB generation bug);
> 430 s run stayed RUNNING, SSH banner ~216 s, frames 640×960 fully non-black,
> no GL errors. x86-64 DBT throughput now matches the Swift JIT parity target:
> 10.72B retired in 60 s = 178.72 MIPS average / 301.8 MIPS busy rate, with the
> lock screen reached at ~48.6 s under JIT. Non-x86-64 targets and
> `BRIGHTON_NO_DBT=1` use the interpreter. Linux/macOS packaging, Android native
> staging and the Flutter GUI runtime are not yet verified/done on the Rust path.

## host GL smoke (`boot_guest_gl`)

`brighton-host-gl` compiles the `app/native` host GL bridge and links ANGLE +
zlib. Build it with `BRIGHTON_GRAPHICS` and `BRIGHTON_ZLIB` pointing at the SDK
roots (`BRIGHTON_CC` overrides clang), and keep `libEGL.dll`/`libGLESv2.dll`
next to the binary or on `PATH`:

```powershell
$env:BRIGHTON_GRAPHICS = "D:\dev\sdks\angle-windows-x64"
$env:BRIGHTON_ZLIB = "D:\dev\sdks\zlib-windows-x64"
# default: x86-64 DBT (verified full boot). Set BRIGHTON_NO_DBT=1 for the interpreter.
cargo run --release --manifest-path rust/Cargo.toml -p brighton-host-gl `
    --bin boot_guest_gl -- 430 <guest-dir> <output-dir>
```

Arguments are `[seconds] [guest-dir] [output-dir]`; `BRIGHTON_BOOT_SECS`
overrides the default 420 s. The binary forwards `127.0.0.1:22`, probes the SSH
banner (first line), samples `brighton_session_frame`, acquires presented GL
frames (`HostScreen`, EGL ES2 consumer), drains final diagnostics after stop
(`ios net:` statistics) and writes `brighton-ui-frame.ppm`/`.rgba` in the
output directory. `docs/rust-cutover.md` lists the expected counters and the
verified lock-screen runs (430 s JIT and 500 s interpreter).

`brighton-core` also has a non-GL smoke example:
`cargo run --release --manifest-path rust/Cargo.toml -p brighton-core --example boot_guest -- [seconds] [guest-dir]`;
it prints all `engine.*` statistics.

DBT switches: `BRIGHTON_NO_DBT=1` or `BRIGHTON_DBT=0|off` disables the x86-64
DBT and uses the interpreter; `BRIGHTON_ASYNC_TRANSLATION`,
`BRIGHTON_DBT_MEASURE`, `BRIGHTON_DBT_TIME_INTERPRETED`,
`BRIGHTON_DBT_PROFILE_INTERPRETED` and `BRIGHTON_DBT_RECORD_BLOCKS` enable
translation diagnostics.

## android native build

the scripts target arm64-v8a and api 28. the android core still uses the
Swift/legacy build during the transition (switching it to
`scripts/build_core_rust.sh android` is tracked in
[rust cutover](../rust-cutover.md)). install the swift android sdk with its
`setup-android-sdk.sh`, then point the build at the ndk and openssl.

```bash
export BRIGHTON_NDK=/path/to/android-ndk
export BRIGHTON_OPENSSL=/path/to/openssl-android28
make android
./scripts/build_jni_android.sh
```

if you need to build openssl, set `BRIGHTON_OPENSSL_SOURCE` and run `scripts/build_openssl_android.sh`. use `BRIGHTON_SWIFT_SDKS` and `BRIGHTON_SWIFT_SDK` to choose the swift sdk directory and name.

## android aar

after building the core and jni, use jdk 17, gradle 8.11.1 and android sdk 35. on linux arm64, pass a compatible aapt2 with `-Pandroid.aapt2FromMavenOverride=/path/to/aapt2`.

```bash
BRIGHTON_JAVA_HOME="$JAVA_HOME" ./scripts/test_android_host.sh
gradle -p android assembleRelease
```

the aar is at `android/build/outputs/aar/brighton-android-release.aar`. it includes the java api, arm64 libraries and `assets/ios-tools.zip`. point `BRIGHTON_CYDIA_CACHE` at an existing verified package cache if you have one. when linking the aar as a file, add `com.github.mwiede:jsch:2.28.7` to the app. gradle resolves it automatically when linking the module. [aar integration](android.md)

## session abi

`core/session/brighton_session.h` takes absolute utf8 paths with explicit lengths. the kernel limit is 64 mib and the device tree limit is 4 mib. one live session owns the translation cache. start once, poll the snapshot, query `brighton_session_display_size`, copy the bgra frame and send touch in guest pixels. stop waits and flushes storage. a failed flush keeps the token for a retry. `persistent = 1` writes to the image, so use a working copy.

`brighton_ios_prepare_with_options` takes the working directory, disk size from 1 to 16 gib, option flags, host zone id, utc offset in seconds and an error buffer.

`brighton_ios_prepare_for_device` also takes a profile index. use 0 for 10B500, 1 for 9B206 and 2 for 7C145. all three profiles accept the six setup options and disks up to 16 gib. unknown profiles and mismatched device trees fail.

## boot test

point the test at a prepared ios 6.1.6 directory with `kernel.macho`, `tree.bin` and `disk.hfs`.

the existing boot test still runs through the Swift test target while the
Swift reference sources remain in tree:

```bash
BRIGHTON_BOOT_IOS=/path/to/10B500 BRIGHTON_BOOT_SECONDS=60 \
  swift test --build-system native --filter BrightonDeviceBootTests.testBootLog
```

the test writes the kernel log and opens a private disk mapping. set `BRIGHTON_BOOT_OUT` to save the last frame. the Rust engine's live guest checks are `boot_guest_gl` and `boot_guest` (above); verification status is tracked in [rust cutover](../rust-cutover.md).
