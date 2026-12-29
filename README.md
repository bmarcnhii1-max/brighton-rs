# brighton

<p align="center">
  <img src="docs/banner.png" alt="brighton showing the ios 6.1.6 home screen">
</p>

brighton is an armv7 emulator for early ios on windows, macos, linux and
android. it boots the original ios kernel, translates armv7 instructions and
models the hardware the kernel uses. its [opengl es driver](docs/graphics/ios-gl.md)
renders the guest compositor and eagl apps on the host gpu.

## guest systems

| firmware | build | guest pixels |
| --- | --- | --- |
| ios 6.1.6 | `10B500` | 640 × 960 |
| ios 5.1.1 | `9B206` | 768 × 1024 |
| iphone os 3.1.1 | `7C145` | 320 × 480 |

## run

- on desktop, open brighton, choose a firmware in **Guest systems** and press **Start**.
- on android, open **Set up iOS**, choose a firmware and disk size, then press **Start** once setup finishes.

brighton downloads and verifies the selected apple ipsw and prepares a
persistent hfs+ disk. each firmware has its own managed disk. press **Stop**
and wait for it to finish before copying the disk or switching profiles.

the console shows the guest screen, sends touch and button input, and
exposes the guest ssh endpoint. see the [console guide](docs/hosts/flutter.md)
for controls, disk paths and how to boot an existing prepared disk.

## build

the [build guide](docs/hosts/canary.md) covers dependencies, build
commands and packaging for all four hosts. the
[build and test guide](docs/hosts/build.md) covers the native runtime, host
tests and android aar.

## source

- the desktop engine is the pure-Rust workspace in `rust/` (22 crates,
  `brighton-core` plus the Rust CLI tools `BrightonIOSPrep`/`BrightonDiskTool`
  in `brighton-tools`); waves 0–7 are ported and `cargo test --manifest-path
  rust/Cargo.toml --workspace` passes (149 suites, 891 tests). [rust
  cutover](docs/rust-cutover.md) covers build commands, verified guest state
  and the remaining Swift removal steps. On Windows x86-64 the Rust engine boots
  to the SpringBoard lock screen with real host GL and answers guest SSH under
  both the interpreter (`BRIGHTON_NO_DBT=1`) and the x86-64 DBT/JIT (verified;
  non-x86-64 falls back to the interpreter). The x86-64 DBT reaches
  Swift-JIT-level throughput (178.72 MIPS average over 60 s, 301.8 MIPS busy
  rate). Swift sources in `engine/`, `tests/swift/`, `Package.swift` and
  `core/rust` stay only as reference for now; Swift is only needed for the
  `--engine swift` fallback. Linux/macOS packaging, Android native staging and
  the Flutter GUI runtime are not yet verified/done on the Rust path.
- [engine and core](docs/engine/architecture.md) cover the armv7 cpu, devices, networking and session abi.
- [app/flutter](app/flutter/README.md) contains the desktop and android interface.
- [android](docs/hosts/android.md) contains the runtime module for android apps.
- `tools/` contains the desktop runtime and tools to prepare and edit guest disks.
- `ios-tools/` contains programs that run inside the guest.

see the [docs index](docs/README.md) for firmware, graphics, networking and tests.

## license

brighton is licensed under the [GNU General Public License version 3](LICENSE) (GPL-3.0-only).
