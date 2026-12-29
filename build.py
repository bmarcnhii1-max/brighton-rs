#!/usr/bin/env python3
import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys

from linux import stage_runtime
from macos import mac_graphics
from windows import windows_libraries

ROOT = Path(__file__).resolve().parent
HEADERS = ("host", "jit", "crypto", "compression", "net", "rust")
TOOLS = ("BrightonIOSPrep", "BrightonDiskTool")
ARCHES = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}


def run(*args, capture=False, env=None):
    return subprocess.run(args, cwd=ROOT, check=True, text=True, env=env,
                          stdout=subprocess.PIPE if capture else None).stdout


def required(path):
    if not path.is_file():
        raise ValueError(f"missing build input: {path}")
    return path


def build_rust_core(env, target, work, windows, mac):
    """Build brighton-core from the rust/ workspace and return (link_lib, shared_lib)."""
    core_target = work / "rust-core"
    core_env = dict(env, CARGO_TARGET_DIR=str(core_target))
    run("cargo", "build", "--release", "-p", "brighton-core", "--target", target,
        "--manifest-path", ROOT / "rust" / "Cargo.toml", env=core_env)
    release = core_target / target / "release"
    if windows:
        static = release / "brighton_core.lib"
        import_lib = release / "brighton_core.dll.lib"
        dll = release / "brighton_core.dll"
        if static.is_file():
            return static, None
        if import_lib.is_file() and dll.is_file():
            return import_lib, dll
        raise ValueError(f"cargo did not produce brighton_core.lib or brighton_core.dll.lib in {release}")
    static = release / "libbrighton_core.a"
    shared = release / ("libbrighton_core.dylib" if mac else "libbrighton_core.so")
    if static.is_file():
        return static, None
    if shared.is_file():
        return shared, shared
    raise ValueError(f"cargo did not produce libbrighton_core.a or {shared.name} in {release}")


def build_rust_tools(env, target, work, output, windows):
    """Build the Rust CLI tools from rust/ and copy them into output."""
    tools_target = work / "rust-tools"
    tools_env = dict(env, CARGO_TARGET_DIR=str(tools_target))
    run("cargo", "build", "--locked", "--release", "-p", "brighton-tools", "--bins",
        "--target", target, "--manifest-path", ROOT / "rust" / "Cargo.toml", env=tools_env)
    release = tools_target / target / "release"
    ext = ".exe" if windows else ""
    binaries = []
    for name in TOOLS:
        source = release / f"{name}{ext}"
        if not source.is_file():
            raise ValueError(f"cargo did not produce {name}{ext} in {release}")
        binary = output / f"{name}{ext}"
        shutil.copy2(source, binary)
        binaries.append(binary)
    return binaries


def resolve_rust_core_path(path, windows):
    """Return (link_library, shared_library) for an explicit brighton-core artifact."""
    path = required(path)
    name = path.name
    if windows:
        lower = name.lower()
        if lower.endswith(".dll.lib"):
            dll = path.with_name(name[:-4])
            return path, dll if dll.is_file() else None
        if lower.endswith(".dll"):
            for candidate in (path.with_name(name + ".lib"), path.with_name(name[:-4] + ".lib")):
                if candidate.is_file():
                    return candidate, path
            raise ValueError(f"no import library beside {path}; pass brighton_core.lib or brighton_core.dll.lib")
        return path, None
    if name.endswith(".so") or name.endswith(".dylib"):
        return path, path
    return path, None


def build(args):
    os_name = platform.system()
    arch = ARCHES.get(platform.machine().lower())
    if not arch or os_name not in {"Linux", "Darwin", "Windows"}:
        raise ValueError(f"unsupported desktop host: {os_name} {platform.machine()}")
    windows = os_name == "Windows"
    mac = os_name == "Darwin"
    patchelf = shutil.which("patchelf") if os_name == "Linux" else None
    if os_name == "Linux" and patchelf is None:
        raise ValueError("patchelf is required to set the Linux runtime search path")
    ext = ".exe" if windows else ""
    target = arch + {"Darwin": "-apple-darwin", "Windows": "-pc-windows-msvc",
                     "Linux": "-unknown-linux-gnu"}[os_name]

    engine_mode = (args.engine or os.environ.get("BRIGHTON_ENGINE") or "rust").lower()
    if engine_mode not in {"swift", "rust"}:
        raise ValueError(f"unknown engine {engine_mode!r}; use swift or rust (BRIGHTON_ENGINE)")
    if engine_mode == "swift" and args.rust_core:
        raise ValueError("--rust-core requires --engine rust")
    desktop_only = args.desktop_only
    # the CLI tools are Rust (brighton-tools); only the legacy Swift desktop
    # engine needs a Swift toolchain
    need_swift = engine_mode == "swift"

    graphics = args.graphics
    zlib = args.zlib
    if (windows or mac) and graphics is None:
        raise ValueError("--graphics must point to a native EGL/GLES 3.1 SDK on macOS and Windows")
    if windows and zlib is None:
        raise ValueError("--zlib must point to a native zlib SDK on Windows")
    if graphics:
        required(graphics / "include" / "GLES3" / "gl31.h")
        required(graphics / "include" / "EGL" / "egl.h")
    if zlib:
        required(zlib / "include" / "zlib.h")

    clang = args.cc
    swift = args.swift
    sdk = run("xcrun", "--sdk", "macosx", "--show-sdk-path", capture=True).strip() if mac else None
    if need_swift:
        swift_info = json.loads(run(swift, "-print-target-info", capture=True))
        swift_target = swift_info["target"]["triple"]
        swift_platform = {"Linux": "-linux-gnu", "Darwin": "-apple-macos", "Windows": "-windows-msvc"}[os_name]
        if ARCHES.get(swift_target.split("-")[0]) != arch or swift_platform not in swift_target:
            raise ValueError(f"{swift} defaults to {swift_target}; use a native Swift toolchain for {target}")
        runtime_paths = [Path(path) for path in swift_info["paths"]["runtimeLibraryPaths"]]
        if args.swift_runtime:
            runtime_paths.insert(0, args.swift_runtime)
    else:
        swift_target = target
        runtime_paths = []

    # put each target's objects and modules in its own scratch directory
    work = args.work / target
    modules = work / "modules"
    modules.mkdir(parents=True, exist_ok=True)
    args.output.mkdir(parents=True, exist_ok=True)
    rust_target = work / "rust"
    env = dict(os.environ)
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        rust_flags = [flag for flag in env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f") if flag]
    else:
        rust_flags = env.get("RUSTFLAGS", "").split()
    rust_flags += ["--remap-path-prefix", f"{Path.home()}=/build",
                   "--remap-path-prefix", f"{ROOT}=/src/brighton"]
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(rust_flags)
    if need_swift:
        run("cargo", "build", "--locked", "--release", "--target", target,
            "--manifest-path", ROOT / "core/rust/Cargo.toml",
            env=dict(env, CARGO_TARGET_DIR=str(rust_target)))
        rust = required(rust_target / target / "release" / ("brighton_rs.lib" if windows else "libbrighton_rs.a"))
    else:
        rust = None

    include = [ROOT / "core" / name / "include" for name in HEADERS]
    include += [ROOT / "core/net/port", ROOT / "core/net/lwip/src/include",
                ROOT / "core/session", ROOT / "core/display", ROOT / "app/native"]
    include += [sdk / "include" for sdk in (graphics, zlib) if sdk]
    cflags = [f"--target={swift_target}", "-std=gnu99", "-O2", f"-ffile-prefix-map={ROOT}=/src/brighton"]
    if not windows:
        cflags += ["-fPIC"]
    if mac:
        cflags += ["-isysroot", sdk]
    cflags += [f"-I{path}" for path in include]

    def objects(patterns):
        result = []
        for pattern in patterns:
            for src in sorted(ROOT.glob(pattern)):
                obj = work / src.relative_to(ROOT).with_suffix(".obj" if windows else ".o")
                obj.parent.mkdir(parents=True, exist_ok=True)
                run(clang, *cflags, "-c", src, "-o", obj)
                result.append(obj)
        return result

    core = []
    if need_swift:
        core = objects(["core/host/*.c", "core/crypto/*.c", "core/jit/*.c", "core/compression/*.c",
                        "core/net/*.c", "core/net/lwip/src/core/*.c", "core/net/lwip/src/core/ipv4/*.c"])
    desktop = objects(["tools/desktop/main.c", "core/display/brighton_frame.c", "app/native/*.c"])

    imports = [arg for name in HEADERS for arg in ("-I", ROOT / "core" / name / "include")]
    engine = work / ("BrightonEngine.obj" if windows else "BrightonEngine.o")
    swift_flags = ["-target", swift_target, "-swift-version", "5", "-O",
                   "-file-prefix-map", f"{ROOT}=/src/brighton", *imports]
    if mac:
        swift_flags += ["-sdk", sdk]
    if need_swift:
        sources = work / "engine-sources"
        sources.write_text("".join(f"{p.relative_to(ROOT).as_posix()}\n"
                                   for p in sorted(ROOT.glob("engine/**/*.swift"))), encoding="utf-8")
        run(swift, *swift_flags, "-whole-module-optimization", "-parse-as-library", "-module-name",
            "BrightonEngine", "-emit-object", "-emit-module", "-emit-module-path",
            modules / "BrightonEngine.swiftmodule", "-o", engine, f"@{sources}")

    platform_libs = ["-lbcrypt", "-lws2_32"] if windows else (["-lz"] if mac else ["-lcrypto", "-lz"])
    graphics_libs = ["-lEGL", "-lGLESv2"]
    if graphics:
        suffix = ".lib" if windows else ".dylib"
        graphics_libs = [required(graphics / "lib" / f"lib{name}{suffix}") for name in ("EGL", "GLESv2")]
    if windows:
        platform_libs += [required(zlib / "lib" / "z.lib")]

    rust_core = None
    rust_core_shared = None
    if engine_mode == "rust":
        override = args.rust_core or (Path(os.environ["BRIGHTON_CORE_LIB"]).resolve()
                                      if os.environ.get("BRIGHTON_CORE_LIB") else None)
        if override is not None:
            rust_core, rust_core_shared = resolve_rust_core_path(override, windows)
        else:
            rust_core, rust_core_shared = build_rust_core(env, target, work, windows, mac)

    link_flags = []
    if mac:
        # ANGLE install names are fixed in the packaged copy
        link_flags += ["-Xlinker", "-headerpad_max_install_names", "-Xlinker", "-rpath", "-Xlinker", "@loader_path"]
    elif not windows:
        link_flags += ["-Xlinker", "-z", "-Xlinker", "max-page-size=16384"]
    binaries = []
    if not desktop_only:
        binaries.extend(build_rust_tools(env, target, work, args.output, windows))
    backend = args.output / f"brighton-desktop{ext}"
    desktop_flags = ["-Xlinker", "/entry:wmainCRTStartup", "-Xlinker", "/subsystem:console"] if windows else []
    swift_sdk = ["-sdk", sdk] if mac else []
    if engine_mode == "swift":
        run(swift, "-target", swift_target, *swift_sdk, *link_flags, *desktop_flags, *desktop, engine, *core, rust,
            *platform_libs, *graphics_libs, "-o", backend)
    else:
        # link the C host directly against brighton-core with the C compiler
        # driver, without the Swift engine object or the Swift runtime
        rust_system_libs = []
        if windows:
            rust_system_libs = ["-lsynchronization", "-luserenv", "-ladvapi32", "-lole32",
                                "-loleaut32", "-luuid", "-lntdll", "-lshell32"]
        elif mac:
            rust_system_libs = ["-framework", "Security", "-framework", "CoreFoundation",
                                "-liconv", "-lSystem", "-lresolv", "-lpthread", "-lm"]
        else:
            rust_system_libs = ["-lpthread", "-ldl", "-lm"]
        rust_link_libs = platform_libs if windows else []
        rust_sdk = ["-isysroot", sdk] if mac else []
        run(clang, "-target", swift_target, *rust_sdk, *link_flags, *desktop_flags,
            *desktop, str(rust_core), *rust_link_libs, *rust_system_libs, *graphics_libs, "-o", backend)
    binaries.append(backend)

    shared_rust_dir = rust_core_shared.parent if rust_core_shared else None
    if windows:
        shared = [graphics / "bin", zlib / "bin", *runtime_paths]
        if shared_rust_dir:
            shared.append(shared_rust_dir)
        windows_libraries(binaries, shared, args.output)
    elif mac:
        if rust_core_shared:
            staged = Path(shutil.copy2(rust_core_shared, args.output / rust_core_shared.name))
            subprocess.run(["codesign", "--force", "--sign", "-", staged], check=True)
        mac_graphics(graphics, binaries, args.output)
    else:
        search = list(runtime_paths)
        if shared_rust_dir:
            search.append(shared_rust_dir)
        stage_runtime(binaries, search, args.output, patchelf)

    scripts = args.output / "scripts"
    scripts.mkdir(exist_ok=True)
    for name in ("prepare_ios.py", "stage_cydia.py"):
        shutil.copy2(ROOT / "scripts" / name, scripts / name)
    for name in ("prebuilt", "cydia"):
        shutil.copytree(ROOT / "ios-tools" / name, args.output / "ios-tools" / name,
                        dirs_exist_ok=True)

    for binary in binaries:
        check = subprocess.run([binary], cwd=args.output, capture_output=True, text=True)
        if check.returncode != 2 or f"usage: {binary.stem}" not in check.stderr:
            raise ValueError(f"{binary.name} smoke test exited {check.returncode}: {check.stderr.strip()}")


def main(expected_host=None):
    parser = argparse.ArgumentParser(description="Build the Brighton desktop runtime for the native host.")
    parser.add_argument("--output", type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--work", type=lambda p: Path(p).resolve(), default=ROOT / ".build/desktop")
    parser.add_argument("--cc", default=os.environ.get("BRIGHTON_CC", "clang"))
    parser.add_argument("--swift", default=os.environ.get("BRIGHTON_SWIFTC", "swiftc"))
    parser.add_argument("--swift-runtime", type=lambda p: Path(p).resolve(), help="additional Swift runtime library directory")
    parser.add_argument("--graphics", type=lambda p: Path(p).resolve(),
                        help="native ANGLE SDK with include/, lib/ and, on Windows, bin/")
    parser.add_argument("--zlib", type=lambda p: Path(p).resolve(),
                        help="Windows zlib SDK with include/zlib.h and lib/z.lib")
    parser.add_argument("--engine", choices=("swift", "rust"),
                        default=os.environ.get("BRIGHTON_ENGINE", "rust").lower(),
                        help="engine library for brighton-desktop: rust (default) or legacy swift (BRIGHTON_ENGINE)")
    parser.add_argument("--desktop-only", action="store_true",
                        help="build only brighton-desktop, skipping BrightonIOSPrep and BrightonDiskTool")
    parser.add_argument("--rust-core", type=lambda p: Path(p).resolve(),
                        default=os.environ.get("BRIGHTON_CORE_LIB") or None,
                        help="prebuilt brighton-core library instead of building rust/ (BRIGHTON_CORE_LIB)")
    try:
        args = parser.parse_args()
        if expected_host and platform.system() != expected_host:
            raise ValueError(f"this entry point requires {expected_host}; current host is {platform.system()}")
        build(args)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Brighton: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
