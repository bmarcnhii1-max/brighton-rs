use std::path::Path;

use brighton_session::BrightonDiskCommands;

#[test]
fn crash_log_names_newest_first_whatever_the_process_name() {
    let names = [
        "HornGame_2026-10-07-184310_iPod.plist".to_owned(),
        "LowMemory-2026-10-07-184900.plist".to_owned(),
        "Geometry_2026-10-06-120000_iPod.plist".to_owned(),
        "notes.txt".to_owned(),
        "HornGame_2026-10-07-184120_iPod.plist".to_owned(),
        ".synced".to_owned(),
    ];
    assert_eq!(
        BrightonDiskCommands::newest_first(&names),
        vec![
            "LowMemory-2026-10-07-184900.plist".to_owned(),
            "HornGame_2026-10-07-184310_iPod.plist".to_owned(),
            "HornGame_2026-10-07-184120_iPod.plist".to_owned(),
            "Geometry_2026-10-06-120000_iPod.plist".to_owned(),
            "notes.txt".to_owned(),
            ".synced".to_owned(),
        ]
    );
    assert!(BrightonDiskCommands::newest_first(&[]).is_empty());
    assert_eq!(
        BrightonDiskCommands::newest_first(&["b-2026-10-07-184310".to_owned(), "a-2026-10-07-184310".to_owned()]),
        vec!["b-2026-10-07-184310".to_owned(), "a-2026-10-07-184310".to_owned()]
    );
}

#[test]
fn apply_rejects_malformed_jobs_before_opening_the_disk() {
    let disk = Path::new("no-such-disk.hfs");
    let cases: Vec<(&[u8], &str)> = vec![
        (b"{}", "the disk job is not a list of at most 64 operations"),
        (b"[]", "the disk job is not a list of at most 64 operations"),
        (
            b"{\"operations\":null}",
            "the disk job is not a list of at most 64 operations",
        ),
        (
            b"{\"operations\":{}}",
            "the disk job is not a list of at most 64 operations",
        ),
        (
            b"{\"operations\":[null]}",
            "the disk job is not a list of at most 64 operations",
        ),
        (
            b"{\"operations\":[{\"operation\":\"delete_everything\"}]}",
            "unknown disk operation",
        ),
        (
            b"{\"operations\":[{\"operation\":\"install_ipa\",\"path\":\"relative.ipa\"}]}",
            "operation path must be absolute",
        ),
        (
            b"{\"operations\":[{\"operation\":\"put\",\"kind\":\"elsewhere\",\"path\":\"/tmp/x\"}]}",
            "unknown file kind",
        ),
        (
            b"{\"operations\":[{\"operation\":\"set_option\",\"option\":\"unknown\",\"enabled\":true}]}",
            "unknown disk option",
        ),
        (
            b"{\"operations\":[{\"operation\":\"set_status_name\"}]}",
            "operation field name is missing",
        ),
        (
            b"{\"operations\":[{\"operation\":\"remove_app\"}]}",
            "operation field folder is missing",
        ),
        (b"{not json}", "not valid json"),
    ];
    for (job, expected) in cases {
        let error = BrightonDiskCommands::apply(disk, job)
            .expect_err(&format!("job {}", String::from_utf8_lossy(job)));
        assert!(
            error.to_string().contains(expected),
            "{job:?}: got {error}"
        );
    }
}

#[test]
fn apply_rejects_more_than_64_operations() {
    let operations: Vec<&str> = (0..65)
        .map(|_| "{\"operation\":\"remove_app\",\"folder\":\"x\"}")
        .collect();
    let job = format!("{{\"operations\":[{}]}}", operations.join(","));
    let error = BrightonDiskCommands::apply(Path::new("no-such-disk.hfs"), job.as_bytes())
        .expect_err("too many operations");
    assert!(error.to_string().contains("at most 64 operations"));
}

#[test]
fn apply_accepts_schema_and_requires_a_real_disk_afterwards() {
    let job = br#"{"operations":[{"operation":"set_status_name","name":"hello"}]}"#;
    let error = BrightonDiskCommands::apply(Path::new("no-such-disk.hfs"), job)
        .expect_err("missing disk");
    // The schema passed; failure is the missing disk, not a job-schema error.
    assert!(!error.to_string().contains("unknown disk operation"));
}
