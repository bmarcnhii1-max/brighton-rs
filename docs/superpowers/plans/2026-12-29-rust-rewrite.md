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

### Wave 1 — shared, memory, mmu, interrupts, timers, input (~2.1k Swift lines) — done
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

### Wave 6 — boot & session (~3.3k Swift lines) — done

Ported as `brighton-boot` and `brighton-session` (including the threaded
session runtime, C lwIP network backend, host GL session hooks, and the
`brighton_session_*` C ABI). Optional Bluetooth HID reuse was not done (still
independent of 2.0).
- `brighton-boot`: `BootArgsBuilder`, `BrightonBlockDisk`, `BrightonDevice`,
  `BrightonGuestServices`, `IOSMemoryLayout`, `KernelBootstrap`,
  `KernelEntries`, `KernelcachePatcher`, `MachOLoader`.
- `brighton-session`: `EmulationSession`, `BrightonRuntime`,
  `BrightonHostNetwork`, `BrightonWorkTiming`, snapshots, diagnostics,
  statistics, and the `brighton_session_*` C ABI.
- Optional: reuse the Bluetooth HID work from the `main` branch in Rust
  (unfinished there; independent of 2.0).

### Wave 7 — cutover — Rust engine, DBT and CLI tools verified on Windows x86-64; Swift removal pending

Added: `brighton-core` cdylib/staticlib (36 `brighton_*` C ABI entry points;
`tests/session_abi.c` passes on Windows against `brighton_core.lib`),
`brighton-jit` + `brighton-display::frame`, `build.py --engine rust/--desktop-only`,
`scripts/build_core_rust.{ps1,sh}`, Makefile `core-rust`/`desktop-rust`/`ios-prep`,
`docs/rust-cutover.md`, `brighton-host-gl` (real ANGLE/EGL host bridge),
`brighton-cpu-dbt-x64` (x86-64 DBT backend), DBT wiring in `brighton-session`,
and `brighton-tools` (Rust `BrightonIOSPrep` / `BrightonDiskTool`, built via
cargo by `build.py`, `Makefile`, `scripts/build_core_rust.*`, packaging and zip
checks).

Verified in the current tree (see `docs/rust-cutover.md` for commands/evidence):

- `cargo test --manifest-path rust/Cargo.toml --workspace`: 149 suites,
  891 passed, 0 failed (22 crates). `brighton-tools`: 8/8;
  `tests/test_windows_runtime.py`: 5/5.
- Interpreter guest boot to the SpringBoard lock screen with real host GL on
  Windows x86-64 (10B500, `BRIGHTON_NO_DBT=1`): ANGLE on Direct3D11, GL hook
  failures 0, `brighton_session_frame` full-frame non-black, lock-screen
  screenshot captured. Combined real GL + SSH 500 s run: 240/240 snapshots
  RUNNING, banner at 209.06 s, `boot_screen 1→0` at 381.27 s, clean stop.
- DBT/x86-64 JIT full boot: fixed the stale local extended-TLB bug (regression
  test `tlb_maintenance_outside_the_engine_invalidates_translated_entries`);
  430 s live run with real GL stayed RUNNING, `boot_screen=0`, SSH banner at
  ~216 s, frames 640×960 full non-black, no GL errors. Throughput optimization
  is done and verified: clean 60 s `boot_guest.exe 60` retired 10,723,296,198 =
  178.72 MIPS average (301.8 MIPS busy rate; active phases 200–385 MIPS), ~2.5×
  the 71.6 MIPS pre-optimization baseline and at parity with Swift JIT (~300
  MIPS); `boot_screen` reaches 0 at ~48.6 s under JIT. Live JIT + real ANGLE GL
  run (`boot_guest_gl.exe 260`, 10B500): RUNNING the whole 260 s, SSH banner
  `SSH-2.0-dropbear_2026.94` (attempts=5), `boot_screen=0`, GL acquired 25 /
  changes 24 / nonblack 614400 of 614400 / errors=0, `hook.failures=0`,
  `hook.window_failures=0`, retired 12,698,647,975, stop/destroy code 0.
- Guest network/SSH: host forward to guest port 22 and
  `SSH-2.0-dropbear_2026.94` banner after the allocator-hook fix (both JIT and
  interpreter).
- Python packaging/runtime tests: 43 OK, 12 skipped; Rust desktop build stages
  no Swift runtime DLLs; Swift is only needed for the `--engine swift` fallback.

Remaining:

- Verify touch/input, audio and disk persistence through the full desktop host,
  Flutter GUI runtime, Linux/macOS packaging and Android native staging.
- Delete the Swift engine sources/build steps per the checklist in
  `docs/rust-cutover.md`: `engine/`, `tests/swift/`, `Package.swift`, the Swift
  tool mains (already superseded by `brighton-tools`), and `core/rust/` after
  moving the files `brighton-cpu-dbt-x64` includes via `#[path]`; switch Android
  from the Swift core to `brighton-core`; remove Swift setup/branches from
  `build.py`, `Makefile` and CI.
- `brighton-core` cdylib/staticlib built by `cargo`, exports the unchanged
  session header.
- Rewrite remaining host C if any (most host C paths are built as object/lib
  inputs now; `app/native`, `tools/desktop/main.c`, `core/display/brighton_frame.c`
  remain C by design).

## Verification

- per crate: `cargo test --manifest-path rust/Cargo.toml`. ✅ workspace run:
  149 suites / 891 passed / 0 failed (current tree, 2026-12-29; 22 crates).
- each wave: new crate tests equal or exceed the ported Swift test count. ✅
  (ported crate test totals exceeded the Swift reference counts at each wave
  landing).
- `tests/session_abi.c` passes against Rust `brighton-core` at cutover. ✅
  (`session c abi passed` against the rebuilt
  `build/rust/host/brighton_core.lib`, 36 `brighton_*` exports).
- cold boot, touch input, frame output, guest disk write checked manually once
  per wave against the Swift build.
  - Rust engine 10B500 cold boot to SpringBoard lock screen with real host GL:
    ✅ interpreter (`BRIGHTON_NO_DBT=1`, Windows x86-64, 500 s combined run,
    verified) and ✅ DBT/JIT (430 s run, verified).
  - Guest network/SSH forward + banner: ✅ interpreter (banner 209.06 s in the
    500 s run) and ✅ DBT/JIT (banner ~216 s in the 430 s run).
  - DBT/JIT full guest boot: ✅ verified on Windows x86-64 after the
    local-extended-TLB generation fix (regression test
    `tlb_maintenance_outside_the_engine_invalidates_translated_entries`).
    Non-x86-64 and `BRIGHTON_NO_DBT=1` fall back to the interpreter.
    Throughput optimization is done: 178.72 MIPS average / 301.8 MIPS busy rate
    over a clean 60 s run (~2.5× the 71.6 MIPS baseline, parity with Swift JIT);
    `boot_screen` reaches 0 at ~48.6 s under JIT (vs ~381–412 s interpreter).
  - CLI tools ported to Rust (`brighton-tools`, 8/8 tests; binaries smoke-tested
    for usage/unknown device/errors); successful disk-edit commands against a
    real HFS image not smoke-tested (no fixture; firmware tests cover behavior).
  - touch input, audio, guest disk persistence through the full desktop host:
    not yet re-verified on the Rust engine.
  - Linux/macOS packaging, Android native staging, Flutter GUI runtime: not yet
    verified on the Rust path.

## Status update (2026-12-29, final)

DBT throughput optimization is done and verified (Windows x86-64). Clean 60 s
`boot_guest.exe 60`: retired 10,723,296,198 = 178.72 MIPS average (301.8 MIPS
busy rate over 35.53 s busy; active phases 200–385 MIPS), ~2.5× the previous
4.30B / 71.6 MIPS baseline and at parity with the Swift JIT (~300 MIPS claim);
`boot_screen` reaches 0 at ~48.6 s under JIT (vs ~381–412 s interpreter). Stats:
entries 18,540,312, blocks 680,947, interpreted 118,636,531, tlb_refilled
11,046,425, deopts 21,446, pages_invalidated 252, flushes 0, evictions 5.
Optimizations: stop-address refresh only on breakpoint/native-hook changes;
cached CPU fields / skipped unchanged register-bank/VFP copies; direct fast TLB
lookup in `translated_address` + hot translation cache; no per-block
byte-conversion allocations; deferred CPU TLB flush after in-place interpreter
invalidations; fast MMIO load/store path in the x86-64 in-place interpreter;
adaptive shorter fallback interpreter slices; native-hook breakpoint fix (run
the declined instruction directly instead of remove/re-add stop address);
removed hot-path touch diagnostics formatting and reduced bridge/status
overhead. Regression tests added for stop-address refresh invalidation, deferred
CPU TLB flush and device fast-path loads/stores; `dbt_x64` suite 8/8. Full live
JIT + real ANGLE GL run (`boot_guest_gl.exe 260`, 10B500): RUNNING all 260 s,
no restart, SSH banner `SSH-2.0-dropbear_2026.94` (attempts=5), `boot_screen=0`,
GL acquired 25 / changes 24 / max nonblack 614400 of 614400 / last 640x960 /
errors=0, `hook.compositor_presents=242`, `hook.compositor_shown=229`,
`hook.failures=0`, `hook.window_failures=0`, retired 12,698,647,975,
stop/destroy code 0. `cargo test --workspace`: 149 suites, 891 passed, 0 failed.
Known limitations now exclude DBT throughput; non-x86-64 targets and
`BRIGHTON_NO_DBT=1` still use the interpreter. Details: `docs/rust-cutover.md`.

## Status update (2026-12-29, later)

DBT full boot is fixed and verified (Windows x86-64): the earlier ~79 s
`RESTARTING` crash was caused by `SessionDbtCpu` not tracking CPU
`tlb_generation` changes from outside the engine (fallback `cpu.run_for()`,
deopt single-steps, native hooks), leaving stale host mappings; launchd then
called `reboot(1, 0, ...)`. Fixes in
`brighton-session/src/dbt_session.rs` (`seen_cpu_tlb_generation`) and
`brighton-cpu-dbt-x64/src/backend.rs` (keep interpreter helpers chosen by
`sync_in()`), with regression test in `brighton-session/tests/dbt_x64.rs`.
Long JIT + real ANGLE GL run (430 s) stayed RUNNING, reached the SpringBoard
lock screen (640×960, full non-black) and SSH banner at ~216 s; combined
interpreter run (500 s) passed 240/240 RUNNING snapshots with SSH banner at
209.06 s and clean stop/destroy. `cargo test --workspace`: 149 suites,
888 passed, 0 failed across 22 crates (891 after the later optimization
tests). The two CLI tools are now the Rust
`brighton-tools` crate (`BrightonIOSPrep`, `BrightonDiskTool`), built via cargo
by `build.py`, `Makefile`, staging scripts, packaging and zip checks; Swift is
only needed for the `--engine swift` fallback. Remaining Swift cleanup
(`engine/`, `tests/swift/`, `Package.swift`, the original tool mains, `core/rust`
after moving `#[path]`-included files, Android switch to `brighton-core`,
Swift branches in build/CI) is tracked in `docs/rust-cutover.md`. Performance
note: clean 60 s JIT ~71.6 MIPS avg vs interpreter ~28.6 MIPS avg (~2.5×)
(superseded by the final update: optimization completed). Details:
`docs/rust-cutover.md`.

## Status update (2026-12-29, earlier)

Waves 0–7 are ported; the workspace had 21 crates (added `brighton-host-gl` and
`brighton-cpu-dbt-x64`; `brighton-tools` not yet ported). Interpreter live
verification covered SpringBoard via real ANGLE/EGL and guest SSH; DBT was then
wired but its full boot crashed and documented as experimental. Superseded by
the later update above.

## Wave 1 task list (historical, all done)

- [x] Task 1: workspace + `brighton-shared` (+ tests)
- [x] Task 2: `brighton-memory` (+ tests), incl. `MMIORegion`, `SegmentedMemoryBus`, `FlatPhysicalMemory`
- [x] Task 3: `brighton-interrupts` `PL192InterruptController` (+ ported tests)
- [x] Task 4: `brighton-timers` `S5L8930XTimer` + `S5L8930XWatchdog` (+ tests)
- [x] Task 5: `brighton-mmu` + `brighton-input` (+ tests)
