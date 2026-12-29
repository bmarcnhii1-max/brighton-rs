use brighton_cpu::armv7::Cpu;
use brighton_memory::{FlatPhysicalMemory, MemoryBus};

fn make_cpu(program: &[u32]) -> Cpu {
    let mut memory = FlatPhysicalMemory::new(0x1000, 0);
    for (index, &word) in program.iter().enumerate() {
        memory
            .write_word32(word, (index * 4) as u32)
            .expect("program write should succeed");
    }
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu
}

fn change_mode(cpu: &mut Cpu, mode: u32) {
    let from = cpu.cpsr.raw_value & Cpu::MODE_BITS_MASK;
    cpu.switch_processor_mode(from, mode);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !Cpu::MODE_BITS_MASK) | mode;
}

#[test]
fn mode_banks_stay_separate_and_user_system_share_live_registers() {
    let mut cpu = make_cpu(&[]);
    let modes = [
        Cpu::SVC_MODE_BITS,
        Cpu::USER_MODE_BITS,
        Cpu::IRQ_MODE_BITS,
        Cpu::FIQ_MODE_BITS,
        Cpu::ABORT_MODE_BITS,
        Cpu::UNDEFINED_MODE_BITS,
    ];
    assert!(cpu.banked_sp().is_empty());
    assert!(cpu.banked_lr().is_empty());
    for mode in modes {
        change_mode(&mut cpu, mode);
        assert_eq!(cpu.registers.sp(), 0);
        assert_eq!(cpu.registers.lr(), 0);
        cpu.registers.set_sp(0x1000 + mode);
        cpu.registers.set_lr(0x2000 + mode);
    }
    for mode in modes {
        change_mode(&mut cpu, mode);
        assert_eq!(cpu.registers.sp(), 0x1000 + mode);
        assert_eq!(cpu.registers.lr(), 0x2000 + mode);
    }
    change_mode(&mut cpu, Cpu::USER_MODE_BITS);
    let snapshot = cpu.banked_sp();
    change_mode(&mut cpu, Cpu::SYSTEM_MODE_BITS);
    assert_eq!(cpu.registers.sp(), 0x1000 + Cpu::USER_MODE_BITS);
    assert_eq!(cpu.banked_sp(), snapshot);
    cpu.registers.set_sp(0x1234);
    change_mode(&mut cpu, Cpu::USER_MODE_BITS);
    assert_eq!(cpu.registers.sp(), 0x1234);
    assert_eq!(cpu.banked_sp().get(&Cpu::SYSTEM_MODE_BITS), None);
}

#[test]
fn saved_status_distinguishes_unset_from_zero_for_every_mode_slot() {
    let mut cpu = make_cpu(&[]);
    for mode in 0..32u32 {
        assert_eq!(cpu.saved_program_status(mode), None);
    }
    for mode in 0..32u32 {
        cpu.set_saved_program_status(if mode == 31 { 0 } else { 0xA000_0000 | mode }, mode);
    }
    for mode in 0..32u32 {
        assert_eq!(
            cpu.saved_program_status(mode),
            Some(if mode == 31 { 0 } else { 0xA000_0000 | mode })
        );
    }
}

#[test]
fn user_transfer_in_fiq_reads_and_writes_shared_registers() {
    let mut cpu = make_cpu(&[0xE8C0_7F00, 0xE8D0_7F00]); // stm/ldm r0, {r8-lr}^
    change_mode(&mut cpu, Cpu::USER_MODE_BITS);
    for index in 8..=14 {
        cpu.registers[index] = 0x100 + index as u32;
    }
    change_mode(&mut cpu, Cpu::FIQ_MODE_BITS);
    for index in 8..=14 {
        assert_eq!(cpu.registers[index], 0);
        cpu.registers[index] = 0x200 + index as u32;
    }
    cpu.registers[0] = 0x400;
    cpu.step();
    for index in 8..=14 {
        let addr = 0x400 + ((index - 8) * 4) as u32;
        assert_eq!(
            cpu.memory.read_word32(addr).unwrap(),
            0x100 + index as u32
        );
        cpu.memory
            .write_word32(0x300 + index as u32, addr)
            .unwrap();
    }
    cpu.step();
    assert!(cpu.last_error.is_none());
    for index in 8..=14 {
        assert_eq!(cpu.registers[index], 0x200 + index as u32);
    }
    change_mode(&mut cpu, Cpu::SYSTEM_MODE_BITS);
    for index in 8..=14 {
        assert_eq!(cpu.registers[index], 0x300 + index as u32);
    }
    assert_eq!(
        cpu.fiq_r8_to_r12(),
        std::array::from_fn(|i| 0x200 + (8 + i) as u32)
    );
    change_mode(&mut cpu, Cpu::FIQ_MODE_BITS);
    for index in 8..=14 {
        assert_eq!(cpu.registers[index], 0x200 + index as u32);
    }
    assert_eq!(
        cpu.shared_r8_to_r12(),
        std::array::from_fn(|i| 0x300 + (8 + i) as u32)
    );
}

#[test]
fn store_return_state_updates_inactive_system_alias_bank() {
    let mut cpu = make_cpu(&[0xF96D_051F]); // srsdb sp!, #0x1f
    change_mode(&mut cpu, Cpu::USER_MODE_BITS);
    cpu.registers.set_sp(0x800);
    change_mode(&mut cpu, Cpu::IRQ_MODE_BITS);
    cpu.registers.set_sp(0x900);
    cpu.registers.set_lr(0x1234);
    cpu.set_saved_program_status(0xABCD_0010, Cpu::IRQ_MODE_BITS);
    cpu.step();
    assert!(cpu.last_error.is_none());
    assert_eq!(cpu.registers.sp(), 0x900);
    assert_eq!(cpu.memory.read_word32(0x7F8).unwrap(), 0x1234);
    assert_eq!(cpu.memory.read_word32(0x7FC).unwrap(), 0xABCD_0010);
    change_mode(&mut cpu, Cpu::SYSTEM_MODE_BITS);
    assert_eq!(cpu.registers.sp(), 0x7F8);
}

#[test]
fn reset_preserves_banks_and_extension_state_while_clearing_live_registers() {
    let mut cpu = make_cpu(&[]);
    cpu.registers.set_sp(0x1234);
    cpu.registers.set_lr(0x5678);
    for index in 8..=12 {
        cpu.registers[index] = index as u32;
    }
    change_mode(&mut cpu, Cpu::FIQ_MODE_BITS);
    for index in 8..=12 {
        cpu.registers[index] = 100 + index as u32;
    }
    change_mode(&mut cpu, Cpu::IRQ_MODE_BITS);
    cpu.set_saved_program_status(0, Cpu::SVC_MODE_BITS);
    cpu.neon[0] = 0x1122_3344_5566_7788;
    cpu.fpscr = 0x1234;
    cpu.fpexc = 0x4000_0000;
    let sp = cpu.banked_sp();
    let lr = cpu.banked_lr();
    let fiq = cpu.fiq_r8_to_r12();
    let shared = cpu.shared_r8_to_r12();
    cpu.reset();
    for index in 0..16 {
        assert_eq!(cpu.registers[index], 0);
    }
    assert_eq!(cpu.banked_sp(), sp);
    assert_eq!(cpu.banked_lr(), lr);
    assert_eq!(cpu.fiq_r8_to_r12(), fiq);
    assert_eq!(cpu.shared_r8_to_r12(), shared);
    assert_eq!(cpu.saved_program_status(Cpu::SVC_MODE_BITS), Some(0));
    assert_eq!(cpu.saved_program_status(Cpu::IRQ_MODE_BITS), None);
    assert_eq!(cpu.neon[0], 0x1122_3344_5566_7788);
    assert_eq!(cpu.fpscr, 0x1234);
    assert_eq!(cpu.fpexc, 0x4000_0000);
}
