//! Builds the existing C lwIP network stack (`core/net`) into a small static
//! library linked into `brighton-session`.
//!
//! The Rust session keeps the network boundary as the `NetworkBackend` trait.
//! The real backend wraps `brighton_net_*` from `core/net/include/brighton_net.h`
//! instead of reimplementing lwIP, SLIP framing and host socket polling here.
//! The C code needs no external third-party dependencies, only libc and on
//! Windows Winsock (`ws2_32`) and BCrypt (`bcrypt`) for random initial sequence
//! numbers.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn collect(pattern_dir: &Path, extension: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(pattern_dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some(extension))
        .collect();
    paths.sort();
    out.extend(paths);
}

/// Archive tool: `BRIGHTON_AR` if set, else `llvm-ar` when on PATH, else `ar`.
fn ar_program() -> String {
    if let Some(ar) = env::var_os("BRIGHTON_AR") {
        return ar.to_string_lossy().into_owned();
    }
    let path_var = env::var_os("PATH").unwrap_or_default();
    let exe = if cfg!(windows) { ".exe" } else { "" };
    for dir in env::split_paths(&path_var) {
        if dir.join(format!("llvm-ar{exe}")).is_file() {
            return "llvm-ar".to_owned();
        }
    }
    "ar".to_owned()
}

fn run(command: &mut Command, what: &str) {
    let display = format!("{:?}", command);
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("failed to start {what} ({display}): {error}"));
    if !status.success() {
        panic!("{what} failed with {status} ({display})");
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("brighton-session lives at rust/crates/brighton-session")
        .to_path_buf();
    let net_dir = root.join("core").join("net");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj_dir = out_dir.join("brighton-net");
    fs::create_dir_all(&obj_dir).unwrap();

    let target = env::var("TARGET").unwrap_or_default();
    let is_windows = target.contains("windows");
    let clang = env::var("BRIGHTON_CC").unwrap_or_else(|_| "clang".to_owned());

    let mut sources = Vec::new();
    collect(&net_dir, "c", &mut sources);
    collect(&net_dir.join("lwip/src/core"), "c", &mut sources);
    collect(&net_dir.join("lwip/src/core/ipv4"), "c", &mut sources);
    assert!(!sources.is_empty(), "core/net sources not found");

    let mut include_flags = vec![
        format!("-I{}", net_dir.display()),
        format!("-I{}", net_dir.join("include").display()),
        format!("-I{}", net_dir.join("port").display()),
        format!("-I{}", net_dir.join("lwip/src/include").display()),
    ];
    // The port header is also addressable as "port/..." from some includes.
    include_flags.push(format!("-I{}", net_dir.join("lwip/src").display()));

    println!("cargo:rerun-if-changed={}", net_dir.display());
    println!("cargo:rerun-if-changed=build.rs");

    let mut objects = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let relative = source.strip_prefix(&root).unwrap_or(source);
        let name = format!("{index:03}_{}.obj", relative.file_stem().unwrap().to_string_lossy());
        let object = obj_dir.join(name);
        let mut command = Command::new(&clang);
        if !target.is_empty() && (is_windows || target.contains("linux") || target.contains("darwin")) {
            command.arg(format!("--target={target}"));
        }
        command.args(["-std=gnu99", "-O2", "-fms-extensions"])
            .args(&include_flags)
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(&object);
        run(&mut command, "clang");
        objects.push(object);
    }

    let archive = if is_windows {
        let path = obj_dir.join("brighton_net.lib");
        let mut command = Command::new("llvm-lib");
        command.arg(format!("/out:{}", path.display()));
        for object in &objects {
            command.arg(object);
        }
        run(&mut command, "llvm-lib");
        path
    } else {
        let path = obj_dir.join("libbrighton_net.a");
        let ar = ar_program();
        let mut command = Command::new(&ar);
        command.arg("rcs").arg(&path);
        for object in &objects {
            command.arg(object);
        }
        run(&mut command, &ar);
        path
    };

    let link_dir = archive.parent().unwrap();
    println!("cargo:rustc-link-search=native={}", link_dir.display());
    println!("cargo:rustc-link-lib=static=brighton_net");
    if is_windows {
        println!("cargo:rustc-link-lib=ws2_32");
        println!("cargo:rustc-link-lib=bcrypt");
    } else if target.contains("linux") && !target.contains("android") {
        // android keeps pthread inside libc, and newer NDK sysroots ship no libpthread stub
        println!("cargo:rustc-link-lib=pthread");
    }
}
