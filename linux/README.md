# linux

build the desktop runtime from the brighton checkout:

```bash
python3 -B -m linux --output build/linux/bin --desktop-only   # desktop runtime only
python3 -B -m linux --output build/linux/bin                 # also builds the Rust CLI tools
```

the Rust engine is the default (`--engine rust`; `--engine swift` is a temporary fallback). install rust, clang, openssl, zlib, egl, gles, patchelf and readelf. swift is only needed for the legacy `--engine swift` fallback. use `--cc` to pick the compiler. graphics needs an egl driver with opengl es 3.1.

the output holds `brighton-desktop` linked against `libbrighton_core.a` (or a staged `libbrighton_core.so` if only the cdylib is available), plus the Rust `BrightonIOSPrep`/`BrightonDiskTool` binaries unless `--desktop-only` is used. the elf runpath points to `$ORIGIN`, so the programs look for libraries beside them. pass the output directory to the meow packager with `--brighton-bin` to build a desktop bundle. [desktop packaging](../docs/hosts/desktop.md), [rust cutover](../docs/rust-cutover.md)
