mod common;

use std::fs::{self, File};

use brighton_host::file::{self, HostFile, TextError};
use common::TempPath;

#[test]
fn file_open_read_length_and_eof_semantics() {
    let temp = TempPath::new("read.bin");
    let contents: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    temp.create(&contents);

    let file = HostFile::open(temp.path()).expect("open host file");
    assert_eq!(file.len(), 1000);
    assert_eq!(file.size(), 1000);
    assert!(!file.is_empty());

    let mut chunk = [0u8; 32];
    file.read_at(10, &mut chunk).expect("read middle chunk");
    assert_eq!(&chunk[..], &contents[10..42]);

    let mut tail = [0u8; 40];
    file.read_at(960, &mut tail).expect("read exact tail");
    assert_eq!(&tail[..], &contents[960..1000]);

    // Zero-length read is valid at any in-range offset but still validates
    // the signed 64-bit offset/count range like the C layer.
    file.read_at(0, &mut []).expect("empty read at zero");
    file.read_at(1000, &mut []).expect("empty read at end");
    let invalid = file.read_at(1u64 << 63, &mut []).unwrap_err();
    let expected_invalid = if cfg!(windows) { 87 } else { 22 };
    assert_eq!(invalid.code(), expected_invalid);

    // Reading across EOF fails with the platform EOF/IO code.
    let mut past_end = [0u8; 2];
    let eof = file.read_at(999, &mut past_end).unwrap_err();
    let expected_eof = if cfg!(windows) { 38 } else { 5 };
    assert_eq!(eof.code(), expected_eof);

    // Missing files and empty files are handled without panics.
    let missing = TempPath::new("missing.bin");
    assert!(HostFile::open(missing.path()).is_err());

    let empty = TempPath::new("empty.bin");
    empty.create(&[]);
    let empty_file = HostFile::open(empty.path()).expect("open empty file");
    assert_eq!(empty_file.len(), 0);
    assert!(empty_file.is_empty());
    let mut one = [0u8; 1];
    assert!(empty_file.read_at(0, &mut one).is_err());
    empty_file.close();
}

#[test]
fn file_text_helpers_read_utf8_and_reject_invalid_bytes() {
    let temp = TempPath::new("text.txt");
    let text = "h\u{e9}llo, \u{4e16}\u{754c}!\nsecond line\n";
    temp.create(text.as_bytes());

    let file = HostFile::open(temp.path()).expect("open text file");
    assert_eq!(file.read_to_vec().unwrap(), text.as_bytes());
    assert_eq!(file.read_to_string().unwrap(), text);

    let offset = "h\u{e9}llo, ".len() as u64;
    let len = "\u{4e16}\u{754c}!\n".len();
    assert_eq!(file.read_to_string_at(offset, len).unwrap(), "\u{4e16}\u{754c}!\n");

    // Reading beyond EOF surfaces the underlying host error.
    assert!(matches!(
        file.read_to_string_at(0, text.len() + 1),
        Err(TextError::Host(_))
    ));

    let invalid = TempPath::new("invalid-utf8.bin");
    invalid.create(&[0xFF, 0xFE, 0x41]);
    let invalid_file = HostFile::open(invalid.path()).expect("open invalid utf8 file");
    match invalid_file.read_to_string() {
        Err(TextError::InvalidUtf8(error)) => assert_eq!(error.valid_up_to(), 0),
        other => panic!("expected invalid UTF-8, got {other:?}"),
    }
    assert_eq!(invalid_file.read_to_vec().unwrap(), vec![0xFF, 0xFE, 0x41]);
}

#[test]
fn file_replace_swaps_contents_atomically_and_preserves_old_readers() {
    let source = TempPath::new("replace-source.txt");
    let destination = TempPath::new("replace-destination.txt");
    source.create(b"new contents");
    destination.create(b"old contents");

    // Open the old file before replacing it; existing readers must keep seeing
    // the old image until they close.
    let old_reader = HostFile::open(destination.path()).expect("open old destination");
    file::replace(source.path(), destination.path()).expect("replace destination");

    assert_eq!(old_reader.read_to_string().unwrap(), "old contents");
    assert_eq!(
        fs::read(destination.path()).unwrap(),
        b"new contents".to_vec()
    );
    assert!(!source.path().exists(), "source name should be moved away");
    drop(old_reader);

    // Replacing over a nonexistent destination also works.
    let next_source = TempPath::new("replace-next.txt");
    let next_destination = TempPath::new("replace-new-destination.txt");
    next_source.create(b"brand new");
    file::replace(next_source.path(), next_destination.path()).expect("replace missing destination");
    assert_eq!(fs::read(next_destination.path()).unwrap(), b"brand new");

    // Replacing from a missing source reports a host error code.
    let missing = TempPath::new("replace-missing.txt");
    let error = file::replace(missing.path(), next_destination.path()).unwrap_err();
    assert_ne!(error.code(), 0);
    assert_eq!(error.to_io_error().raw_os_error(), Some(error.code() as i32));
}

#[test]
fn file_sparse_marks_existing_file_and_handles_missing_paths() {
    let temp = TempPath::new("sparse.bin");
    temp.create(&vec![0x42u8; 1024]);

    file::sparse(temp.path()).expect("mark file sparse");

    // The file contents remain intact.
    assert_eq!(fs::read(temp.path()).unwrap(), vec![0x42u8; 1024]);

    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let metadata = fs::metadata(temp.path()).unwrap();
        const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
        assert_ne!(metadata.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE, 0);

        let missing = TempPath::new("sparse-missing.bin");
        let error = file::sparse(missing.path()).unwrap_err();
        assert_ne!(error.code(), 0);
    }

    #[cfg(not(windows))]
    {
        let missing = TempPath::new("sparse-missing.bin");
        assert!(file::sparse(missing.path()).is_ok());
    }
}

#[test]
fn file_length_reports_metadata_beyond_4gib() {
    let temp = TempPath::new("large-metadata.bin");
    let file = File::create(temp.path()).unwrap();
    let large_len: u64 = (5u64 << 30) + 123; // 5 GiB + 123, sparse metadata only
    file.set_len(large_len).unwrap();
    drop(file);

    let host_file = HostFile::open(temp.path()).expect("open large sparse file");
    assert_eq!(host_file.len(), large_len);
    assert_eq!(host_file.size(), large_len);
    assert!(!host_file.is_empty());

    // The final byte is readable (sparse zero) and reading past EOF fails
    // cleanly instead of allocating the whole file.
    let mut byte = [0u8; 1];
    host_file
        .read_at(large_len - 1, &mut byte)
        .expect("read final byte");
    assert_eq!(byte[0], 0);
    assert!(host_file.read_at(large_len, &mut byte).is_err());
}
