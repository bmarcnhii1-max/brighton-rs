mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{BrightonIOSCall, BrightonIOSSymbols, HookContext};
use common::TestMemory;

const BASE: u32 = 0x2FE0_0000;
const STUB: u32 = 0x2FE2_0086;
const HEADER: u32 = 0x2FE1_0000;
const CACHE: u32 = 0x2FE1_8000;
const OUT: u32 = 0x2FE3_3000;
const SLIDE: u32 = HEADER - 0x4000;
const LAZY_FILE_OFFSET: u32 = 0x1100;

fn link_edit() -> u32 {
    SLIDE + 0x20000 + (LAZY_FILE_OFFSET - 0x1000)
}

struct Fixture {
    memory: TestMemory,
    ctx: HookContext,
    reports: Rc<RefCell<Vec<String>>>,
}

fn make_cpu() -> Fixture {
    let memory = TestMemory::new(BASE, 0x40000);
    memory.write_bytes(STUB - 4, &BrightonIOSSymbols::STUB_ENTRY_SIGNATURE);
    let reports = Rc::new(RefCell::new(Vec::new()));
    let reports_hook = reports.clone();
    let mut ctx = HookContext::with_memory(memory.clone());
    ctx.cpsr.set_thumb_state(true);
    let slide = STUB.wrapping_sub(BrightonIOSSymbols::STUB_ENTRY_ADDRESS);
    let ios_call = BrightonIOSCall::install(&mut ctx);
    BrightonIOSSymbols::install(&mut ctx, slide, ios_call, BASE, move |message| {
        reports_hook.borrow_mut().push(message.to_string())
    });
    memory.write_word32(0xFEED_FACE, HEADER);
    memory.write_word32(12, HEADER + 4);
    memory.write_word32(2, HEADER + 12);
    memory.write_word32(3, HEADER + 16);
    memory.write_word32(56 * 2 + 48, HEADER + 20);
    let mut at = HEADER + 28;
    for (name, address, file_offset) in [
        ("__TEXT", 0x4000u32, 0u32),
        ("__LINKEDIT", 0x20000u32, 0x1000u32),
    ] {
        memory.write_word32(1, at);
        memory.write_word32(56, at + 4);
        let mut name_bytes = name.as_bytes().to_vec();
        name_bytes.resize(16, 0);
        memory.write_bytes(at + 8, &name_bytes);
        memory.write_word32(address, at + 24);
        memory.write_word32(file_offset, at + 32);
        at += 56;
    }
    memory.write_word32(0x8000_0022, at);
    memory.write_word32(48, at + 4);
    memory.write_word32(LAZY_FILE_OFFSET, at + 32);
    memory.write_word32(0x400, at + 36);
    Fixture {
        memory,
        ctx,
        reports,
    }
}

fn stream(fixture: &Fixture, symbol: &str, offset: u32) {
    let mut bytes = vec![0x11, 0x40];
    bytes.extend_from_slice(symbol.as_bytes());
    bytes.extend_from_slice(&[0, 0x72, 0x90, 0x01, 0x90, 0x00]);
    fixture.memory.write_bytes(link_edit() + offset, &bytes);
}

fn enter(fixture: &mut Fixture, offset: u32) -> bool {
    fixture.ctx.registers[0] = CACHE;
    fixture.ctx.registers[1] = offset;
    fixture.ctx.registers[2] = 0x2FE0_9999;
    fixture.ctx.invoke_native(STUB).unwrap()
}

#[test]
fn missing_math_symbols_bind_to_native_functions() {
    let mut fixture = make_cpu();
    for (index, name) in [
        "___sincosf_stret",
        "___sincos_stret",
        "___exp10f",
        "_CVMetalTextureGetTexture",
    ]
    .iter()
    .enumerate()
    {
        let offset = index as u32 * 0x40;
        stream(&fixture, name, offset);
        assert!(!enter(&mut fixture, offset));
        let resolver = BrightonIOSSymbols::RESOLVER_BASE + (index as u32) * 4;
        assert_eq!(fixture.ctx.registers[2], resolver);
        assert!(fixture.ctx.invoke_native(resolver).unwrap());
        let function = BrightonIOSSymbols::FUNCTION_BASE + (index as u32) * 4;
        assert_eq!(fixture.ctx.registers[0], function);
    }

    fixture.ctx.registers[0] = OUT;
    fixture.ctx.registers[1] = 0.5f32.to_bits();
    assert!(fixture
        .ctx
        .invoke_native(BrightonIOSSymbols::FUNCTION_BASE)
        .unwrap());
    let sin_out = f32::from_bits(fixture.memory.read_word32(OUT));
    let cos_out = f32::from_bits(fixture.memory.read_word32(OUT + 4));
    assert!((sin_out - 0.5f32.sin()).abs() < 1e-6);
    assert!((cos_out - 0.5f32.cos()).abs() < 1e-6);

    let angle = 1.25f64.to_bits();
    fixture.ctx.registers[0] = OUT;
    fixture.ctx.registers[1] = angle as u32;
    fixture.ctx.registers[2] = (angle >> 32) as u32;
    assert!(fixture
        .ctx
        .invoke_native(BrightonIOSSymbols::FUNCTION_BASE + 4)
        .unwrap());
    let sine = u64::from(fixture.memory.read_word32(OUT))
        | (u64::from(fixture.memory.read_word32(OUT + 4)) << 32);
    let cosine = u64::from(fixture.memory.read_word32(OUT + 8))
        | (u64::from(fixture.memory.read_word32(OUT + 12)) << 32);
    assert_eq!(f64::from_bits(sine), 1.25f64.sin());
    assert_eq!(f64::from_bits(cosine), 1.25f64.cos());

    fixture.ctx.registers[0] = 2.0f32.to_bits();
    assert!(fixture
        .ctx
        .invoke_native(BrightonIOSSymbols::FUNCTION_BASE + 8)
        .unwrap());
    let exp = f32::from_bits(fixture.ctx.registers[0]);
    assert!((exp - 100.0).abs() < 0.001);

    assert_eq!(fixture.reports.borrow().len(), 4);
    assert!(fixture
        .reports
        .borrow()
        .iter()
        .all(|report| report.contains("is provided by the host")));
}

#[test]
fn other_symbols_and_unreadable_streams_stay_with_dyld() {
    let mut fixture = make_cpu();
    stream(&fixture, "_malloc", 0);
    assert!(!enter(&mut fixture, 0));
    assert_eq!(fixture.ctx.registers[2], 0x2FE0_9999);

    stream(&fixture, "___sincosf_stretch", 0x40);
    assert!(!enter(&mut fixture, 0x40));
    assert_eq!(fixture.ctx.registers[2], 0x2FE0_9999);

    // An offset past the stream and a slot below no image are dyld's to handle.
    assert!(!enter(&mut fixture, 0x400));
    assert_eq!(fixture.ctx.registers[2], 0x2FE0_9999);

    fixture.memory.write_word32(0, HEADER);
    stream(&fixture, "___exp10f", 0x80);
    assert!(!enter(&mut fixture, 0x80));
    assert_eq!(fixture.ctx.registers[2], 0x2FE0_9999);
    assert!(fixture
        .reports
        .borrow()
        .iter()
        .all(|report| report.contains("trace no stream")));
}

#[test]
fn changed_libdyld_code_removes_the_hook() {
    let mut fixture = make_cpu();
    fixture
        .memory
        .write_bytes(STUB - 4, &[0, 0, 0, 0, 0, 0]);
    stream(&fixture, "___exp10f", 0);
    assert!(!enter(&mut fixture, 0));
    assert_eq!(fixture.ctx.registers[2], 0x2FE0_9999);
    assert!(!fixture.ctx.has_native(STUB));
    assert_eq!(fixture.reports.borrow().len(), 1);
}
