# macos

install xcode and rust. use an angle sdk for the host architecture and build from the brighton checkout:

```bash
# desktop runtime only
python3 -B -m macos --output build/macos/bin \
  --cc "$(xcrun --find clang)" --graphics "$BRIGHTON_GRAPHICS" --desktop-only

# full runtime including the Rust CLI tools
python3 -B -m macos --output build/macos/bin \
  --cc "$(xcrun --find clang)" --graphics "$BRIGHTON_GRAPHICS"
```

the Rust engine is the default (`--engine rust`; `--engine swift` is a temporary fallback). set `BRIGHTON_GRAPHICS` to the sdk with headers in `include/` and `libEGL.dylib` and `libGLESv2.dylib` in `lib/`. the build copies the libraries beside the runtime (including `libbrighton_core.dylib` if the cdylib path is used; the static `libbrighton_core.a` is preferred), sets their dependency paths to `@loader_path` and signs the result ad hoc. [desktop packaging](../docs/hosts/desktop.md), [rust cutover](../docs/rust-cutover.md)
