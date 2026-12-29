//! Builds the existing native host GL bridge (`app/native/*.c`) into a small
//! static library and links the ANGLE/zlib SDKs for the Rust host example.
//!
//! The graphics SDK defaults to `D:\dev\sdks\angle-windows-x64` and the zlib
//! SDK to `D:\dev\sdks\zlib-windows-x64` on Windows; override them with
//! `BRIGHTON_GRAPHICS` / `BRIGHTON_ZLIB` (or `--config` env vars).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(command: &mut Command, what: &str) {
    let display = format!("{:?}", command);
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("failed to start {what} ({display}): {error}"));
    if !status.success() {
        panic!("{what} failed with {status} ({display})");
    }
}

fn env_path(name: &str, default: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("brighton-host-gl lives at rust/crates/brighton-host-gl")
        .to_path_buf();
    let native_dir = root.join("app").join("native");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj_dir = out_dir.join("brighton-host-gl-native");
    fs::create_dir_all(&obj_dir).unwrap();

    let target = env::var("TARGET").unwrap_or_default();
    let is_windows = target.contains("windows");
    let clang = env::var("BRIGHTON_CC").unwrap_or_else(|_| "clang".to_owned());

    let graphics = env_path("BRIGHTON_GRAPHICS", r"D:\dev\sdks\angle-windows-x64");
    let zlib = env_path("BRIGHTON_ZLIB", r"D:\dev\sdks\zlib-windows-x64");

    let mut include_flags = vec![
        format!("-I{}", native_dir.display()),
        format!("-I{}", root.join("core").join("host").join("include").display()),
        format!("-I{}", root.join("core").join("jit").join("include").display()),
        format!("-I{}", root.join("core").join("crypto").join("include").display()),
        format!("-I{}", root.join("core").join("compression").join("include").display()),
        format!("-I{}", root.join("core").join("net").join("include").display()),
        format!("-I{}", root.join("core").join("rust").join("include").display()),
        format!("-I{}", root.join("core").join("net").join("port").display()),
        format!("-I{}", root.join("core").join("net").join("lwip").join("src").join("include").display()),
        format!("-I{}", root.join("core").join("session").display()),
        format!("-I{}", root.join("core").join("display").display()),
    ];
    include_flags.push(format!("-I{}", graphics.join("include").display()));
    include_flags.push(format!("-I{}", zlib.join("include").display()));

    let mut sources: Vec<PathBuf> = fs::read_dir(&native_dir)
        .expect("app/native exists")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("c"))
        .collect();
    sources.sort();
    assert!(!sources.is_empty(), "app/native sources not found");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", native_dir.display());
    println!("cargo:rerun-if-env-changed=BRIGHTON_GRAPHICS");
    println!("cargo:rerun-if-env-changed=BRIGHTON_ZLIB");
    println!("cargo:rerun-if-env-changed=BRIGHTON_CC");

    let mut objects = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let name = format!("{index:02}_{}.obj", source.file_stem().unwrap().to_string_lossy());
        let object = obj_dir.join(name);
        let mut command = Command::new(&clang);
        if !target.is_empty() && (is_windows || target.contains("linux") || target.contains("darwin")) {
            command.arg(format!("--target={target}"));
        }
        command
            .args(["-std=gnu99", "-O2"])
            .args(&include_flags)
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(&object);
        run(&mut command, "clang");
        objects.push(object);
    }

    let _archive = if is_windows {
        let path = obj_dir.join("brighton_host_gl_native.lib");
        let mut command = Command::new("llvm-lib");
        command.arg(format!("/out:{}", path.display()));
        for object in &objects {
            command.arg(object);
        }
        run(&mut command, "llvm-lib");
        path
    } else {
        let path = obj_dir.join("libbrighton_host_gl_native.a");
        let mut command = Command::new("llvm-ar");
        command.arg("rcs").arg(&path);
        for object in &objects {
            command.arg(object);
        }
        run(&mut command, "llvm-ar");
        path
    };

    println!("cargo:rustc-link-search=native={}", obj_dir.display());
    println!("cargo:rustc-link-lib=static=brighton_host_gl_native");
    println!("cargo:rustc-link-search=native={}", graphics.join("lib").display());
    println!("cargo:rustc-link-lib=libEGL");
    println!("cargo:rustc-link-lib=libGLESv2");
    println!("cargo:rustc-link-search=native={}", zlib.join("lib").display());
    if is_windows {
        println!("cargo:rustc-link-lib=z");
    } else {
        println!("cargo:rustc-link-lib=z");
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=pthread");
    }
}
