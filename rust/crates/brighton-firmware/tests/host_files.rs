use std::sync::atomic::{AtomicU64, Ordering};

use brighton_firmware::host_files::{create_host_disk_file, host_file_info, replace_host_file};

fn temp_path(name: &str) -> std::path::PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut path = std::env::temp_dir();
    path.push(format!(
        "brighton-hostfiles-test-{}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        name
    ));
    path
}

#[test]
fn reports_regular_file_and_directory_info() {
    let path = temp_path("info.bin");
    std::fs::write(&path, b"hello").unwrap();
    let info = host_file_info(&path).unwrap();
    assert!(info.is_regular_file);
    assert!(!info.is_symbolic_link);
    assert_eq!(info.size, 5);
    let missing = host_file_info(&temp_path("missing"));
    assert!(missing.is_err());
    let dir_info = host_file_info(&std::env::temp_dir()).unwrap();
    assert!(!dir_info.is_regular_file);
    assert_eq!(dir_info.size, 0);
    std::fs::remove_file(path).ok();
}

#[test]
fn creates_sparse_disk_file_and_replaces() {
    let path = temp_path("disk.img");
    let file = create_host_disk_file(&path).unwrap();
    drop(file);
    assert_eq!(host_file_info(&path).unwrap().size, 0);
    let source = temp_path("new.img");
    std::fs::write(&source, b"new contents").unwrap();
    replace_host_file(&source, &path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new contents");
    assert!(!source.exists());
    std::fs::remove_file(path).ok();
}
