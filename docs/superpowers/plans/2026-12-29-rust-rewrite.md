# Brighton 2.0 Rust Rewrite Plan

**Goal:** Replace the Swift engine of Brighton v2.0.0-stable with Rust, keeping the
public session ABI, the Flutter/desktop/Android front ends and the vendored network
stack unchanged.

**Base:** branch `rust-rewrite` off `origin/main` (`c4304ff`, GPLv3).
**Result of the whole plan:** Rust grows from ~3% to ~75% of the repository by
GitHub's byte statistics; only vendored lwIP (~22%), guest-side `ios-tools` C
(~1.5%), build files and the Dart/Java front ends (~7%) stay non-Rust.

## Non-goals (stay out of Rust)

- `core/net/lwip/**` — vendored third-party C (**not touched**).
- `ios-tools/**` — C programs that run inside the iOS guest.
- `app/flutter/**` (Dart) and `android/**` (Java) — UI and host glue.
- `tools/desktop/**` — thin C frame-stream front end (kept).
- Guest iOS binaries and firmware.

## Approach

- One Cargo workspace at `rust/`, one crate per `engine/` module, std enabled on
  all hosts (Windows, Linux, macOS, Android). No third-party crates without a
  decision recorded here.
- Port bottom-up. Every crate is pure Rust with unit tests mirroring the Swift
  XCTest suite in `tests/swift/`. Swift stays in tree as the reference oracle
  until cutover.
- Keep the C ABI of `core/session/brighton_session.h` byte-for-byte. The final
  `brighton-core` cdylib/staticlib exports the same `brighton_session_*` symbols,
  so `tools/desktop/main.c`, Flutter (`desktop_session.dart`) and the Android JNI
  bridge need zero changes.
- Delete Swift module only after its Rust crate passes the ported tests and is
  wired through the ABI (Wave 7-8).
- Platform details that touch the OS (host memory mapping, disk, sockets, EGL)
  move to small `*-host` modules calling std or the OS directly; the C host
  layer (`core/host`, `core/jit`, `core/compression`, `core/crypto`,
  `core/display`) is rewritten in Wave 8.

## Waves

### Wave 0 — Workspace (done)
- `rust/Cargo.toml` workspace, `.gitignore` entry for `rust/target/`.
- `cargo test` green on Windows.

### Wave 1 — shared, memory, mmu, interrupts, timers, input (~2.1k Swift lines)
- `brighton-shared`: `read_u16_le`, `read_u32_le`, `write_u32_le`, `read_u32_be`,
  `read_reversed_ascii_tag`, `decode_hex` (from `engine/shared/DataByteReading.swift`).
- `brighton-memory`: `MemoryAccessError`, `TranslationFaultReason`, `MemoryBus`,
  `MMIODevice`, `MMIORegion`, `SegmentedMemoryBus`, `FlatPhysicalMemory`
  (file-backed `mapFile`/`flushSharedFileMappings` move with the disk work in Wave 3).
- `brighton-mmu`: `MMU` trait + `MMUError` contract.
- `brighton-interrupts`: `PL192InterruptController` (4 VICs, priority, daisy chain).
- `brighton-timers`: `S5L8930XTimer`, `S5L8930XWatchdog`.
- `brighton-input`: `TouchPoint`, `InputEvent`.
- Tests ported from `FlatPhysicalMemoryTests`, `SegmentedMemoryBusTests`,
  `PL192InterruptControllerTests` plus new timer/watchdog/MMIO tests.

### Wave 2 — crypto & compression (~260 Swift lines + core C) — done
- AES-CBC (128/192/256), SHA1, SHA256 (replaces `core/crypto/*.c` too).
- zlib inflate (replaces `core/compression/inflate.c`), Apple LZSS helper.
- `brighton-crypto`: `brighton_aes_crypt`, `brighton_hash_*` equivalents.

### Wave 3 — firmware & disk (~6.3k Swift lines, 44 files) — done

Done so far: `FirmwareParsingError`, `AppleLZSS` + `Adler32`,
`ZipArchiveReader` (stored + deflate entries, central directory, ZIP64 rejection),
`DeviceTreeMemoryMap` (nodes, phandles, reg/ranges translation, peripheral
regions with aliases), `DeviceTreePatcher` (clock placeholders, pram, NVRAM
image, RAMDisk, debugging, panel/dot-pitch/display-scale/VRAM, iPad identity,
no-effaceable-storage, network UART, IOP hiding, S5L8922 devices).
Also done: `IMG3Container`, `FirmwareDecryption` (AES-256-CBC),
`ReferenceFirmwareKeys`, `BrightonBootLogo` (iBootIm decode + screen centering).
Also done: HFS+ base types/errors/volume header, `Decmpfs` (types 1/3/4),
`CodeDirectory` page hashes, `HFSPlusJournal` replay. Also done: `FileVolumeSource`, `UDIFDiskImage` (koly trailer, XML blkx, mish,
zero/raw/zlib chunks, 8-entry cache), `EncryptedDiskImageDecryptor` (encrcdsa v2
AES-128-CBC + HMAC-SHA1 IVs). Also done: `HFSPlusForkData`/`HFSPlusExtent`, `BTreeHeader`/`BTreeRecord`,
`HFSPlusCatalogRecord`, `HFSPlusAttributeRecord`, `HFSPlusVolume` (journal recovery,
extents overflow, special-fork leaf chain, catalog/attribute records, fork reads).
Also done: `BTreeBuilder` (packed leaf/index levels, header node, node map),
`HFSPlusForkContent`, `HFSPlusVolumeWriter` (block allocation, fork placement,
header/alternate header, journal info block, progress).
Also done: resource payloads extracted mechanically from the Swift resource
files into `resources/*.bin` + `resources.rs` (`include_bytes!`), 12 enums /
18 payloads (apt, ctl, keys, ssh, trust, ios3).
Also done: binary plist + XML plist parser/writer, `RootFilesystemBuilder` and
`RootFilesystemRecipe`, `IPAInstaller`, `BrightonDiskEditor`, `BrightonCydiaBootstrap`,
`BrightonApps`, `BrightonApplicationRegistration`, `BrightonDiskOptions`,
`BrightonTimeZone`, `UIKitArtwork`, `BrightonIOS5Network`, `BrightonAptMethods`,
`BrightonCtlBootstrap`/`KeysBootstrap`/`SSHBootstrap`, `BrightonIOS3Resources`,
`BrightonIOSPreparation`, `BrightonInflate`. Wave 3 complete.
- parsing: `ZipArchiveReader`, `FirmwareParsingError`.
- boot: `AppleLZSS`, `DeviceTreeMemoryMap`, `DeviceTreePatcher`,
  `FirmwareDecryption`, `IMG3Container`, `ReferenceFirmwareKeys`,
  `BrightonBootLogo`.
- rootfs: `BrightonInflate`, `HFSPlusVolume`, `HFSPlusVolumeWriter`,
  `HFSPlusJournal`, `UDIFDiskImage`, `Decmpfs`, `CodeDirectory`, `IPAInstaller`,
  `RootFilesystemBuilder`, `BrightonApps`, `BrightonApplicationRegistration`,
  `BrightonAptMethods`/`Resources`(+IOS5), `BrightonCtl*`, `BrightonCydia*`,
  `BrightonKeys*`, `BrightonSSH*`, `BrightonTrust*`, `BrightonDiskEditor`,
  `BrightonDiskOptions`, `BrightonHostFiles`, `BrightonTimeZone`,
  `UIKitArtwork`, `BrightonIOSPreparation`, `BrightonIOS3Resources`,
  `BrightonIOS5Network`, `BrightonCtlBootstrap`, `BrightonKeysBootstrap`,
  `BrightonSSHBootstrap`.
- tests: all `tests/swift/boot/*` and `tests/swift/firmware/*`.

### Wave 4 — platform devices, display, gl, hooks (~6.5k Swift lines) — done

Ported as `brighton-platform` (21 devices + traits, 83 tests),
`brighton-display` (scanout/framebuffer + GL dispatch/slots/memory/surface hash,
29 tests) and `brighton-hooks` (13 hook modules, 42 tests). Host GL/CPU/guest
memory are trait boundaries.
- `brighton-platform`: S5L8930X platform + UART, GPIO, I2C, SPI, PMU/power,
  DART, DSIM, CDMA, SWI, SHA1, IOP, CLCD, scaler, audio, accelerometer,
  multitouch, S5L8922 family.
- `brighton-display`: `DisplayScanout`, `FramebufferSource`, `IOSFramebuffer`.
- `brighton-hooks`: IOS call trampoline, page cache, accommodations, kernel
  acceleration, audio, wifi, haptics, desktop link, cydia lifecycle, launches,
  symbols.
- `brighton-gl`: GLES dispatch and state, IOS3 slots, firmware, memory, surface
  hash; host GL backend stays the native EGL/GLES library (C++/ANGLE).

### Wave 5 — CPU & JIT (~16k Swift lines + existing 5.7k Rust) — done

Ported as `brighton-cpu` (ARMv7 decoders/instructions/ALU/CPSR/CP15/MMU/
VFP/NEON/media/CPU, 389 tests) and `brighton-cpu-dbt` (A64 assembler,
ARM/Thumb/Media/Vector translators, BlockEmitter, DBTEngine, JIT memory,
RustBlockTranslator, TranslatedBlock, TranslationQueue, TLB refill, 57 tests).
Host A64 execution and C-FFI backend are trait boundaries.
- ARM/Thumb decoders, ALU, shifter, CPSR/registers, NEON, VFP, media, CP15,
  instruction cache, ARMv7MMU, ARMv7CPU interpreter.
- DBT translators: A64Assembler, ARM/Thumb/Media/Vector translators,
  BlockEmitter, DBTEngine, JITMemory, TranslationQueue, TranslatedBlock.
- Merge existing `core/rust` (`interpreter.rs`, `compiler.rs`, `x64.rs`,
  `cpu.rs`, `mmu.rs`) into `brighton-cpu`; drop the old crate.
- Tests: all `tests/swift/cpu/*` and `tests/swift/dbt/*`.

### Wave 6 — boot & session (~3.3k Swift lines)
- `brighton-boot`: `BootArgsBuilder`, `BrightonBlockDisk`, `BrightonDevice`,
  `BrightonGuestServices`, `IOSMemoryLayout`, `KernelBootstrap`,
  `KernelEntries`, `KernelcachePatcher`, `MachOLoader`.
- `brighton-session`: `EmulationSession`, `BrightonRuntime`,
  `BrightonHostNetwork`, `BrightonWorkTiming`, snapshots, diagnostics,
  statistics, and the `brighton_session_*` C ABI.
- Optional: reuse the Bluetooth HID work from the `main` branch in Rust
  (unfinished there; independent of 2.0).

### Wave 7 — cutover — build system ready, live verification pending

Added: `brighton-core` cdylib/staticlib (36/36 C ABI symbols, session_abi.c
passes on Windows MSVC and Linux gcc), `brighton-jit` + `brighton-display::frame`,
`build.py --engine rust/--desktop-only`, `scripts/build_core_rust.{ps1,sh}`,
Makefile `core-rust`/`desktop-rust`, `docs/rust-cutover.md`. Remaining:
threaded session start, DBT wiring into session, live guest boot on Rust engine,
Swift engine removal.
- `brighton-core` cdylib/staticlib built by `cargo`, exports the unchanged
  session header.
- Switch `build.py`, `Makefile`, `scripts/build_rust.sh`, CI workflows and
  platform packaging to Rust; remove SwiftPM engine targets and
  `tests/swift/`.
- Rewrite remaining host C: `core/host`, `core/jit`, `core/display` (small).

## Verification

- per crate: `cargo test --manifest-path rust/Cargo.toml`.
- each wave: new crate tests equal or exceed the ported Swift test count.
- `tests/session_abi.c` passes against Rust `brighton-core` at cutover.
- cold boot, touch input, frame output, guest disk write checked manually once
  per wave against the Swift build.

## Current wave (Wave 1) task list

- [x] Task 1: workspace + `brighton-shared` (+ tests)
- [x] Task 2: `brighton-memory` (+ tests), incl. `MMIORegion`, `SegmentedMemoryBus`, `FlatPhysicalMemory`
- [x] Task 3: `brighton-interrupts` `PL192InterruptController` (+ ported tests)
- [x] Task 4: `brighton-timers` `S5L8930XTimer` + `S5L8930XWatchdog` (+ tests)
- [x] Task 5: `brighton-mmu` + `brighton-input` (+ tests)
