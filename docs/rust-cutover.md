# rust cutover

`rust/crates/brighton-core` is the pure-Rust replacement for the Swift
`BrightonEngine` / `BrightonCore` library. It exports the unchanged C session
ABI (`core/session/brighton_session.h`) and produces:

- Windows: `brighton_core.lib` (staticlib), `brighton_core.dll` + `brighton_core.dll.lib` (cdylib)
- Unix: `libbrighton_core.a` (staticlib), `libbrighton_core.so` / `libbrighton_core.dylib` (cdylib)

## status

Status of commit `5b43cc4` plus the current integration work in the tree
(2026-12-29).

### done

- **Waves 0–7 are ported.** The workspace in `rust/Cargo.toml` has 22 crates:
  shared, memory, mmu, interrupts, timers, input, crypto, compression,
  firmware, platform, display, hooks, cpu, cpu-dbt, cpu-dbt-x64, boot, host,
  session, core, host-gl, jit and tools (`brighton-tools`). The two CLI tools
  `BrightonIOSPrep` and `BrightonDiskTool` are now Rust binaries in
  `brighton-tools`.
- **Tests:** `cargo test --manifest-path rust/Cargo.toml --workspace` passes:
  149 test suites, 891 passed, 0 failed (fresh run during this update; counts
  grow as other agents add tests). `brighton-tools`: 8/8;
  `tests/test_windows_runtime.py`: 5/5.
- **C ABI:** `brighton-core` builds cdylib + staticlib and exports 36
  `brighton_*` entry points (26 `brighton_session_*` plus the
  prepare/disk/diagnostics/GL-bridge functions from
  `core/session/brighton_session.h`). `tests/session_abi.c` passes
  (`session c abi passed`) against the rebuilt
  `build/rust/host/brighton_core.lib`.
- **Packaging/CI default:** `build.py` / `windows` / `linux` / `macos` default
  to `--engine rust` (`--engine swift` or `BRIGHTON_ENGINE=swift` remains as a
  temporary fallback while the Swift sources are in tree). `build.py` now
  builds `BrightonIOSPrep` and `BrightonDiskTool` via cargo
  (`build_rust_tools`, `-p brighton-tools --bins`) instead of Swift; `Makefile`
  `ios-prep` uses cargo; `scripts/build_core_rust.{ps1,sh}` stage both
  binaries; packaging scripts and zip checks are updated for the Rust tools.
  Swift is now only needed for the `--engine swift` fallback.
  `Makefile` defaults `BRIGHTON_ENGINE` to `rust` (`make desktop` is the Rust
  path); `--desktop-only` / `BRIGHTON_DESKTOP_ONLY=1` / `-DesktopOnly` skips
  the CLI tools and builds only `brighton-desktop` with no Swift toolchain and
  no Swift runtime DLLs. Python packaging/runtime tests: 43 OK, 12 skipped.
- **Guest network/SSH: verified working** (fix below).
- **Real host GL/EGL: verified working on Windows x86-64** (fix below).
- **DBT/x86-64 JIT: verified for full boot on Windows x86-64** (bug fixed
  below). Non-x86-64 targets and `BRIGHTON_NO_DBT=1` fall back to the
  interpreter, which is also fully verified.
- **Combined interpreter verification** (real GL + SSH, 500 s): 240/240
  snapshots RUNNING, full SpringBoard lock screen, SSH banner, see below.

### guest network / SSH (fixed)

Root cause: `dev.brighton.netd.plist` expects `brighton_netd_desktop` / utun
unit 64, and the `ifnet_allocate_extended` hook names the interface `en0`.
Non-persistent sessions did not install the `BrightonDesktopLink` allocator
hook, so the daemon exited before opening `/dev/uart.debug`.

Fix: `brighton-session/src/session.rs` auto-installs the allocator hook when
networking is enabled, the device is an iPod touch 4 (`iPod4,1`) and
`BrightonDesktopLink::supports(...)` matches the kernel; `BrightonDesktopLink::ALLOCATOR`
is added to `hook_addresses`. Covered by
`uart_and_network_link_loop_slip_bytes_in_both_directions` in
`brighton-session/tests/network_link.rs`.

Live interpreter smoke (600 s, `BRIGHTON_NO_DBT=1`):

- `forward tcp 127.0.0.1:22 -> bound=...`
- `ssh banner t=283.50s after 51 attempt(s): SSH-2.0-dropbear_2026.94`
- `ios net: from_ios=267 to_ios=400 dropped_from_ios=56 tcp_opened=10 dns=10`

### real host GL / EGL (done, verified on Windows x64)

New crate `rust/crates/brighton-host-gl`:

- `build.rs` compiles the existing `app/native/*.c` host GL bridge with
  `clang` + `llvm-lib`/`llvm-ar` and links ANGLE (`libEGL` / `libGLESv2`) and
  zlib. SDK locations come from `BRIGHTON_GRAPHICS` / `BRIGHTON_ZLIB` (and
  `BRIGHTON_CC` for clang); on Windows the defaults are
  `D:\dev\sdks\angle-windows-x64` and `D:\dev\sdks\zlib-windows-x64`.
- Registers the host callbacks through `brighton_set_gl_backend`.
- `HostScreen` is an EGL ES2 consumer context on the shared display: it
  acquires presented images with `brighton_ios_gl_acquire`, reads them back as
  RGBA, releases them with `brighton_ios_gl_release`, and writes
  `brighton-ui-frame.ppm` / `.rgba` in the output directory.
- Binary `boot_guest_gl` (see [running the GL smoke](#running-the-gl-smoke))
  boots the guest with the real GL backend, forwards local TCP 22 and probes
  the SSH banner.

Rust-side fixes landed with it:

- `GLCPU::contiguous_host_span` and `SessionGlCpu::contiguous_host_span`
  (MMU page walk for contiguous guest spans).
- `gl_memory_trampoline` handles `access == 4` (`BRIGHTON_GL_READ_SPAN`).
- The last presented GL image is stored and returned by
  `brighton_session_frame` after presentation (BGRA); before the first
  presentation it returns the guest scanout / boot logo.

Verified on the 10B500 interpreter (`BRIGHTON_NO_DBT=1`, Windows x86-64):

- Earlier 500 s run: ANGLE reports `NVIDIA GeForce RTX 5060 Direct3D11`;
  `gl.calls=2582 hook.slots=2548 hook.failures=0`;
  `hook.compositor_presents=112 gl.image_presents=100 gl.acquired=84 errors=0`;
  `boot_screen 1→0 at 412.09s`; `brighton_session_frame`
  `max_nonblack=614400/614400`. Screenshot of the SpringBoard lock screen
  (carrier "Brighton", clock/date, water wallpaper, slide to unlock, camera
  icon) saved at
  `C:\Users\User\AppData\Local\Temp\brighton-gl-smoke2\brighton-ui-frame.png`
  (local verification artifact, not a repo file).
- Combined real GL + SSH run (500 s): all 240/240 snapshots RUNNING with
  `jit=0`; SSH banner `SSH-2.0-dropbear_2026.94` at 209.06 s; `boot_screen`
  1→0 at 381.27 s; panel dims at 470.99 s; `hook.slots=6504`,
  `hook.compositor_presents=291`, `hook.failures=0`; `gl.calls=6599`,
  `gl.image_presents=279`, `gl.acquired=200`; `session_frame
  max_nonblack=614400`; screenshot 640×960, 614400 non-black pixels, 12416
  distinct colors; clean stop/destroy. `tests/session_abi.c` passes
  (`session c abi passed`) against the rebuilt `brighton_core.lib`.

Host GL has only been verified on Windows x86-64; Linux/macOS host GL has not
been exercised.

### DBT / x86-64 JIT (verified full boot on Windows x86-64)

- New crate `brighton-cpu-dbt-x64` compiles
  `core/rust/src/{mmu,cpu,compiler,interpreter,x64}.rs` via `#[path]` and
  implements `BlockCompilerBackend` / `HostBackend` / `JitMemory` over
  `brighton-jit`.
- `brighton-session/src/dbt_session.rs` adapts `brighton_cpu::Cpu` to
  `DbtCpu` (768-byte raw register block, 6 TLB banks, code-page watch bus) and
  `DbtSession` wraps `DBTEngine`.
- `jit_available=true` on x86-64 Windows/Linux; non-x86-64 targets and
  `BRIGHTON_NO_DBT=1` / `BRIGHTON_DBT=0|off` fall back to the interpreter.
- Tests: `brighton-cpu-dbt-x64/tests/compile.rs`,
  `brighton-session/tests/dbt_x64.rs` (8/8, including
  `tlb_maintenance_outside_the_engine_invalidates_translated_entries` and
  regression tests for stop-address refresh invalidation, deferred CPU TLB
  flush and device fast-path loads/stores) and
  `brighton-session/tests/dbt_x64_disabled.rs`.

**Fixed full-boot bug (the earlier ~79 s `RESTARTING` crash is resolved).**
Root cause: `SessionDbtCpu`'s local extended TLB did not notice TLB maintenance
performed by the CPU outside the DBT (fallback `cpu.run_for()`, deopt
single-steps, native hooks). CPU `tlb_generation` changes were not tracked, so
stale host mappings survived; guest `strlen` walked out of a mapped page and
launchd called `reboot(1, 0, ...)`, leading to `RESTARTING` at ~79 s.

Fix:
- `brighton-session/src/dbt_session.rs`: track `seen_cpu_tlb_generation`;
  clear the local TLB and bump its generation whenever the CPU generation
  changes during refresh/step/flush.
- `brighton-cpu-dbt-x64/src/backend.rs`: preserve interpreter helpers chosen
  by `sync_in()` instead of overwriting them in `run_inner()`.
- Regression test `tlb_maintenance_outside_the_engine_invalidates_translated_entries`
  in `brighton-session/tests/dbt_x64.rs` (failed before the fix, passes now).

Long live run with JIT + real ANGLE GL (430 s, Windows x86-64, 10B500):

- stayed RUNNING; `boot_screen=0`
- SSH banner `SSH-2.0-dropbear_2026.94` at ~216 s
- `hook.compositor_presents=106`, `gl.image_presents=93`, `gl.acquired=70`;
  frames `640x960 nonblack=614400`; no GL errors
- `retired=8.95B`, `virtual_time=14.96B` over 430 s (the run was concurrent
  with another emulator, so throughput was contended)

Performance (optimization done and verified):

- Clean 60 s JIT benchmark (`boot_guest.exe 60`, no concurrent load):
  retired **10,723,296,198** = **178.72 MIPS average** over 60 s wall
  (**301.8 MIPS busy rate** over 35.53 s busy; the rest is guest idle/WFI).
  The pre-optimization baseline was 4.30B / 71.6 MIPS, so this is ~2.5× faster;
  representative active phases run 200–385 MIPS. `boot_screen` transitions to
  0 at ~48.6 s under JIT (vs ~381–412 s interpreter). Stats: entries
  18,540,312, blocks 680,947, interpreted 118,636,531, tlb_refilled 11,046,425,
  deopts 21,446, pages_invalidated 252, flushes 0, evictions 5. The ~301.8
  MIPS busy rate reaches parity with the Swift JIT (~300 MIPS claim).
- Optimizations: stop-address refresh only on breakpoint/native-hook changes
  (no per-entry `HashSet` rebuild); cached CPU fields and skipped unchanged
  register-bank/VFP copies; direct fast TLB lookup in `translated_address` plus
  a hot translation cache; no per-block byte-conversion allocations; deferred
  CPU TLB flush after in-place interpreter invalidations (flushed before CPU
  steps/runs/hooks/walks); fast MMIO load/store path in the x86-64 in-place
  interpreter; adaptive shorter fallback interpreter slices after untranslatable
  blocks; native-hook breakpoint fix (run the declined instruction directly
  instead of remove/re-add the stop address, which invalidated translated
  pages); removed hot-path touch diagnostics formatting and reduced
  bridge/status overhead.
- Regression tests added for stop-address refresh invalidation, deferred CPU
  TLB flush and device fast-path loads/stores; `dbt_x64` suite 8/8.

Full live JIT + real ANGLE GL run (`boot_guest_gl.exe 260`, 10B500, Windows
x86-64): stayed RUNNING the entire 260 s with no restart; SSH banner
`SSH-2.0-dropbear_2026.94` (attempts=5); final `boot_screen=0`; GL acquired 25
frames / 24 changes / max nonblack 614400 of 614400 / last 640x960 / errors=0;
`hook.compositor_presents=242`, `hook.compositor_shown=229`,
`hook.failures=0`, `hook.window_failures=0`; retired at end 12,698,647,975;
stop/destroy code 0.

DBT switches:

- `BRIGHTON_NO_DBT=1` or `BRIGHTON_DBT=0|off` — disable the x86-64 DBT and run
  the interpreter (also the default behavior on non-x86-64 targets).
- `BRIGHTON_ASYNC_TRANSLATION` — enable asynchronous block translation.
- `BRIGHTON_DBT_MEASURE`, `BRIGHTON_DBT_TIME_INTERPRETED`,
  `BRIGHTON_DBT_PROFILE_INTERPRETED`, `BRIGHTON_DBT_RECORD_BLOCKS` —
  translation/interpretation diagnostics.
- `BRIGHTON_SWIFT_INTERPRETER` — keep the old interpreter path for comparison.

### CLI tools (ported to Rust)

- New crate `rust/crates/brighton-tools` provides the bins `BrightonIOSPrep`
  and `BrightonDiskTool` with the same CLI and exit codes as the Swift tools.
  It uses `brighton_firmware::ios_preparation::prepare`, `DiskEditor` and
  `DiskResize`.
- `build.py` builds them via cargo (`build_rust_tools`), `Makefile` `ios-prep`
  uses cargo, `scripts/build_core_rust.{ps1,sh}` stage both binaries, and
  packaging/zip checks are updated.
- Tests: `brighton-tools` 8/8; `tests/test_windows_runtime.py` 5/5. Binaries
  smoke-tested for usage, unknown device and error exits. Successful disk
  commands against a real HFS image were not smoke-tested (no fixture);
  `brighton-firmware` tests cover that behavior.

### boot examples

- `brighton-host-gl` bin `boot_guest_gl` opens the SSH forward and probes the
  banner (first line only), drains final diagnostic messages after stop
  (printing `ios net:` statistics), and writes `brighton-ui-frame.ppm`/`.rgba`.
- `brighton-core` example `boot_guest` prints all `engine.*` statistics
  (`cargo run --release --manifest-path rust/Cargo.toml -p brighton-core
  --example boot_guest -- [seconds] [guest-dir]`).

### still Swift (kept as reference for now)

- Reference sources: `engine/`, `tests/swift/`, `Package.swift`, and the
  original tool mains `tools/ios-prep/main.swift` / `tools/disk-tool/main.swift`
  (superseded by the Rust bins in `brighton-tools`).
- `core/rust` is still built by the legacy Swift engine and is included by
  `brighton-cpu-dbt-x64` via `#[path]` (`core/rust/src/{mmu,cpu,compiler,interpreter,x64}.rs`);
  `brighton-host-gl/build.rs` also adds `core/rust/include`. Move those files
  before deleting `core/rust`.
- `--engine swift` / `BRIGHTON_ENGINE=swift` is the only path that needs
  `swiftc`. The default Rust build (`build.py`, `Makefile`, packaging, cargo
  tools) does not. CI still has Swift setup steps to clean up.
- Android native staging still uses the Swift core
  (`scripts/build_core_android.sh`).

### not yet verified

- Linux and macOS packaging/build steps (updated in tree, not executed on the
  Windows host used for this cutover; verify in CI or on a native host).
- Flutter GUI end-to-end runtime behavior against the Rust desktop runtime
  (the desktop CLI/session, CLI tools and host GL smoke are verified; the
  Flutter app itself has not been re-run in this pass).
- Android native core on Rust (`scripts/build_core_android.sh` still Swift).
- Touch/audio/disk persistence through the full desktop host beyond the
  session/ABI/GL/SSH smoke runs.
- `BrightonDiskTool` successful disk-edit commands against a real HFS image
  fixture.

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

`BRIGHTON_CARGO` picks cargo and `BRIGHTON_RUST_FLAGS` adds rustc flags. Both
staging scripts also build `brighton-tools` and stage `BrightonIOSPrep` /
`BrightonDiskTool` beside the core library.

`build.py` also builds `brighton-core` and `brighton-tools` itself in its
per-target work directory when the Rust engine is selected.

## selecting the engine in build.py

`build.py` defaults to the Rust engine. `--engine swift` or
`BRIGHTON_ENGINE=swift` selects the legacy Swift engine while its sources
remain.

```powershell
# Windows desktop only, linked directly against brighton-core (no CLI tools)
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB" `
    --desktop-only

# full native runtime: brighton-desktop uses the Rust core and the CLI tools
# are the Rust bins from brighton-tools (no Swift toolchain)
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB"
```

- The default Rust mode needs no `swiftc` and stages no Swift runtime DLLs.
  `build.py` builds `brighton-desktop` against `brighton_core.lib` plus
  `brighton-tools` (`BrightonIOSPrep`, `BrightonDiskTool`) with cargo. On
  Windows it links the C desktop objects with `clang`, plus the Windows system
  libraries Rust std needs (`synchronization`, `userenv`, `advapi32`, `ole32`,
  `oleaut32`, `uuid`, `ntdll`, `shell32`).
- `--desktop-only` skips `BrightonIOSPrep` and `BrightonDiskTool` and builds
  only `brighton-desktop`.
- `--rust-core <path>` or `BRIGHTON_CORE_LIB` points `build.py` at a prebuilt
  `brighton_core.lib` / `brighton_core.dll.lib` / `libbrighton_core.a` /
  `libbrighton_core.so` / `libbrighton_core.dylib` instead of building cargo.
- Static libraries are preferred. If only the shared library is produced,
  `build.py` stages `brighton_core.dll` (Windows) or the `.so` (Linux) and uses
  `$ORIGIN`; on macOS the dylib is copied and ad-hoc signed.
- `windows/__init__.py` accepts `brighton_core.dll` as a runtime DLL so the
  shared path is copied by `windows_libraries`; `scripts/check_windows_zip.py`
  allows it and does not require Swift runtime DLLs.

### Makefile

```bash
make core-rust                         # scripts/build_core_rust.sh host
make desktop-rust                      # build/rust/host/brighton-desktop
make ios-prep                          # cargo build -p brighton-tools (Rust CLI tools)
make desktop                           # core + ios-prep + brighton-desktop (BRIGHTON_ENGINE defaults to rust)
BRIGHTON_ENGINE=swift make desktop     # legacy Swift build
make test                              # C/Python/Swift + brighton-core cargo tests
```

`make desktop-rust` compiles `tools/desktop/main.c`, `core/display/brighton_frame.c`
and the `app/native` GL driver sources and links `build/rust/host/libbrighton_core.a`
(plus `-lpthread -ldl -lm`). `make ios-prep` builds the Rust CLI tools via
cargo and copies `BrightonIOSPrep`/`BrightonDiskTool` into `build/rust/host/`.

### packaging

- Windows: `./scripts/package_windows.ps1` builds the Rust runtime (including
  the Rust CLI tools), the Flutter bundle, checks the zip with
  `scripts/check_windows_zip.py` and writes
  `build/dist/Brighton-v<version>-windows-<arch>.zip`. `-DesktopOnly` omits the
  CLI tools. The Rust desktop zip needs no Swift runtime DLLs.
- Linux: `bash scripts/package_linux.sh` (set `BRIGHTON_DESKTOP_ONLY=1` to omit
  the CLI tools).
- macOS: `bash scripts/package_macos.sh` (set `BRIGHTON_DESKTOP_ONLY=1` to omit
  the CLI tools). macOS/Linux packaging steps are updated in-tree but were not
  executed on the Windows host used for this cutover; verify in CI or on a
  native host.

## verification

- `cargo test --manifest-path rust/Cargo.toml --workspace`: 149 suites, 891
  passed, 0 failed in the current tree.
- `cargo build --release -p brighton-core --manifest-path rust/Cargo.toml`
  (or `./scripts/build_core_rust.ps1` / `./scripts/build_core_rust.sh host`)
  and confirm the libraries in `build/rust/host/`
- `cargo test --release -p brighton-core --manifest-path rust/Cargo.toml`
- `py -3 -B -m windows --output <dir> --graphics <angle> --zlib <zlib> --desktop-only`
  and confirm the smoke test passes (`brighton-desktop.exe` with no arguments
  exits 2 and prints `usage: brighton-desktop`)
- `dumpbin /dependents brighton-desktop.exe`: in `--desktop-only` Rust mode the
  only non-system DLLs should be `libEGL.dll` and `libGLESv2.dll` (no
  `swiftCore.dll`, `Foundation.dll`, `dispatch.dll`)
- Python packaging/runtime tests: `py -3 -m unittest discover -s tests -p "test_*.py"`
  (43 OK, 12 skipped in the current tree)
- C ABI against Rust core (Windows, from a developer shell):

  ```powershell
  clang -std=c99 -Icore/session tests/session_abi.c build/rust/host/brighton_core.lib `
      -lbcrypt -lws2_32 -lsynchronization -luserenv -ladvapi32 -lole32 `
      -loleaut32 -luuid -lntdll -lshell32 -o session-abi.exe
  ./session-abi.exe   # prints "session c abi passed"
  ```

  On Unix link `tests/session_abi.c build/rust/host/libbrighton_core.a -lpthread -ldl -lm`.

### running the GL smoke

`brighton-host-gl` needs the ANGLE runtime DLLs (`libEGL.dll`,
`libGLESv2.dll`) next to the binary or on `PATH`, and the ANGLE/zlib SDK paths
for the build script. On Windows x64, with a prepared 10B500 guest directory:

```powershell
$env:BRIGHTON_GRAPHICS = "D:\dev\sdks\angle-windows-x64"
$env:BRIGHTON_ZLIB = "D:\dev\sdks\zlib-windows-x64"
# default: x86-64 DBT (verified). Set BRIGHTON_NO_DBT=1 to run the interpreter.
cargo run --release --manifest-path rust/Cargo.toml -p brighton-host-gl `
    --bin boot_guest_gl -- 430 <guest-dir> <output-dir>
```

`boot_guest_gl` arguments are `[seconds] [guest-dir] [output-dir]`
(`BRIGHTON_BOOT_SECS` overrides the default 420 s; the guest defaults to
`D:\dev\brighton-data\guests\10B500`, output to
`%TEMP%\brighton-gl-smoke`). It samples `brighton_session_frame` once a second,
acquires presented GL frames, forwards `127.0.0.1:22`, probes the SSH banner
(first line only), drains final diagnostic messages after stop (printing
`ios net:` statistics), and writes `brighton-ui-frame.ppm` / `.rgba` when the
UI changes.

Expected signs of a working boot + host GL run: `gl.calls` and `hook.slots`
grow with `hook.failures=0`; `gl.image_presents`, `gl.acquired` and
`hook.compositor_presents` grow with `errors=0`; `boot_screen` flips from 1 to
0 and `session_frame max_nonblack` fills the frame; `ssh banner=SSH-...`
appears; `ios net:` counters show `from_ios`/`to_ios` traffic and `tcp_opened`.
Both the JIT run (430 s, `jit=1`, banner ~216 s) and the interpreter run
(500 s, `jit=0`, banner 209.06 s) reached this state on Windows x86-64. The
lock-screen screenshot from the verified interpreter run is at
`C:\Users\User\AppData\Local\Temp\brighton-gl-smoke2\brighton-ui-frame.png`
(local artifact, not checked in).

## Swift removal (done)

Done: Swift engine sources (`engine/`, `tests/swift/`, `Package.swift`,
`tools/ios-prep`, `tools/disk-tool`), the legacy `core/rust` helper crate
(its DBT sources now live in `brighton-cpu-dbt-x64/src/dbtr/`), the Swift
branches in `build.py`/`Makefile`/packaging/CI and the Android Swift+OpenSSL
build (now `scripts/build_core_rust.sh android`, verified with NDK 27 and the
JNI lib linked locally) are removed. The checklist below is kept as the
record of what was removed. Still open: Linux/macOS packaging runs on those
hosts and a full Android APK build in CI.

1. **CLI tools — done (Rust).** `BrightonIOSPrep` and `BrightonDiskTool` are
   built from `rust/crates/brighton-tools` (same CLI and exit codes as the
   Swift mains) and wired through `build.py` (`build_rust_tools`), `Makefile`
   `ios-prep`, `scripts/build_core_rust.{ps1,sh}`, packaging and zip checks.
   Remaining: confirm Flutter runtime/bundle expectations point at the staged
   Rust binaries and keep `tools/ios-prep`/`tools/disk-tool` only as reference
   until step 3 deletes the Swift mains.
2. **Guest verification — done on Windows x86-64 for both engines.** Boot to
   SpringBoard lock screen with real ANGLE/EGL GL, guest SSH, clean stop/destroy
   verified with JIT (430 s) and interpreter (500 s). Still to verify:
   touch/input, audio and disk persistence through the full desktop host, plus
   Linux/macOS packaging, the Flutter GUI runtime and Android.
3. **Delete Swift engine sources and build files** once the remaining host
   checks are done:
   - `engine/` (entire directory)
   - `tests/swift/` (entire directory; keep ported coverage in `rust/crates/*`)
   - `Package.swift` (and any `.swiftpm/` state; SwiftPM targets `BrightonEngine`,
     `BrightonCore`, `BrightonIOSPrep`, `BrightonDiskTool`, `BrightonEngineTests`)
   - `tools/ios-prep/main.swift`, `tools/disk-tool/main.swift` (now superseded
     by the Rust bins in `brighton-tools`)
   - legacy Swift hot-path helper: `core/rust/` (Cargo.toml, src, include, target),
     `scripts/build_rust.sh`, `scripts/check_rust_registers.py` and the Makefile
     `rust`/`core`/`ios-prep`/`abi-test`/swift test targets.
     **Do not delete `core/rust/src` and `core/rust/include` yet:**
     `brighton-cpu-dbt-x64/src/lib.rs` compiles
     `core/rust/src/{mmu,cpu,compiler,interpreter,x64}.rs` via `#[path]` and
     `brighton-host-gl/build.rs` adds `core/rust/include`; move those files into
     a Rust crate first.
4. **Remove Swift from build scripts** (current Rust paths already build
   `brighton-tools` with cargo and need no Swift; the remaining Swift branches
   are the `--engine swift` fallback and legacy helper builds):
   - `build.py`: drop `--engine`, `--swift`, `--swift-runtime`,
     `--desktop-only` (or keep it as "desktop only, skip tools"),
     `need_swift`, `swiftc -print-target-info`, `runtime_paths`,
     `engine/**/*.swift` compile, the `core/rust` (`brighton_rs`) cargo build
     and the `core/host|crypto|jit|compression` + `core/net` C core objects
     (keep C `app/native`, `core/display/brighton_frame.c`,
     `tools/desktop/main.c`, `core/session`, and
     `core/host/brighton_host_threads.h` if still used by `app/native`). Keep
     `build_rust_core` and `build_rust_tools`; keep `--rust-core`/`BRIGHTON_CORE_LIB`
     if prebuilt cores are useful.
   - `Makefile`: remove `BRIGHTON_SWIFT`, `BRIGHTON_ENGINE`, `BRIGHTON_HOST_LINKER`,
     `core`, `rust`, `abi-test` and all Swift test targets
     (`ios-wifi-test`, `ios-gl-memory-test`, `ios-gl-dispatch-test`,
     `ios-gl-driver-test`, `ios5-gl-test`, `ios3-gl-test`); `ios-prep` already
     builds `brighton-tools` via cargo; make `desktop` the Rust target and
     `abi-test` link `tests/session_abi.c` against `libbrighton_core.a`; keep
     only the C tests for still-C code (`frame-test`, `ios-ctl-test`,
     `pvrtc-test`, `ios-gl-format-test`, `stats-test`, `thread-test` if
     `core/jit/brighton_thread.c` remains).
   - `windows/__init__.py`: remove `swift*`/`foundation*`/`_foundationicu`/
     `blocksruntime`/`dispatch` from `RUNTIME` once no binary imports them;
     keep `brighton_core` and ANGLE/zlib patterns.
   - `scripts/package_windows.ps1`, `package_linux.sh`, `package_macos.sh`:
     drop `-Engine`/`BRIGHTON_ENGINE` switches and always build Rust desktop;
     keep the desktop-only switches only if skipping the Rust CLI tools is still
     useful; keep `check_windows_zip.py` desktop requirements (no Swift DLLs).
   - `scripts/check_windows_zip.py`: remove leftover `SWIFT` handling once no
     tool requires Swift runtime DLLs (always require only desktop files plus
     the Rust tools when not desktop-only, optional `brighton_core.dll`).
5. **CI (`.github/workflows/build.yml`):** remove the now-unneeded Swift
   setup/install steps (linux arm64 Swift tarball, `compnerd/gha-setup-swift`,
   comment "Swift is only installed for the two still-Swift CLI tools"),
   remove `BRIGHTON_SWIFTC` exports, the windows fallback to `swiftc.exe` for
   clang, the `core/rust` cargo test, and the Swift install in the macOS/Windows
   jobs; add `brighton-tools`/workspace tests as appropriate, keep cargo
   build/test of `brighton-core` and the C (`ios-gl-es30-test`) tests.
   Mark Android as pending cutover below.
6. **Android:** switch `scripts/build_core_android.sh` from SwiftPM
   `BrightonCore` + `scripts/build_rust.sh android` to
   `scripts/build_core_rust.sh android` and stage `libbrighton_core.so` into
   `build/android/arm64-v8a/`; update `scripts/build_jni_android.sh` link name
   (`-lbrighton_core`), `scripts/stage_android_core.py` manifest/ELF/export
   checks (drop `--swift-libs`), `scripts/package_android.sh`, the Android
   workflow (remove Swift Android SDK setup) and `docs/hosts/build.md`.
7. **Docs:** replace Swift source links in `docs/engine/**`, `docs/graphics/**`,
   `docs/guest/**`, `docs/development/**`, `docs/hosts/desktop.md` and
   `docs/hosts/build.md` with the Rust crate paths; delete this file or mark
   the cutover complete; remove Swift install notes from `windows/README.md`,
   `linux/README.md`, `macos/README.md` and `README.md` where no longer needed.
8. **Final checks:** `cargo test --manifest-path rust/Cargo.toml --workspace`,
   `make test`, full native desktop build + `tests/session_abi.c` against
   `libbrighton_core.a`/`brighton_core.lib`, packaging smoke test on each host,
   and a guest boot check (SpringBoard, touch, disk persistence, SSH/EGL, with
   both DBT enabled and `BRIGHTON_NO_DBT=1`).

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
- `scripts/build_rust.sh`, the SwiftPM `BrightonRust` target and the legacy
  `core/rust` crate are deleted; the DBT sources it held now live in
  `brighton-cpu-dbt-x64/src/dbtr/`.
- `brighton-host-gl/build.rs` compiles every `app/native/*.c` into a static
  library at cargo build time (`clang`, `llvm-lib` on Windows / `llvm-ar`
  elsewhere) and links `libEGL`, `libGLESv2`, `z` (plus `m`/`pthread` outside
  Windows). Set `BRIGHTON_GRAPHICS` and `BRIGHTON_ZLIB` to the SDK roots, and
  `BRIGHTON_CC` to override `clang`.
- `brighton-session` installs the `BrightonDesktopLink` allocator hook
  automatically for iPod touch 4 sessions with networking enabled when the
  kernel matches; this is required for `brighton_netd_desktop` to keep
  `/dev/uart.debug` open (the SSH root cause).
- DBT is enabled by default on x86-64 Windows/Linux unless `BRIGHTON_NO_DBT=1`
  or `BRIGHTON_DBT=0|off` is set. Both the DBT path (430 s run, banner ~216 s)
  and the interpreter path (`BRIGHTON_NO_DBT=1`, 500 s run, banner 209.06 s)
  are verified for full guest boot, SSH and host GL on Windows x86-64. The
  earlier ~79 s `RESTARTING` crash was the stale local-TLB mapping bug fixed in
  `dbt_session.rs`/`backend.rs` (regression test
  `tlb_maintenance_outside_the_engine_invalidates_translated_entries`).
- `tests/session_abi.c` passes against the Rust static library on Windows
  (verified). The Swift engine build was not verified on the Windows host used
  for this cutover because its Swift toolchain fails to load the `Dispatch`
  module (`cannot load underlying module for 'Dispatch'`); `--engine swift` is
  only a fallback and requires a working Swift toolchain.
