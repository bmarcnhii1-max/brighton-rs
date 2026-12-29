# module tests

run these from the brighton checkout. the desktop engine is the Rust workspace
(`rust/Cargo.toml`, 22 crates):

```bash
cargo test --manifest-path rust/Cargo.toml --workspace   # 149 suites, 891 tests pass
cargo test --release -p brighton-core --manifest-path rust/Cargo.toml
```

`make test` runs the C, Rust (`brighton-core` cargo), Python and remaining
Swift tests; the legacy Swift tests still use
`swift test --build-system native --filter ClassName` until `tests/swift/` is
removed, and need an arm64 host to execute generated code. [build](../hosts/build.md),
[rust cutover](../rust-cutover.md), [makefile](../../Makefile)

Rust-side checks added in the current tree:

- `cargo test --manifest-path rust/Cargo.toml --workspace` covers all 22 crates,
  including `brighton-tools` (8/8 tests; Rust `BrightonIOSPrep` /
  `BrightonDiskTool`).
- C ABI: `tests/session_abi.c` linked against
  `build/rust/host/brighton_core.lib` prints `session c abi passed`.
- Guest network/SSH link: `brighton-session/tests/network_link.rs`
  (`uart_and_network_link_loop_slip_bytes_in_both_directions`) covers the UART
  SLIP link and the allocator-hook path.
- DBT: `brighton-cpu-dbt-x64/tests/compile.rs`,
  `brighton-session/tests/dbt_x64.rs` (8/8, including
  `tlb_maintenance_outside_the_engine_invalidates_translated_entries` for TLB
  maintenance outside the engine, plus stop-address refresh invalidation,
  deferred CPU TLB flush and device fast-path load/store regression tests) and
  `dbt_x64_disabled.rs`. DBT full guest boot and throughput optimization are
  verified on Windows x86-64 (clean 60 s: 178.72 MIPS average, 301.8 MIPS busy
  rate); non-x86-64 targets and `BRIGHTON_NO_DBT=1` (or `BRIGHTON_DBT=0|off`)
  use the interpreter. `BRIGHTON_ASYNC_TRANSLATION`,
  `BRIGHTON_DBT_MEASURE`, `BRIGHTON_DBT_TIME_INTERPRETED`,
  `BRIGHTON_DBT_PROFILE_INTERPRETED` and `BRIGHTON_DBT_RECORD_BLOCKS` are
  diagnostic switches; `BRIGHTON_SWIFT_INTERPRETER` keeps the old interpreter
  path for comparison.
- Host GL / guest boot smoke: `cargo run --release --manifest-path rust/Cargo.toml
  -p brighton-host-gl --bin boot_guest_gl -- 430 <guest-dir> <output-dir>`
  with `BRIGHTON_GRAPHICS`/`BRIGHTON_ZLIB` set (default x86-64 DBT, or set
  `BRIGHTON_NO_DBT=1` for the interpreter); see
  [build](../hosts/build.md#host-gl-smoke-boot_guest_gl) and
  [rust cutover](../rust-cutover.md) for the verified Windows x86-64 results
  (430 s JIT and 500 s interpreter runs). `brighton-core` example `boot_guest`
  prints all `engine.*` statistics.
- CLI tool binaries: `BrightonIOSPrep` / `BrightonDiskTool` were smoke-tested
  for usage, unknown device and error exits; successful disk-edit commands
  against a real HFS image were not smoke-tested (no fixture), but the
  `brighton-firmware` tests cover that behavior.
- Python packaging/runtime tests: `py -3 -m unittest discover -s tests -p "test_*.py"`
  (43 OK, 12 skipped). `tests/test_windows_runtime.py`: 5/5.

- `make abi-test` calls the engine from c.
- `make net-test` checks the network link with local sockets.
- `make frame-test` checks frame copies and pixel conversion.
- `make ios-ctl-test` checks the guest zip and tzif readers.
- `make pvrtc-test` and `make ios-gl-format-test` check texture decoding and format mappings.
- `make ios-gl-es30-test` uses Mesa with ES 3.0 and checks shared contexts, repeated presentation and pixel readback with and without EGL fence sync.
- `make ios-gl-test` checks the gl backend through egl and gles.
- `ARMv7CPUTests` and `ThumbExecutionTests` check arm and thumb execution.
- `TranslationCacheEvictionTests` and `TLBRetryExecutionTests` check invalidation and access retries.
- `BrightonPreparationTests`, `BrightonDiskEditorTests` and `HFSPlusJournalTests` check guest setup and disk edits.
- `./scripts/test_android_host.sh` runs java tests without launching the android ui.

for `BrightonDeviceBootTests.testBootLog`, set `BRIGHTON_BOOT_IOS` to a prepared guest directory. for `make ios-wifi-test`, set `BRIGHTON_WIFI_IPAD` to a prepared ios 5.1.1 directory and have the guest probe toolchain ready. both tests boot the guest. check the screen, egl and app installs in the frontend. [boot test](../hosts/build.md#boot-test), [guest probes](../../tests/ios), [logs](diagnostics.md)


## flutter

from `app/flutter`, run `flutter analyze` and `flutter test`. the widget tests drive the console without a guest disk or a native android view. `desktop_disk_status_test.dart` checks the saved disk state using temporary files. `desktop_console_test.dart` checks how the screen and controls move as the window shrinks. `console_test.dart` sends android status events and checks the controls that each state enables.

use a prepared working copy of a disk for runtime checks. launch the frontend, wait for the first frame, send a touch and press **Home**. stop the guest and open the same disk again to check that changes survive. see [console controls](../hosts/flutter.md) and [diagnostics](diagnostics.md).
