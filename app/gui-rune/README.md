# Brighton desktop GUI on Rune (prototype)

A Rust desktop console for Brighton built with [Rune](https://github.com/anomalyco/rune),
mirroring the Flutter console's look (warm dark theme, iPod touch 4 device frame, right-hand
console panel) while talking to the **real** guest runtime.

Status: prototype / spike, not wired into packaging yet. Android stays on Flutter.

## What works

- **Real guest frames**: spawns `brighton-desktop.exe` (same wire protocol as the Flutter
  frontend), parses dimensioned RGBA frames and shows them as a Rune `Pixels` texture inside
  the iPod frame (`640 × 960` panel).
- **Real input**: mouse taps/drags on the guest screen become touch down/move/up packets mapped
  into panel coordinates; the frame's Home, Sleep and volume buttons, the panel's round hardware
  buttons and Start/Stop all send the matching runtime events.
- **iOS setup flow**: if the guest directory has no `kernel.macho` / `tree.bin` / `disk.hfs`,
  the console shows the "iOS setup" card (progress bar, guest picker, Logs, disabled Start,
  "Operation in progress") and runs `scripts/prepare_ios.py` (download + disk preparation) with
  streaming logs; when that succeeds it boots the guest automatically.
- **Logs** modal (prep output + guest stderr) and a performance overlay fed by
  `brighton-performance` lines from the runtime.
- Window title `brighton`, app id `dev.brighton.app`, Rubik + JetBrains Mono Nerd Font from the
  Flutter assets, Brighton logo.

## Run

Build the runtime first (`build/windows/bin/brighton-desktop.exe`, `BrightonIOSPrep.exe`,
`scripts/prepare_ios.py`, `ios-tools/prebuilt/*`), then:

```powershell
cd app\gui-rune
$env:BRIGHTON_DATA_DIR = 'D:\dev\brighton-data\guests'   # managed guests root (contains 10B500\)
cargo run
```

Environment:

| Variable | Meaning |
| --- | --- |
| `BRIGHTON_DATA_DIR` | Guests root (default `%LOCALAPPDATA%\brighton\guests`); a fresh directory triggers the setup flow |
| `BRIGHTON_RUNTIME` | Runtime directory override (default: exe dir / repo `build/windows/bin`) |
| `BRIGHTON_PYTHON` | Python executable for `prepare_ios.py` (default `py -3`) |
| `BRIGHTON_CYDIA_CACHE` | Cydia package cache for preparation (default `<data>/cydia`) |
| `RUNE_CPU_FIRST` | Set to `only` if Rune cannot create a DX12 device on this machine (CPU painter fallback) |

Tests: `cargo test` (headless Rune `Runtime`: wire codecs, touch mapping, logo decoding,
hardware/phone button packets, screen drag packets, perf toggle, setup card + Logs modal).

## Known gaps vs the Flutter console

- Guest picker, settings, profiles, terminal, drag-and-drop install, immersive/compact modes and
  localization are not implemented yet.
- `--snap` headless PNG rendering needs a usable GPU adapter; on machines where
  `D3D12CreateDevice` fails, run with `RUNE_CPU_FIRST=only` and capture the window.
- Rune is pinned to a pre-release git revision; update the `rev` in `Cargo.toml` deliberately.
