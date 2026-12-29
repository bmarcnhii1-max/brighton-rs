mod common;

use std::fs::{self, OpenOptions};

use brighton_host::disk::{self, DiskError, HostDisk, MAXIMUM_DISK_SIZE, SECTOR_SIZE};
use common::TempPath;

const SMALL_DISK: usize = 4096;

#[test]
fn disk_private_mapping_reads_but_does_not_modify_file() {
    let temp = TempPath::new("private-disk.img");
    let original = vec![0x5Au8; SMALL_DISK];
    temp.create(&original);

    let mut disk = HostDisk::open(temp.path(), false).expect("open private disk");
    assert_eq!(disk.size(), SMALL_DISK);
    assert_eq!(disk.len(), SMALL_DISK);
    assert!(!disk.is_empty());
    assert!(!disk.persistent());
    assert_eq!(disk.as_slice(), original.as_slice());

    disk.as_mut_slice()[..16].fill(0xEE);
    disk.as_mut_slice()[SMALL_DISK - 1] = 0x01;
    assert_eq!(disk.as_slice()[0], 0xEE);
    assert_eq!(disk.as_slice()[SMALL_DISK - 1], 0x01);

    // Flushing a private mapping is a successful no-op.
    disk.flush().expect("flush private disk");

    drop(disk);
    assert_eq!(fs::read(temp.path()).unwrap(), original);
}

#[test]
fn disk_persistent_mapping_writes_and_flushes_to_file() {
    let temp = TempPath::new("persistent-disk.img");
    temp.create(&vec![0u8; SMALL_DISK]);

    let mut expected = vec![0u8; SMALL_DISK];
    for (index, byte) in expected.iter_mut().enumerate() {
        *byte = (index % 251) as u8;
    }

    let mut disk = HostDisk::open(temp.path(), true).expect("open persistent disk");
    assert!(disk.persistent());
    assert_eq!(disk.size(), SMALL_DISK);
    disk.as_mut_slice().copy_from_slice(&expected);
    disk.flush().expect("flush persistent disk");

    // The shared mapping is visible in the backing file before close as well.
    assert_eq!(fs::read(temp.path()).unwrap(), expected);

    drop(disk);
    assert_eq!(fs::read(temp.path()).unwrap(), expected);
}

#[test]
fn disk_open_rejects_bad_sizes_and_directories() {
    assert_eq!(disk::maximum_size(), MAXIMUM_DISK_SIZE);
    assert_eq!(MAXIMUM_DISK_SIZE, 16 << 30);
    assert_eq!(SECTOR_SIZE, 512);

    let temp = TempPath::new("invalid-disk.img");

    temp.create(&[]);
    assert_eq!(
        HostDisk::open(temp.path(), false).unwrap_err(),
        DiskError::Invalid
    );

    temp.create(&vec![0u8; 511]);
    assert_eq!(
        HostDisk::open(temp.path(), false).unwrap_err(),
        DiskError::Invalid
    );

    temp.create(&vec![0u8; 513]);
    assert_eq!(
        HostDisk::open(temp.path(), false).unwrap_err(),
        DiskError::Invalid
    );

    // A sector-aligned regular file is accepted.
    temp.create(&vec![0u8; 512]);
    let disk = HostDisk::open(temp.path(), false).expect("valid 512-byte disk");
    assert_eq!(disk.size(), 512);
    drop(disk);

    // Directories are rejected. Unix opens the directory and then rejects its
    // mode with INVALID; Windows cannot open a directory read-only without
    // FILE_FLAG_BACKUP_SEMANTICS, so CreateFileW fails with an I/O error just
    // like the C layer.
    let dir = TempPath::new("disk-directory");
    fs::create_dir_all(dir.path()).unwrap();
    let dir_error = HostDisk::open(dir.path(), false).expect_err("directory must be rejected");
    #[cfg(unix)]
    assert_eq!(dir_error, DiskError::Invalid);
    #[cfg(windows)]
    assert!(matches!(dir_error, DiskError::Io(_)), "{dir_error:?}");
    fs::remove_dir_all(dir.path()).unwrap();
}

#[test]
fn disk_rejects_oversized_file_metadata_without_mapping() {
    let temp = TempPath::new("oversized-disk.img");
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(temp.path())
        .unwrap();
    // Sparse metadata-only extension; opening the disk must reject this before
    // trying to map 16 GiB.
    file.set_len(MAXIMUM_DISK_SIZE + SECTOR_SIZE).unwrap();
    drop(file);

    let error = HostDisk::open(temp.path(), false).expect_err("oversized disk must fail");
    assert_eq!(error, DiskError::Invalid);
    assert_eq!(error.status(), disk::DISK_INVALID);
    assert_eq!(error.code(), 0);
    assert!(error.host_error().is_none());
    assert_eq!(
        std::io::Error::from(error).kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[cfg(windows)]
#[test]
fn windows_persistent_disk_open_is_exclusive() {
    let temp = TempPath::new("exclusive-disk.img");
    temp.create(&vec![0u8; SMALL_DISK]);

    let first = HostDisk::open(temp.path(), true).expect("first persistent open");
    // The persistent handle requests write access and does not share write.
    let second = HostDisk::open(temp.path(), true);
    assert!(matches!(second, Err(DiskError::Io(_))), "{second:?}");

    // A private (read-only backing) mapping only needs shared read access.
    let private = HostDisk::open(temp.path(), false).expect("private open alongside persistent");
    assert_eq!(private.size(), SMALL_DISK);

    drop(private);
    drop(first);

    // Once closed, persistent open succeeds again.
    let reopened = HostDisk::open(temp.path(), true).expect("reopen after close");
    assert!(reopened.persistent());
}

#[cfg(unix)]
#[test]
fn unix_disk_open_refuses_symlink() {
    let target = TempPath::new("symlink-target.img");
    target.create(&vec![0u8; SMALL_DISK]);
    let link = TempPath::new("symlink-disk.img");
    std::os::unix::fs::symlink(target.path(), link.path()).unwrap();

    assert!(matches!(
        HostDisk::open(link.path(), false),
        Err(DiskError::Io(_))
    ));
}
