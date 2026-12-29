# windows

use developer powershell for the host architecture. install clang, msvc with `dumpbin`, rust, python, angle and zlib. the desktop runtime and the CLI tools (`BrightonIOSPrep`, `BrightonDiskTool`) are built from the Rust engine by default; `swiftc` is only needed for the legacy `--engine swift` fallback. run this from the brighton checkout:

```powershell
# desktop runtime only
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB" --desktop-only

# full runtime including the Rust CLI tools
py -3 -B -m windows --output build/windows/bin `
    --graphics "$env:BRIGHTON_GRAPHICS" --zlib "$env:BRIGHTON_ZLIB"
```

`--engine rust` is the default; pass `--engine swift` only as a temporary fallback. point those variables at the sdks, with headers in `include/`, import libraries in `lib/` and dlls in `bin/`. the build checks exe dependencies and copies the required libraries (including `brighton_core.dll` if the cdylib path is used; the static `brighton_core.lib` is preferred). [desktop packaging](../docs/hosts/desktop.md), [rust cutover](../docs/rust-cutover.md)
