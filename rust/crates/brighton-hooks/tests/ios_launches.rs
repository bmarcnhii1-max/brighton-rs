mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{BrightonIOSLaunches, HookContext, Launch};
use common::TestMemory;

#[test]
fn install_reads_process_name_ids_and_path() {
    let memory = TestMemory::zero(0x6000);
    let process = 0x1000u32;
    let args = 0x2000u32;
    let path = 0x3000u32;
    memory.write_bytes(process + 0x20, b"launchd\0");
    memory.write_word32(42, process + 8);
    memory.write_word32(1, process + 20);
    memory.write_bytes(path, b"/usr/bin/sample\0");
    memory.write_word32(path, args + 4);
    let mut ctx = HookContext::with_memory(memory.clone());
    ctx.registers[0] = process;
    ctx.registers[1] = args;
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reports_hook = reports.clone();
    let launch = Launch {
        address: 0x500,
        kind: "posix_spawn".to_string(),
        path_offset: 4,
    };
    BrightonIOSLaunches::install(&mut ctx, &[launch], move |kind, line| {
        reports_hook
            .borrow_mut()
            .push((kind.to_string(), line.to_string()))
    });
    assert!(!ctx.invoke_native(0x500).unwrap());
    assert_eq!(
        *reports.borrow(),
        vec![(
            "posix_spawn".to_string(),
            "launchd[42/1] /usr/bin/sample".to_string()
        )]
    );
}

#[test]
fn path_crosses_pages_and_stops_at_limit_or_fault() {
    let memory = TestMemory::zero(0x8000);
    let mut ctx = HookContext::with_memory(memory.clone());
    assert_eq!(BrightonIOSLaunches::path(&mut ctx, 0), None);
    assert_eq!(BrightonIOSLaunches::path(&mut ctx, 0x7FFF0), None);

    // Crosses from page 0x4ff0 into 0x5000 before the terminator.
    memory.write_bytes(0x4FF0, b"abcdefghijklmnop");
    memory.write_bytes(0x5000, b"qrst\0tail");
    assert_eq!(
        BrightonIOSLaunches::path(&mut ctx, 0x4FF0),
        Some("abcdefghijklmnopqrst".to_string())
    );

    // Up to 256 bytes when no NUL appears.
    memory.write_bytes(0x7000, &[b'a'; 300]);
    assert_eq!(
        BrightonIOSLaunches::path(&mut ctx, 0x7000),
        Some("a".repeat(256))
    );

    // A fault after some bytes returns what was read; fault at first page is none.
    memory.write_bytes(0x7FF0, b"abc");
    assert_eq!(
        BrightonIOSLaunches::path(&mut ctx, 0x7FF0),
        Some("abc".to_string())
    );
}
