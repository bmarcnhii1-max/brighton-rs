//! Executes real ARM and Thumb guest code through the x86-64 backend.
#![cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux")))]

use std::cell::RefCell;
use std::rc::Rc;

use std::cell::Cell;

use brighton_cpu::armv7::{Access as CpuAccess, Cpu};
use brighton_cpu_dbt::dbt_engine::RunResult;
use brighton_memory::{
    FlatPhysicalMemory, MMIODevice, MMIORegion, SharedSegmentedMemoryBus,
};
use brighton_session::dbt_session::{CodeWatchBus, DbtSession, DbtShared};

const RAM_BASE: u32 = 0x4000_0000;
const RAM_LENGTH: usize = 2 << 20;
const PAGE_TABLE: u32 = RAM_BASE + 0x4000;
const CODE: u32 = RAM_BASE + 0x1000;

fn setup() -> (Cpu, Rc<RefCell<DbtShared>>, SharedSegmentedMemoryBus) {
    let ram = FlatPhysicalMemory::try_new(RAM_LENGTH, RAM_BASE).unwrap();
    let bus = SharedSegmentedMemoryBus::new(vec![Box::new(ram)]);
    let region = bus.fast_path_region_shared(RAM_BASE).unwrap();
    let shared = Rc::new(RefCell::new(DbtShared::new(
        RAM_BASE,
        RAM_LENGTH as u32,
        region.pointer as u64,
    )));
    let mut cpu = Cpu::new(Box::new(CodeWatchBus::new(bus.clone(), shared.clone())));
    // identity-map the 1 MiB section holding the test code through a section
    // descriptor, and put the CPU in supervisor mode with the MMU on
    let entry = (RAM_BASE & 0xFFF0_0000) | 0b10;
    bus.write_word32_shared(entry, PAGE_TABLE + (RAM_BASE >> 20) * 4).unwrap();
    cpu.cp15.sctlr = 1;
    cpu.cp15.ttbr0 = PAGE_TABLE;
    cpu.cp15.ttbr1 = 0;
    cpu.cp15.ttbcr = 0;
    cpu.cp15.dacr = 0xFFFF_FFFF;
    cpu.cp15.context_id = 0;
    cpu.cpsr.raw_value = 0x13;
    cpu.registers.reset();
    (cpu, shared, bus)
}

fn write_word(bus: &SharedSegmentedMemoryBus, address: u32, value: u32) {
    bus.write_word32_shared(value, address).unwrap();
}

#[test]
fn arm_block_executes_natively_and_caches() {
    let (cpu, shared, bus) = setup();
    write_word(&bus, CODE, 0xE3A0_0001); // mov r0, #1
    write_word(&bus, CODE + 4, 0xE080_0000); // add r0, r0, r0
    write_word(&bus, CODE + 8, 0xEAFF_FFFE); // b .
    let cpu = Rc::new(RefCell::new(cpu));
    cpu.borrow_mut().registers.set_pc(CODE);
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    assert!(dbt.jit_available());

    for _ in 0..8 {
        let result = dbt.run(200);
        assert_eq!(result, RunResult::Ran);
        if cpu.borrow().retired_instruction_count >= 100 {
            break;
        }
    }
    let cpu = cpu.borrow();
    assert_eq!(cpu.registers[0], 2, "native ARM block ran");
    assert!(cpu.retired_instruction_count >= 100, "retired {}", cpu.retired_instruction_count);
    let stats = dbt.statistics();
    assert!(stats.blocks_translated >= 1);
    assert!(stats.rust_blocks_translated >= 1);
    assert_eq!(stats.rust_blocks_translated, stats.blocks_translated);
    assert!(stats.ios_instructions_translated >= 2);
}

#[test]
fn arm_loop_terminates_with_flags() {
    let (cpu, shared, bus) = setup();
    // mov r1, #5; loop: subs r1, r1, #1; bne loop; b .
    write_word(&bus, CODE, 0xE3A0_1005);
    write_word(&bus, CODE + 4, 0xE251_1001);
    write_word(&bus, CODE + 8, 0x1AFF_FFFD);
    write_word(&bus, CODE + 12, 0xEAFF_FFFE);
    let cpu = Rc::new(RefCell::new(cpu));
    cpu.borrow_mut().registers.set_pc(CODE);
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    for _ in 0..8 {
        let result = dbt.run(200);
        assert_eq!(result, RunResult::Ran);
        if cpu.borrow().registers[0] == 0 && cpu.borrow().registers[1] == 0 {
            // wait until loop ends and reaches the b . self-loop
            let cpu = cpu.borrow();
            let pc = cpu.registers[15];
            if pc == CODE + 12 {
                break;
            }
        }
    }
    let cpu = cpu.borrow();
    assert_eq!(cpu.registers[1], 0, "loop decremented r1 to zero");
    assert_eq!(cpu.registers[15], CODE + 12, "took the fallthrough branch out of the loop");
}

#[test]
fn thumb_block_executes_natively() {
    let (cpu, shared, bus) = setup();
    // movs r0, #5 (2005); adds r0, r0, r0 (0040); b . (e7fe)
    bus.write_word16_shared(0x2005, CODE + 0x100).unwrap();
    bus.write_word16_shared(0x0040, CODE + 0x102).unwrap();
    bus.write_word16_shared(0xE7FE, CODE + 0x104).unwrap();
    let cpu = Rc::new(RefCell::new(cpu));
    {
        let mut cpu = cpu.borrow_mut();
        cpu.cpsr.set_thumb_state(true);
        cpu.registers.set_pc(CODE + 0x100);
    }
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    for _ in 0..8 {
        let result = dbt.run(200);
        assert_eq!(result, RunResult::Ran);
        if cpu.borrow().retired_instruction_count >= 100 {
            break;
        }
    }
    let cpu = cpu.borrow();
    assert_eq!(cpu.registers[0], 10, "native Thumb block ran");
    assert!(cpu.retired_instruction_count >= 100);
    assert!(dbt.statistics().blocks_translated >= 1);
}

#[test]
fn tlb_maintenance_outside_the_engine_invalidates_translated_entries() {
    let (cpu, shared, bus) = setup();
    // Map virtual 0x50000000 to the first 1 MiB physical section, where the
    // test data starts; another physical section holds the replacement page.
    let alias = 0x5000_0000u32;
    let descriptor = PAGE_TABLE + (alias >> 20) * 4;
    write_word(&bus, descriptor, 0x4000_0002);
    write_word(&bus, RAM_BASE + 0x20000, 0x1111_1111);
    write_word(&bus, RAM_BASE + 0x100000 + 0x20000, 0x2222_2222);
    write_word(&bus, CODE, 0xE591_0000); // ldr r0, [r1]
    write_word(&bus, CODE + 4, 0xEAFF_FFFE); // b .
    let cpu = Rc::new(RefCell::new(cpu));
    {
        let mut cpu = cpu.borrow_mut();
        cpu.registers[1] = alias + 0x20000;
        cpu.registers.set_pc(CODE);
    }
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    assert_eq!(dbt.run(8), RunResult::Ran);
    assert_eq!(cpu.borrow().registers[0], 0x1111_1111);

    // Remap the alias and invalidate on the real CPU while the DBT engine is
    // paused, as cpu.run_for() does for a fallback chunk.
    write_word(&bus, descriptor, 0x4010_0002);
    cpu.borrow_mut().flush_tlb();
    {
        let mut cpu = cpu.borrow_mut();
        cpu.registers[0] = 0;
        cpu.registers.set_pc(CODE);
    }
    assert_eq!(dbt.run(8), RunResult::Ran);
    assert_eq!(cpu.borrow().registers[0], 0x2222_2222);
}

#[test]
fn unsupported_instruction_falls_back_to_interpreter_and_continues() {
    let (cpu, shared, bus) = setup();
    write_word(&bus, CODE, 0xE3A0_1004); // mov r1, #4
    write_word(&bus, CODE + 4, 0xEE10_0F10); // mrc p15, 0, r0, c0, c0, 0 (fallback)
    write_word(&bus, CODE + 8, 0xE081_2001); // add r2, r1, r1
    write_word(&bus, CODE + 12, 0xEAFF_FFFE); // b .
    let cpu = Rc::new(RefCell::new(cpu));
    cpu.borrow_mut().registers.set_pc(CODE);
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    for _ in 0..8 {
        let result = dbt.run(100);
        assert_eq!(result, RunResult::Ran);
        if cpu.borrow().retired_instruction_count >= 50 {
            break;
        }
    }
    let cpu = cpu.borrow();
    assert_eq!(cpu.registers[1], 4);
    assert_eq!(cpu.registers[2], 8, "block continued after the interpreter fallback");
    let stats = dbt.statistics();
    assert!(stats.interpreted_in_place > 0, "the in-place interpreter ran the MRC");
    assert!(stats.blocks_translated >= 1);
}

#[test]
fn stop_address_refresh_invalidates_blocks_and_stops_at_added_address() {
    let (cpu, shared, bus) = setup();
    write_word(&bus, CODE, 0xE3A0_0001); // mov r0, #1
    write_word(&bus, CODE + 4, 0xE080_0000); // add r0, r0, r0
    write_word(&bus, CODE + 8, 0xEAFF_FFFE); // b .
    let cpu = Rc::new(RefCell::new(cpu));
    cpu.borrow_mut().registers.set_pc(CODE);
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");

    for _ in 0..8 {
        assert_eq!(dbt.run(200), RunResult::Ran);
        if cpu.borrow().registers[0] == 2 {
            break;
        }
    }
    assert_eq!(cpu.borrow().registers[0], 2);

    // Add a stop in the middle of the already translated block through the
    // explicit refresh used by the session. The page must be retranslated so
    // execution stops before the add.
    cpu.borrow_mut().breakpoints.insert(CODE + 4);
    dbt.refresh_stop_addresses();
    {
        let mut cpu = cpu.borrow_mut();
        cpu.registers[0] = 0;
        cpu.registers.set_pc(CODE);
    }
    assert_eq!(dbt.run(8), RunResult::Ran);
    {
        let cpu = cpu.borrow();
        assert_eq!(cpu.registers[0], 1);
        assert_eq!(cpu.registers[15], CODE + 4);
    }

    // Removing the stop through another refresh lets the block continue.
    cpu.borrow_mut().breakpoints.remove(&(CODE + 4));
    dbt.refresh_stop_addresses();
    assert_eq!(dbt.run(8), RunResult::Ran);
    assert_eq!(cpu.borrow().registers[0], 2);
}

#[test]
fn interpreter_tlb_page_invalidation_defers_and_syncs_cpu_tlb() {
    let (cpu, shared, bus) = setup();
    let alias = 0x5000_0000u32;
    let descriptor = PAGE_TABLE + (alias >> 20) * 4;
    write_word(&bus, descriptor, 0x4000_0002);
    // mcr p15, 0, r0, c8, c7, 1 (TLBIMVA); b .
    write_word(&bus, CODE, 0xEE08_0F37);
    write_word(&bus, CODE + 4, 0xEAFF_FFFE);
    let cpu = Rc::new(RefCell::new(cpu));
    {
        let mut cpu = cpu.borrow_mut();
        cpu.registers[0] = alias;
        cpu.registers.set_pc(CODE);
        // Populate the CPU's own software TLB with the old alias mapping.
        assert_eq!(
            cpu.translated_address(alias + 0x20000, CpuAccess::Read).unwrap(),
            RAM_BASE + 0x20000
        );
    }
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    write_word(&bus, descriptor, 0x4010_0002);
    assert_eq!(dbt.run(8), RunResult::Ran);
    // The guest invalidated the page in the shared banks; the CPU's separate
    // TLB flush is deferred until CPU-side use.
    assert_eq!(
        cpu.borrow_mut()
            .translated_address(alias + 0x20000, CpuAccess::Read)
            .unwrap(),
        RAM_BASE + 0x20000
    );
    dbt.sync_cpu_tlb();
    assert_eq!(
        cpu.borrow_mut()
            .translated_address(alias + 0x20000, CpuAccess::Read)
            .unwrap(),
        0x4012_0000
    );
}

struct TestDevice {
    value: Rc<Cell<u32>>,
}

impl MMIODevice for TestDevice {
    fn read_register(&mut self, offset: u32) -> u32 {
        match offset {
            0 => 0x55AA_1234,
            4 => self.value.get(),
            _ => 0,
        }
    }

    fn write_register(&mut self, value: u32, offset: u32) {
        if offset == 4 {
            self.value.set(value);
        }
    }
}

#[test]
fn device_loads_and_stores_use_the_fast_interpreter_path() {
    const DEVICE_BASE: u32 = 0x5000_0000;
    let ram = FlatPhysicalMemory::try_new(RAM_LENGTH, RAM_BASE).unwrap();
    let mut bus = SharedSegmentedMemoryBus::new(vec![Box::new(ram)]);
    let value = Rc::new(Cell::new(0u32));
    bus.add_region(Box::new(MMIORegion::new(
        TestDevice { value: value.clone() },
        DEVICE_BASE,
        0x1000,
    )));
    let region = bus.fast_path_region_shared(RAM_BASE).unwrap();
    let shared = Rc::new(RefCell::new(DbtShared::new(
        RAM_BASE,
        RAM_LENGTH as u32,
        region.pointer as u64,
    )));
    let mut cpu = Cpu::new(Box::new(CodeWatchBus::new(bus.clone(), shared.clone())));
    write_word(&bus, PAGE_TABLE + (RAM_BASE >> 20) * 4, (RAM_BASE & 0xFFF0_0000) | 0b10);
    write_word(
        &bus,
        PAGE_TABLE + (DEVICE_BASE >> 20) * 4,
        (DEVICE_BASE & 0xFFF0_0000) | 0b10,
    );
    cpu.cp15.sctlr = 1;
    cpu.cp15.ttbr0 = PAGE_TABLE;
    cpu.cp15.ttbr1 = 0;
    cpu.cp15.ttbcr = 0;
    cpu.cp15.dacr = 0xFFFF_FFFF;
    cpu.cp15.context_id = 0;
    cpu.cpsr.raw_value = 0x13;
    cpu.registers.reset();
    write_word(&bus, CODE, 0xE590_1000); // ldr r1, [r0]
    write_word(&bus, CODE + 4, 0xE580_1004); // str r1, [r0, #4]
    write_word(&bus, CODE + 8, 0xE590_2004); // ldr r2, [r0, #4]
    write_word(&bus, CODE + 12, 0xEAFF_FFFE); // b .
    let cpu = Rc::new(RefCell::new(cpu));
    {
        let mut cpu = cpu.borrow_mut();
        cpu.registers[0] = DEVICE_BASE;
        cpu.registers.set_pc(CODE);
    }
    let mut dbt = DbtSession::new(cpu.clone(), shared, None).expect("x64 dbt attaches");
    for _ in 0..8 {
        assert_eq!(dbt.run(200), RunResult::Ran);
        if cpu.borrow().registers[2] != 0 {
            break;
        }
    }
    let cpu = cpu.borrow();
    assert_eq!(cpu.registers[1], 0x55AA_1234);
    assert_eq!(cpu.registers[2], 0x55AA_1234);
    assert_eq!(value.get(), 0x55AA_1234);
}
