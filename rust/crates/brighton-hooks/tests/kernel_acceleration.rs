mod common;

use brighton_hooks::{Cpsr, HookContext, KernelAcceleration, SnippetRegistry};
use common::TestMemory;

struct Registry {
    snippets: Vec<(u32, bool, u32, Box<dyn FnMut(&mut HookContext) -> bool>)>,
}

impl SnippetRegistry for Registry {
    fn register_snippet(
        &mut self,
        at: u32,
        thumb: bool,
        exit: u32,
        snippet: Box<dyn FnMut(&mut HookContext) -> bool>,
    ) {
        self.snippets.push((at, thumb, exit, snippet));
    }
}

fn setup(expected_ok: bool) -> (HookContext, Registry) {
    let base = 0x8000_0000u32;
    let memory = TestMemory::new(base, 0x100000);
    for (index, word) in KernelAcceleration::EXPECTED.iter().enumerate() {
        memory.write_word32(
            if expected_ok { *word } else { word ^ 1 },
            0x8008_9608 + (index * 4) as u32,
        );
    }
    let timer = base + 0x1000;
    memory.write_word32(0x9ABC_DEF0, timer);
    memory.write_word32(0x1234_5678, timer + 4);
    let mut ctx = HookContext::with_memory(memory);
    ctx.registers[12] = timer;
    ctx.cpsr = Cpsr::from_raw(0);
    let mut registry = Registry {
        snippets: Vec::new(),
    };
    KernelAcceleration::install(&mut registry);
    (ctx, registry)
}

#[test]
fn registers_timebase_read_loops_and_runs_matching_snippet() {
    let (mut ctx, mut registry) = setup(true);
    assert_eq!(registry.snippets.len(), 2);
    assert_eq!(registry.snippets[0].0, 0x8008_9608);
    assert!(!registry.snippets[0].1);
    assert_eq!(registry.snippets[0].2, 0x8008_9608 + 20);
    assert_eq!(registry.snippets[1].0, 0xC006_8260);
    assert_eq!(registry.snippets[1].2, 0xC006_8260 + 20);

    assert!(registry.snippets[0].3(&mut ctx));
    assert_eq!(ctx.registers[0], 0x9ABC_DEF0);
    assert_eq!(ctx.registers[1], 0x1234_5678);
    assert_eq!(ctx.registers[2], 0x1234_5678);
    assert_eq!(ctx.cpsr.raw(), 0x6000_0000);

    // The iPad loop lives outside this test's RAM mapping: unreadable code is
    // left to the kernel.
    assert!(!registry.snippets[1].3(&mut ctx));
}

#[test]
fn mismatch_leaves_kernel_code_in_place() {
    let (mut ctx, mut registry) = setup(false);
    assert!(!registry.snippets[0].3(&mut ctx));
    assert_eq!(ctx.registers[0], 0);
    assert_eq!(ctx.cpsr.raw(), 0);
}

#[test]
fn read_timebase_requires_stable_high_word() {
    let base = 0x8000_0000u32;
    let memory = TestMemory::new(base, 0x4000);
    let timer = base + 0x100;
    memory.write_word32(7, timer);
    memory.write_word32(9, timer + 4);
    let mut ctx = HookContext::with_memory(memory);
    ctx.registers[12] = timer;
    // High word reads agree in this linear memory.
    assert!(KernelAcceleration::read_timebase(&mut ctx));
    assert_eq!((ctx.registers[0], ctx.registers[1], ctx.registers[2]), (7, 9, 9));
    ctx.registers[12] = 0;
    assert!(!KernelAcceleration::read_timebase(&mut ctx));
}
