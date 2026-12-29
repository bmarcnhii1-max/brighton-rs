use std::cell::RefCell;
use std::rc::Rc;

use brighton_cpu::armv7::*;
use brighton_memory::{FlatPhysicalMemory, MemoryAccessError, MemoryBus};

fn make_cpu(program: &[u32], memory_size: usize) -> Cpu {
    let mut memory = FlatPhysicalMemory::new(memory_size, 0);
    for (index, word) in program.iter().enumerate() {
        memory.write_word32(*word, (index * 4) as u32).unwrap();
    }
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    // the VFP/NEON tests need the unit on (it resets disabled)
    cpu.fpexc = Cpu::FPEXC_ENABLE_BIT;
    cpu
}

fn default_cpu(program: &[u32]) -> Cpu {
    make_cpu(program, 256)
}

#[test]
fn test_busy_run_stops_at_virtual_deadline() {
    let mut cpu = default_cpu(&[0xEAFF_FFFE]); // b to itself
    assert_eq!(cpu.run_for(1_000, 0), 0);
    assert_eq!(cpu.run_for(1_000, 23), 23);
    assert_eq!(cpu.virtual_time(), 23);
    assert_eq!(cpu.run_for(1_000, 23), 0);
    assert_eq!(cpu.run_for(1_000, 30), 7);
}

#[test]
fn test_idle_run_stops_at_virtual_deadline() {
    let mut cpu = default_cpu(&[0xE320_F003, 0xEAFF_FFFE]); // wfi; b to itself
    cpu.next_device_event_at = 5_000;
    assert_eq!(cpu.run_for(1_000, 23), 1);
    assert!(cpu.idle_blocked);
    assert_eq!(cpu.virtual_time(), 23);
}

// SKIPPED: testChainedLoopHonorsVirtualDeadline requires the DBT/JIT engine
// (`DBTEngine(cpu:)`, `cpu.dbt`, `cpu.linearMap`, `engine.statistics`).

#[test]
fn test_ios3_swap_word_and_byte_preserve_flags_and_source() {
    for word in [0xE100_2091u32, 0xE140_2091] {
        let mut cpu = default_cpu(&[word]);
        cpu.cpsr.raw_value = 0xA000_0010;
        cpu.registers[0] = 128;
        cpu.registers[1] = 0x1234_5678;
        cpu.memory.write_word32(0xAABB_CCDD, 128).unwrap();
        cpu.step();
        assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
        assert_eq!(cpu.registers[1], 0x1234_5678);
        assert_eq!(
            cpu.registers[2],
            if word == 0xE100_2091 {
                0xAABB_CCDD
            } else {
                0xDD
            }
        );
        assert_eq!(
            cpu.memory.read_word32(128).unwrap(),
            if word == 0xE100_2091 {
                0x1234_5678
            } else {
                0xAABB_CC78
            }
        );
        assert_eq!(cpu.cpsr.raw_value, 0xA000_0010);
        assert_eq!(cpu.registers.pc(), 4);
    }
}

#[test]
fn test_swap_honors_condition_and_rejects_unaligned_access_before_changing_destination() {
    let mut skipped = default_cpu(&[0x0100_2091]);
    skipped.registers[0] = 0xFFFF_FFFF;
    skipped.step();
    assert!(skipped.last_error.is_none(), "{:?}", skipped.last_error);
    assert_eq!(skipped.registers.pc(), 4);
    let mut cpu = default_cpu(&[0xE100_2091]);
    cpu.cpsr.raw_value = 0x10;
    cpu.registers[0] = 129;
    cpu.registers[2] = 0xAABB_CCDD;
    cpu.step();
    assert_eq!(cpu.registers[2], 0xAABB_CCDD);
    assert_eq!(
        cpu.last_error,
        Some(CpuError::MemoryFault {
            error: MemoryAccessError::Misaligned {
                address: 129,
                width: 4
            },
            address: 129
        })
    );
    for word in [0xE100_0091u32, 0xE10F_2091, 0xE100_2090, 0xE100_F091] {
        match ArmDecoder::decode(word) {
            ArmInstruction::Undefined { raw_word } => assert_eq!(raw_word, word),
            other => panic!("expected undefined for 0x{word:08x}, got {other:?}"),
        }
    }
}

/// it used to reach for register 16 and stop the process: user code gets the
/// undefined instruction trap instead
#[test]
fn test_ldrd_into_r15_traps_in_user_mode() {
    let mut cpu = default_cpu(&[0xE1C0_F0D0]); // ldrd r15, ?, [r0]
    cpu.cpsr.raw_value = 0x10;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.cpsr.raw_value & 0x1F,
        0x1B,
        "undefined mode"
    );
}

#[test]
fn test_arithmetic_pipeline_end_to_end() {
    let mut cpu = default_cpu(&[
        0xE3A0_0005, // MOV r0, #5
        0xE3A0_1003, // MOV r1, #3
        0xE080_2001, // ADD r2, r0, r1
    ]);
    cpu.step();
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 5);
    assert_eq!(cpu.registers[1], 3);
    assert_eq!(cpu.registers[2], 8);
    assert_eq!(cpu.registers.pc(), 12);
}

#[test]
fn test_subs_equal_operands_sets_zero_and_carry_no_borrow() {
    let mut cpu = default_cpu(&[
        0xE3A0_0005, // MOV r0, #5
        0xE3A0_1005, // MOV r1, #5
        0xE050_2001, // SUBS r2, r0, r1
    ]);
    cpu.step();
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0);
    assert!(cpu.cpsr.zero());
    assert!(cpu.cpsr.carry());
    assert!(!cpu.cpsr.negative());
    assert!(!cpu.cpsr.overflow());
}

#[test]
fn test_unconditional_branch_skips_instruction() {
    let mut cpu = default_cpu(&[
        0xEA00_0000, // B #8  (skip the next instruction)
        0xE3A0_0007, // MOV r0, #7  -- must NOT execute
        0xE3A0_000A, // MOV r0, #10 -- branch target
    ]);
    cpu.step(); // B
    cpu.step(); // MOV r0, #10 at address 8

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 10);
    assert_eq!(cpu.registers.pc(), 12);
}

#[test]
fn test_branch_with_link_sets_return_address() {
    let mut cpu = default_cpu(&[
        0xEB00_0000, // BL #8
    ]);
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 8);
    assert_eq!(cpu.registers.lr(), 4); // address of the instruction after the BL
}

#[test]
fn test_store_then_load_round_trip() {
    let mut cpu = default_cpu(&[
        0xE3A0_1080, // MOV r1, #128
        0xE3A0_002A, // MOV r0, #42
        0xE581_0000, // STR r0, [r1]
        0xE591_2000, // LDR r2, [r1]
    ]);
    for _ in 0..4 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 42);
    assert_eq!(cpu.registers[2], 42);
}

#[test]
fn test_unsupported_instruction_halts_run_honestly() {
    let mut cpu = default_cpu(&[
        0xE3A0_0005, // MOV r0, #5 -- executes fine
        0xF101_0200, // setend be, big-endian execution is not modeled
        0xE3A0_00FF, // would set r0 to 0xFF if ever reached
    ]);
    cpu.run();

    assert_eq!(
        cpu.registers[0], 5,
        "The instruction before the unsupported one should still have run"
    );
    match cpu.last_error {
        Some(CpuError::UnsupportedInstruction { raw_word, address }) => {
            assert_eq!(raw_word, 0xF101_0200);
            assert_eq!(address, 4);
        }
        ref other => panic!(
            "Expected .unsupportedInstruction, got {:?}",
            other
        ),
    }
}

#[test]
fn test_movw_then_movt_builds_full_constant() {
    let mut cpu = default_cpu(&[
        0xE301_0234, // MOVW r0, #0x1234
        0xE345_0678, // MOVT r0, #0x5678
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x5678_1234);
}

#[test]
fn test_register_offset_store_then_load_round_trip() {
    let mut cpu = default_cpu(&[
        0xE3A0_0000, // MOV r0, #0    (base)
        0xE3A0_1014, // MOV r1, #20   (offset)
        0xE3A0_30AB, // MOV r3, #0xAB
        0xE780_3001, // STR r3, [r0, r1]
        0xE790_2001, // LDR r2, [r0, r1]
    ]);
    for _ in 0..5 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0xAB);
}

#[test]
fn test_cpsid_disables_irq_and_fiq() {
    let mut cpu = default_cpu(&[0xF10C_00C0]); // cpsid if, real word from the actual kernel
    assert!(!cpu.cpsr.irq_disabled());
    assert!(!cpu.cpsr.fiq_disabled());

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.irq_disabled());
    assert!(cpu.cpsr.fiq_disabled());
}

#[test]
fn test_reset_starts_in_supervisor_mode() {
    let cpu = default_cpu(&[]);
    assert_eq!(
        cpu.cpsr.raw_value & Cpu::MODE_BITS_MASK,
        Cpu::SVC_MODE_BITS
    );
}

#[test]
fn test_cps_mode_change_switches_mode_and_banks_previous_modes_stack_pointer() {
    let mut cpu = default_cpu(&[0xF10E_0093]);
    cpu.registers.set_sp(0x8020_0000); // SVC mode's own real stack
    cpu.switch_processor_mode(Cpu::SVC_MODE_BITS, Cpu::ABORT_MODE_BITS);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !Cpu::MODE_BITS_MASK) | Cpu::ABORT_MODE_BITS;
    cpu.registers.set_sp(0x8123_4567); // Abort mode's own, distinct live SP

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.cpsr.raw_value & Cpu::MODE_BITS_MASK,
        Cpu::SVC_MODE_BITS
    );
    assert!(cpu.cpsr.irq_disabled());
    assert_eq!(cpu.registers.sp(), 0x8020_0000);
}

#[test]
fn test_memory_barriers_are_no_ops_that_advance_pc() {
    let mut cpu = default_cpu(&[
        0xF57F_F04F, // dsb sy, real word from the actual kernel
        0xF57F_F06F, // isb sy, real word from the actual kernel
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 8);
}

#[test]
fn test_vrshl_left_shifts_each_byte_lane_with_no_rounding() {
    // vrshl.u8 d16, d0, d5, real word from the actual kernel
    let mut cpu = default_cpu(&[0xF345_0500]);
    cpu.neon[0] = 0x0807_0605_0403_0201; // Vm (shifted value): bytes 1...8
    cpu.neon[5] = 0x0101_0101_0101_0101; // Vn (shift amount): +1 in every lane

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0x100E_0C0A_0806_0402); // each byte doubled
}

#[test]
fn test_vrshl_negative_shift_rounds_right_unsigned() {
    // vrshl.u8 d16, d0, d5, real word from the actual kernel
    let mut cpu = default_cpu(&[0xF345_0500]);
    cpu.neon[0] = 0xFFFF_FFFF_FFFF_FFFF; // Vm: 255 in every lane
    cpu.neon[5] = 0xFFFF_FFFF_FFFF_FFFF; // Vn: -1 (0xFF) in every lane

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // Unsigned rounding shift right by 1: (255 + 1) >> 1 == 128
    assert_eq!(cpu.neon[16], 0x8080_8080_8080_8080);
}

#[test]
fn test_vrshl_zero_shift_leaves_value_unchanged() {
    // vrshl.u8 d16, d0, d5, real word from the actual kernel
    let mut cpu = default_cpu(&[0xF345_0500]);
    cpu.neon[0] = 0x1122_3344_5566_7788;
    cpu.neon[5] = 0; // shift amount 0 in every lane

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0x1122_3344_5566_7788);
}

#[test]
fn test_mcr_then_mrc_round_trips_through_cp15() {
    let mut cpu = default_cpu(&[
        0xE3A0_302A, // MOV r3, #42
        0xEE01_3F10, // MCR p15, #0, r3, c1, c0, #0
        0xEE11_4F10, // MRC p15, #0, r4, c1, c0, #0
    ]);
    cpu.step();
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 42);
    assert_eq!(cpu.cp15.read(15, 0, 1, 0, 0), 42);
}

#[test]
fn test_enabling_mmu_with_a_real_identity_map_translates_subsequent_fetches_correctly() {
    let mut cpu = make_cpu(
        &[
            0xEE02_0F10, // MCR p15, #0, r0, c2, c0, #0  (TTBR0 = r0)
            0xEE03_2F10, // MCR p15, #0, r2, c3, c0, #0  (DACR = r2)
            0xE580_1000, // STR r1, [r0]                 (table[0] = r1: identity section, full RW)
            0xEE01_3F10, // MCR p15, #0, r3, c1, c0, #0  (SCTLR = r3, enables the MMU)
            0xE3A0_4063, // MOV r4, #99                  -- fetched via a real MMU translation
        ],
        0x8000,
    );
    cpu.load_initial_registers([
        0x0000_4000, 0xC02, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);

    for _ in 0..5 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 5 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[4], 99);
}

#[test]
fn test_fetching_from_an_unmapped_region_raises_a_prefetch_abort() {
    let mut cpu = make_cpu(
        &[
            0xEE02_0F10, // MCR p15, #0, r0, c2, c0, #0  (TTBR0 = r0)
            0xEE03_2F10, // MCR p15, #0, r2, c3, c0, #0  (DACR = r2)
            0xE580_1000, // STR r1, [r0]                 (table[0] = r1: identity section for this code's own VA range)
            0xEE01_3F10, // MCR p15, #0, r3, c1, c0, #0  (SCTLR = r3, enables the MMU)
            0xEA1B_FFFA, // B 0x00700000                 -- an address with no first-level entry at all
        ],
        0x8000,
    );
    cpu.load_initial_registers([
        0x0000_4000, 0xC02, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);

    for _ in 0..6 {
        cpu.step(); // 5 real instructions + the faulting fetch at the branch target
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.cpsr.raw_value & 0x1F,
        Cpu::ABORT_MODE_BITS
    );
    assert_eq!(cpu.registers.pc(), 0x0C, "Prefetch Abort vector (low vectors)");
    assert_eq!(
        cpu.registers.lr(),
        0x0070_0004,
        "LR_abt = faulting address + 4"
    );
    assert_eq!(cpu.cp15.read(15, 0, 6, 0, 2), 0x0070_0000, "IFAR");
    assert_eq!(
        cpu.cp15.read(15, 0, 5, 0, 1),
        0b00101,
        "IFSR: section translation fault"
    );
    assert!(cpu.cpsr.irq_disabled());
}

#[test]
fn test_enabling_sctlr_access_flag_enable_halts_honestly_rather_than_misreading_ap_bits() {
    let mut cpu = default_cpu(&[
        0xEE01_0F10, // MCR p15, #0, r0, c1, c0, #0  (SCTLR = r0)
    ]);
    cpu.load_initial_registers([1 << 29, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

    cpu.step();

    match cpu.last_error {
        Some(CpuError::UnimplementedHardwareFeature { ref description, .. }) => {
            assert!(
                description.contains("AFE"),
                "description did not contain AFE: {description}"
            );
        }
        ref other => panic!(
            "Expected .unimplementedHardwareFeature, got {:?}",
            other
        ),
    }
}

#[test]
fn test_writing_sctlr_without_mmu_bit_set_does_not_halt() {
    let mut cpu = default_cpu(&[
        0xE3A0_0C18, // MOV r0, #0x1800 (bits 11/12 — icache + branch prediction, no MMU bit)
        0xEE01_0F10, // MCR p15, #0, r0, c1, c0, #0
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cp15.read(15, 0, 1, 0, 0), 0x1800);
}

#[test]
fn test_unwritten_cp15_register_reads_as_zero() {
    let mut cpu = default_cpu(&[
        0xEE11_4F10, // MRC p15, #0, r4, c1, c0, #0 -- never written
    ]);
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 0);
}

#[test]
fn test_real_kernel_instructions_run_without_halting() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_1000, // mov r1, #0
            0xE30C_E42C, // movw lr, #0xc42c
            0xE340_E024, // movt lr, #0x24
            0xF10C_00C0, // cpsid if
            0xEE07_BF15, // mcr p15, #0, r11, c7, c5, #0
            0xF57F_F06F, // isb sy
            0xEE11_BF10, // mrc p15, #0, r11, c1, c0, #0
            0xE38B_BB06, // orr r11, r11, #6144
            0xEE01_BF10, // mcr p15, #0, r11, c1, c0, #0
            0xF57F_F04F, // dsb sy
            0xF57F_F06F, // isb sy
        ],
        4096,
    );

    for _ in 0..11 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 11 real kernel instructions to execute; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[1], 0);
    assert!(cpu.cpsr.irq_disabled());
    assert!(cpu.cpsr.fiq_disabled());
    assert_eq!(cpu.cp15.read(15, 0, 1, 0, 0), 6144);
}

#[test]
fn test_mrs_reads_cpsr_into_register() {
    let mut cpu = default_cpu(&[
        0xE3B0_0001, // MOVS r0, #1  -- sets Z=0, and leaves N/C/V clear
        0xE10F_B000, // mrs r11, apsr -- real word from the actual kernel
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[11], cpu.cpsr.raw_value);
}

#[test]
fn test_msr_writes_only_selected_byte_of_cpsr() {
    let mut cpu = default_cpu(&[
        0xE3E0_B000, // MVN r11, #0  -- r11 = 0xFFFFFFFF
        0xE122_F00B, // msr CPSR_x, r11 -- real word from the actual kernel (byte 1 only)
    ]);
    let before = cpu.cpsr.raw_value;
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value, before | 0x0000_FF00);
}

#[test]
fn test_msr_immediate_writes_flags_byte_only() {
    let mut cpu = default_cpu(&[0xE328_F20F]);
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.negative());
    assert!(cpu.cpsr.zero());
    assert!(cpu.cpsr.carry());
    assert!(cpu.cpsr.overflow());
}

#[test]
fn test_mrs_spsr_reads_current_modes_banked_spsr() {
    let mut cpu = default_cpu(&[0xE14F_D000]);
    cpu.switch_processor_mode(Cpu::USER_MODE_BITS, Cpu::ABORT_MODE_BITS);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !Cpu::MODE_BITS_MASK) | Cpu::ABORT_MODE_BITS;
    cpu.set_saved_program_status(0xDEAD_BEEF, Cpu::ABORT_MODE_BITS);

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[Registers::SP_INDEX], 0xDEAD_BEEF);
}

#[test]
fn test_mrs_spsr_reads_back_zero_in_user_mode_where_no_spsr_exists() {
    let mut cpu = default_cpu(&[0xE14F_D000]); // mrs sp, spsr
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[Registers::SP_INDEX], 0);
}

#[test]
fn test_msr_spsr_writes_only_selected_byte_of_banked_spsr_leaving_cpsr_untouched() {
    let mut cpu = default_cpu(&[
        0xE3E0_B000, // MVN r11, #0  -- r11 = 0xFFFFFFFF
        0xE162_F00B, // msr SPSR_x, r11 (bit22/R set on the real msr CPSR_x, r11 word)
    ]);
    cpu.switch_processor_mode(Cpu::USER_MODE_BITS, Cpu::ABORT_MODE_BITS);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !Cpu::MODE_BITS_MASK) | Cpu::ABORT_MODE_BITS;
    cpu.set_saved_program_status(0, Cpu::ABORT_MODE_BITS);
    let cpsr_before = cpu.cpsr.raw_value;

    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value, cpsr_before); // CPSR itself untouched
    assert_eq!(
        cpu.saved_program_status(Cpu::ABORT_MODE_BITS),
        Some(0x0000_FF00)
    );
}

#[test]
fn test_bx_branches_to_register_value() {
    let mut cpu = default_cpu(&[
        0xE3A0_E00C, // MOV lr, #12      (word-aligned target)
        0xE12F_FF1E, // bx lr, real word from the actual kernel
        0xE3A0_00FF, // must NOT execute (address 8)
        0xE3A0_0063, // MOV r0, #99      -- bx target at address 12
    ]);
    cpu.step(); // MOV lr, #12
    cpu.step(); // bx lr
    cpu.step(); // MOV r0, #99 at address 12

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 99);
    assert_eq!(cpu.registers.pc(), 16);
}

#[test]
fn test_blx_register_sets_lr_and_branches() {
    let mut cpu = default_cpu(&[
        0xE3A0_0010, // MOV r0, #16 (word-aligned target)
        0xE12F_FF30, // blx r0, real word from the actual kernel
    ]);
    cpu.step(); // MOV r0, #16
    cpu.step(); // blx r0

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.lr(), 8); // return address: instruction after blx
    assert_eq!(cpu.registers.pc(), 16);
}

#[test]
fn test_bx_with_bit0_set_switches_to_thumb_state() {
    let mut cpu = default_cpu(&[
        0xE3A0_E011, // MOV lr, #17     (bit0 set: requests Thumb)
        0xE12F_FF1E, // bx lr
    ]);
    cpu.step(); // MOV
    cpu.step(); // bx lr -- real interworking now that Thumb decode exists

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.thumb_state());
    assert_eq!(cpu.registers.pc(), 16); // bit 0 cleared from the target
}

#[test]
fn test_push_then_pop_round_trips_registers_through_the_stack() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_D080, // MOV sp, #128
            0xE3A0_4004, // MOV r4, #4
            0xE3A0_5005, // MOV r5, #5
            0xE92D_0030, // STMDB sp!, {r4, r5}   (push {r4,r5})
            0xE3A0_4000, // MOV r4, #0            -- clobber r4 before reloading it
            0xE3A0_5000, // MOV r5, #0            -- clobber r5 before reloading it
            0xE8BD_0030, // LDMIA sp!, {r4, r5}   (pop {r4,r5})
        ],
        256,
    );
    for _ in 0..7 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 7 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[4], 4);
    assert_eq!(cpu.registers[5], 5);
    assert_eq!(
        cpu.registers.sp(),
        128,
        "Writeback should return sp to its original value after a matched push/pop"
    );
}

#[test]
fn test_push_real_kernel_word_stores_registers_in_ascending_order_below_sp() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_D064, // MOV sp, #100
            0xE3A0_4004, // MOV r4, #4
            0xE3A0_5005, // MOV r5, #5
            0xE3A0_6006, // MOV r6, #6
            0xE3A0_7007, // MOV r7, #7
            0xE3A0_E00E, // MOV lr, #14
            0xE92D_40F0, // push {r4, r5, r6, r7, lr}
            0xE59D_0000, // LDR r0, [sp, #0]   -> should be 4
            0xE59D_1004, // LDR r1, [sp, #4]   -> should be 5
            0xE59D_2008, // LDR r2, [sp, #8]   -> should be 6
            0xE59D_300C, // LDR r3, [sp, #12]  -> should be 7
            0xE59D_8010, // LDR r8, [sp, #16]  -> should be 14 (lr, at the highest address)
        ],
        256,
    );
    for _ in 0..12 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 12 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers.sp(), 80); // 100 - 5*4
    assert_eq!(cpu.registers[0], 4);
    assert_eq!(cpu.registers[1], 5);
    assert_eq!(cpu.registers[2], 6);
    assert_eq!(cpu.registers[3], 7);
    assert_eq!(cpu.registers[8], 14);
}

#[test]
fn test_pop_into_pc_branches_to_the_loaded_address() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_D064, // MOV sp, #100
            0xE3A0_0055, // MOV r0, #0x55  -- value that will become r4's saved slot
            0xE3A0_102C, // MOV r1, #44    -- return address that will become the saved pc
            0xE58D_0000, // STR r0, [sp]
            0xE58D_1004, // STR r1, [sp, #4]
            0xE8BD_8010, // pop {r4, pc}   -- real word shape (LDMIA sp!, {r4, pc})
        ],
        256,
    );
    for _ in 0..6 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected pop {{r4,pc}} to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[4], 0x55);
    assert_eq!(cpu.registers.pc(), 44);
    assert_eq!(cpu.registers.sp(), 108); // writeback: 100 + 2*4
}

#[test]
fn test_pop_into_pc_with_thumb_bit_set_switches_to_thumb_state() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_D064, // MOV sp, #100
            0xE3A0_102D, // MOV r1, #45   -- bit0 set: requests Thumb interworking
            0xE58D_1004, // STR r1, [sp, #4]
            0xE8BD_8010, // pop {r4, pc}  -- real interworking now that Thumb decode exists
        ],
        256,
    );
    for _ in 0..4 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.thumb_state());
    assert_eq!(cpu.registers.pc(), 44); // bit 0 cleared from the loaded value
}

#[test]
fn test_strh_then_ldrh_round_trips_unsigned_and_zero_extends() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_0040, // MOV r0, #64
            0xE30B_1EEF, // MOVW r1, #0xBEEF
            0xE1C0_10B0, // strh r1, [r0]  -- real word shape from the actual kernel
            0xE1D0_20B0, // ldrh r2, [r0]
        ],
        256,
    );
    for _ in 0..4 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 4 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(
        cpu.registers[2], 0xBEEF,
        "ldrh must zero-extend, not sign-extend"
    );
}

#[test]
fn test_ldrsb_sign_extends_a_negative_byte() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_0040, // MOV r0, #64
            0xE300_30C3, // MOVW r3, #0xC3  -- high bit of the low byte is set
            0xE5C0_3000, // strb r3, [r0]
            0xE1D0_40D0, // ldrsb r4, [r0]
        ],
        256,
    );
    for _ in 0..4 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 4 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[4], 0xFFFF_FFC3);
}

#[test]
fn test_ldrsh_sign_extends_a_negative_halfword() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_0040, // MOV r0, #64
            0xE308_1001, // MOVW r1, #0x8001  -- high bit of the halfword is set
            0xE1C0_10B0, // strh r1, [r0]
            0xE1D0_50F0, // ldrsh r5, [r0]
        ],
        256,
    );
    for _ in 0..4 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 4 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[5], 0xFFFF_8001);
}

#[test]
fn test_strh_post_indexed_writes_back_base() {
    let mut cpu = make_cpu(
        &[
            0xE3A0_0040, // MOV r0, #64
            0xE30B_1EEF, // MOVW r1, #0xBEEF
            0xE0C0_10B4, // strh r1, [r0], #4  -- post-indexed: store at 64, then r0 += 4
        ],
        256,
    );
    for _ in 0..3 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 3 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[0], 68);
}

#[test]
fn test_blx_immediate_switches_to_thumb_state() {
    let mut cpu = default_cpu(&[
        0xFAFF_FA81, // blx 0x802b8268, real word from the actual kernel (offset relative to address 0 here)
    ]);
    cpu.step(); // real interworking now that Thumb decode exists

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.thumb_state());
    assert_eq!(cpu.registers.lr(), 4); // return address: the next ARM instruction, already word-aligned
}

#[test]
fn test_orr_register_shifted_by_register_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE181_1233, // orr r1, r1, r3, lsr r2 -- real word from the actual kernel
    ]);
    cpu.registers[1] = 0x0000_00F0;
    cpu.registers[2] = 4; // shift amount, from a register
    cpu.registers[3] = 0x0000_0F00;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0x0000_00F0);
}

#[test]
fn test_register_shifted_by_register_with_zero_amount_leaves_value_and_carry_unchanged() {
    let mut cpu = default_cpu(&[
        0xE3A0_2000, // MOV r2, #0  (shift amount register, S=0: carry unaffected)
        0xE1A0_0231, // MOV r0, r1, lsr r2  (register-shifted-by-register, amount 0)
    ]);
    cpu.registers[1] = 0x8000_0001;
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x8000_0001);
}

#[test]
fn test_uqsub8_saturates_per_byte_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE663_2FF1, // uqsub8 r2, r3, r1 -- real word from the actual kernel
    ]);
    // Rn byte lanes (0..3, LSB first): 0x10, 0x05, 0xFF, 0x00
    cpu.registers[3] = 0x00FF_0510;
    // Rm byte lanes: 0x01, 0x10, 0x01, 0x01
    cpu.registers[1] = 0x0101_1001;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0x00FE_000F);
}

#[test]
fn test_rev_byte_swaps_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE6BF_2F32, // rev r2, r2 -- real word from the actual kernel
    ]);
    cpu.registers[2] = 0x1234_5678;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0x7856_3412);
}

#[test]
fn test_bfi_inserts_bit_field_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE7D3_0812, // bfi r0, r2, #0x10, #4 -- real word from the actual kernel
    ]);
    cpu.registers[0] = 0xFFFF_FFFF;
    cpu.registers[2] = 0b1010;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xFFFA_FFFF);
}

#[test]
fn test_ubfx_arm_state_extracts_bit_field_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE7E9_31D0, // ubfx r3, r0, #3, #0xa -- real word from the actual kernel
    ]);
    cpu.registers[0] = 0xFFFF_FFFF;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 0x3FF);
}

#[test]
fn test_mul_computes_product_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE000_0493, // mul r0, r3, r4 -- real word from the actual kernel
    ]);
    cpu.registers[3] = 6;
    cpu.registers[4] = 7;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 42);
}

#[test]
fn test_ldrd_loads_consecutive_words_real_kernel_word() {
    let mut cpu = make_cpu(
        &[
            0xE1C0_00D0, // ldrd r0, r1, [r0] -- real word from the actual kernel
        ],
        256,
    );
    cpu.registers[0] = 16;
    cpu.memory.write_word32(0x1111_1111, 16).unwrap();
    cpu.memory.write_word32(0x2222_2222, 20).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x1111_1111);
    assert_eq!(cpu.registers[1], 0x2222_2222);
}

#[test]
fn test_clz_counts_leading_zeros_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE16F_2F12, // clz r2, r2 -- real word from the actual kernel
    ]);
    cpu.registers[2] = 0x0000_0010; // bit 4 set: 27 leading zeros
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 27);
}

#[test]
fn test_clz_of_zero_is_thirty_two() {
    let mut cpu = default_cpu(&[
        0xE16F_2F12, // clz r2, r2
    ]);
    cpu.registers[2] = 0;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 32);
}

#[test]
fn test_ldrex_loads_word_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE19C_0F9F, // ldrex r0, [ip] -- real word from the actual kernel
    ]);
    cpu.registers[12] = 100;
    cpu.memory.write_word32(0xC0FF_EE00, 100).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xC0FF_EE00);
}

#[test]
fn test_ldrexd_loads_doubleword_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE1B2_4F9F, // ldrexd r4, r5, [r2] -- real word from the actual kernel
    ]);
    cpu.registers[2] = 100;
    cpu.memory.write_word32(0x1111_1111, 100).unwrap(); // low word -> r4
    cpu.memory.write_word32(0x2222_2222, 104).unwrap(); // high word -> r5
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 0x1111_1111);
    assert_eq!(cpu.registers[5], 0x2222_2222);
}

#[test]
fn test_strexd_stores_doubleword_and_signals_success_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE1B2_4F9F, // ldrexd r4, r5, [r2] -- opens the exclusive monitor
        0xE1A2_3F98, // strexd r3, r8, sb, [r2] -- real word from the actual kernel
    ]);
    cpu.registers[2] = 100;
    cpu.registers[8] = 0x1111_1111;
    cpu.registers[9] = 0x2222_2222;
    cpu.registers[3] = 0xFFFF_FFFF; // Poison, to prove it gets overwritten with 0.
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 0);
    assert_eq!(cpu.memory.read_word32(100).unwrap(), 0x1111_1111);
    assert_eq!(cpu.memory.read_word32(104).unwrap(), 0x2222_2222);
}

#[test]
fn test_strex_stores_and_signals_success_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xE19C_1F9F, // ldrex r1, [ip] -- opens the exclusive monitor
        0xE18C_3F90, // strex r3, r0, [ip] -- real word from the actual kernel
    ]);
    cpu.registers[12] = 100;
    cpu.registers[0] = 0xDEAD_BEEF;
    cpu.registers[3] = 0xFFFF_FFFF; // Poison, to prove it gets overwritten with 0.
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 0);
    assert_eq!(cpu.memory.read_word32(100).unwrap(), 0xDEAD_BEEF);
}

/// with no `LDREX` first, the monitor is closed: `STREX` must report
/// failure and leave memory alone
#[test]
fn test_strex_without_ldrex_fails_and_does_not_store() {
    let mut cpu = default_cpu(&[
        0xE18C_3F90, // strex r3, r0, [ip]
    ]);
    cpu.registers[12] = 100;
    cpu.registers[0] = 0xDEAD_BEEF;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 1);
    assert_eq!(cpu.memory.read_word32(100).unwrap(), 0);
}

/// `CLREX` between the pair (what XNU does on exception entry) makes
/// the interrupted sequence's `STREX` fail, so it retries
#[test]
fn test_clrex_between_ldrex_and_strex_makes_strex_fail() {
    let mut cpu = default_cpu(&[
        0xE19C_1F9F, // ldrex r1, [ip]
        0xF57F_F01F, // clrex -- real word from the actual kernel's abort handler
        0xE18C_3F90, // strex r3, r0, [ip]
    ]);
    cpu.registers[12] = 100;
    cpu.registers[0] = 0xDEAD_BEEF;
    cpu.step();
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 1);
    assert_eq!(cpu.memory.read_word32(100).unwrap(), 0);
}

#[test]
fn test_vpush_real_kernel_word() {
    let mut cpu = make_cpu(
        &[
            0xED6D_0B20, // vpush {d16-d31} -- real word from the actual kernel
        ],
        512,
    );
    cpu.registers[13] = 256; // SP
    cpu.neon[16] = 0x1111_1111_2222_2222;
    cpu.neon[31] = 0x3333_3333_4444_4444;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[13], 128); // 256 - 16 D-registers * 8 bytes
    // D16 is the first register pushed, at the new (lowest) SP
    assert_eq!(cpu.memory.read_word32(128).unwrap(), 0x2222_2222); // low word
    assert_eq!(cpu.memory.read_word32(132).unwrap(), 0x1111_1111); // high word
    // D31 is the last register pushed, at new SP + 15*8
    assert_eq!(cpu.memory.read_word32(248).unwrap(), 0x4444_4444); // low word
    assert_eq!(cpu.memory.read_word32(252).unwrap(), 0x3333_3333); // high word
}

#[test]
fn test_veor_quad_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF34C_C1FC, // veor q14, q14, q14 -- real word from the actual kernel
    ]);
    cpu.neon[28] = 0x1111_1111_2222_2222; // D28 (low half of Q14)
    cpu.neon[29] = 0x3333_3333_4444_4444; // D29 (high half of Q14)
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[28], 0);
    assert_eq!(cpu.neon[29], 0);
}

#[test]
fn test_vld1_multiple_with_by_transfer_size_writeback_real_kernel_word() {
    let mut cpu = make_cpu(
        &[
            0xF463_EAAD, // vld1.32 {d30,d31}, [r3:0x80]! -- real word from the actual kernel
        ],
        256,
    );
    cpu.registers[3] = 100;
    cpu.memory.write_word32(0x1111_1111, 100).unwrap(); // D30 low
    cpu.memory.write_word32(0x2222_2222, 104).unwrap(); // D30 high
    cpu.memory.write_word32(0x3333_3333, 108).unwrap(); // D31 low
    cpu.memory.write_word32(0x4444_4444, 112).unwrap(); // D31 high
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[30], 0x2222_2222_1111_1111);
    assert_eq!(cpu.neon[31], 0x4444_4444_3333_3333);
    assert_eq!(cpu.registers[3], 116); // base + 2 D-registers * 8 bytes
}

#[test]
fn test_vrev32_quad_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF3B0_80E8, // vrev32.8 q4, q12 -- real word from the actual kernel
    ]);
    cpu.neon[24] = 0x8877_6655_4433_2211; // D24 (low half of Q12)
    cpu.neon[25] = 0x8877_6655_4433_2211; // D25 (high half of Q12)
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[8], 0x5566_7788_1122_3344); // D8 (low half of Q4)
    assert_eq!(cpu.neon[9], 0x5566_7788_1122_3344); // D9 (high half of Q4)
}

#[test]
fn test_vadd_i32_quad_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF268_886E, // vadd.i32 q12, q4, q15 -- real word from the actual kernel
    ]);
    cpu.neon[8] = 0x0000_0005_0000_0003; // D8 (low half of Q4): lanes 3, 5
    cpu.neon[30] = 0x0000_0002_0000_0001; // D30 (low half of Q15): lanes 1, 2
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[24], 0x0000_0007_0000_0004); // D24 (low half of Q12): 3+1, 5+2
}

#[test]
fn test_vorr_quad_identity_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF268_01F8, // vorr q8, q12, q12 -- real word from the actual kernel (VMOV idiom)
    ]);
    cpu.neon[24] = 0x1111_1111_2222_2222; // D24 (low half of Q12)
    cpu.neon[25] = 0x3333_3333_4444_4444; // D25 (high half of Q12)
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0x1111_1111_2222_2222); // D16 (low half of Q8)
    assert_eq!(cpu.neon[17], 0x3333_3333_4444_4444); // D17 (high half of Q8)
}

#[test]
fn test_vext64_quad_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF2F8_0866, // vext.64 q8, q4, q11, #1 -- real word from the actual kernel
    ]);
    cpu.neon[8] = 0x1111_1111_1111_1111; // D8 (low half of Q4)
    cpu.neon[9] = 0x2222_2222_2222_2222; // D9 (high half of Q4)
    cpu.neon[22] = 0x3333_3333_3333_3333; // D22 (low half of Q11)
    cpu.neon[23] = 0x4444_4444_4444_4444; // D23 (high half of Q11)
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0x2222_2222_2222_2222); // D16 (low half of Q8)
    assert_eq!(cpu.neon[17], 0x3333_3333_3333_3333); // D17 (high half of Q8)
}

#[test]
fn test_vshl_i32_immediate_quad_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF2E1_8570, // vshl.i32 q12, q8, #1 -- real word from the actual kernel
    ]);
    cpu.neon[16] = 0x0000_0002_0000_0001; // D16 (low half of Q8): lanes 1, 2
    cpu.neon[17] = 0x0000_0003_8000_0000; // D17 (high half of Q8): lanes 0x80000000, 3
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[24], 0x0000_0004_0000_0002); // D24 (low half of Q12)
    assert_eq!(cpu.neon[25], 0x0000_0006_0000_0000); // D25 (high half of Q12)
}

#[test]
fn test_vshr_u32_immediate_quad_real_kernel_word() {
    let mut cpu = default_cpu(&[
        0xF3E1_0070, // vshr.u32 q8, q8, #0x1f -- real word from the actual kernel
    ]);
    cpu.neon[16] = 0x0000_0002_0000_0001; // D16 (low half of Q8): lanes 1, 2
    cpu.neon[17] = 0x0000_0003_8000_0000; // D17 (high half of Q8): lanes 0x80000000, 3
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0);
    assert_eq!(cpu.neon[17], 0x0000_0000_0000_0001);
}

#[test]
fn test_conditional_instruction_skipped_when_condition_fails() {
    let mut cpu = default_cpu(&[
        0xE3A0_0000, // MOV r0, #0
        0x03A0_0009, // MOVEQ r0, #9 -- condition EQ, but Z is false, so this must not execute
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.registers[0], 0,
        "MOVEQ should have been skipped since Z was clear"
    );
    assert_eq!(
        cpu.registers.pc(),
        8,
        "PC still advances past a skipped instruction"
    );
}

/// `umlal r4, ip, lr, r3`, the real kext word at 0x806EEF08 that
/// halted boot before the long multiplies were decoded
#[test]
fn test_umlal_accumulates_unsigned_64bit_product() {
    let mut cpu = default_cpu(&[0xE0AC_439E]);
    cpu.registers[14] = 0xFFFF_FFFF;
    cpu.registers[3] = 2;
    cpu.registers[12] = 0x0000_0001; // RdHi
    cpu.registers[4] = 0x0000_0003; // RdLo
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[12], 3);
    assert_eq!(cpu.registers[4], 1);
}

#[test]
fn test_smull_produces_signed_64bit_product() {
    let mut cpu = default_cpu(&[0xE0C1_0392]); // smull r0, r1, r2, r3
    cpu.registers[2] = (-3i32) as u32;
    cpu.registers[3] = 7;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], (-21i32) as u32);
    assert_eq!(cpu.registers[1], 0xFFFF_FFFF);
}

#[test]
fn test_mla_and_mls() {
    let mut mla = default_cpu(&[0xE023_2190]); // mla r3, r0, r1, r2
    mla.registers[0] = 6;
    mla.registers[1] = 7;
    mla.registers[2] = 100;
    mla.step();
    assert_eq!(mla.registers[3], 142);

    let mut mls = default_cpu(&[0xE063_2190]); // mls r3, r0, r1, r2
    mls.registers[0] = 6;
    mls.registers[1] = 7;
    mls.registers[2] = 100;
    mls.step();
    assert_eq!(mls.registers[3], 58);
}

#[test]
fn test_muls_sets_nz_and_leaves_cv() {
    let mut cpu = default_cpu(&[0xE010_0291]); // muls r0, r1, r2
    cpu.registers[1] = 0x8000_0000;
    cpu.registers[2] = 1;
    cpu.cpsr.set_carry(true);
    cpu.cpsr.set_overflow(true);
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x8000_0000);
    assert!(cpu.cpsr.negative());
    assert!(!cpu.cpsr.zero());
    assert!(cpu.cpsr.carry());
    assert!(cpu.cpsr.overflow());
}

#[test]
fn test_umaal_adds_both_halves_to_product() {
    let mut cpu = default_cpu(&[0xE041_0392]); // umaal r0, r1, r2, r3
    cpu.registers[2] = 0xFFFF_FFFF;
    cpu.registers[3] = 0xFFFF_FFFF;
    cpu.registers[0] = 0xFFFF_FFFF;
    cpu.registers[1] = 0xFFFF_FFFF;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xFFFF_FFFF);
    assert_eq!(cpu.registers[1], 0xFFFF_FFFF);
}

/// a write to an unmapped address must report DFSR.WnR (bit 11), or
/// the ios abort handler treats it as a read fault and a
/// copy-on-write page would be mapped read-only again forever
#[test]
fn test_data_abort_on_write_sets_dfsr_write_not_read_bit() {
    let mut cpu = make_cpu(
        &[
            0xEE02_0F10, // MCR p15, #0, r0, c2, c0, #0  (TTBR0 = r0)
            0xEE03_2F10, // MCR p15, #0, r2, c3, c0, #0  (DACR = r2)
            0xE580_1000, // STR r1, [r0]                 (table[0]: identity section for this code)
            0xEE01_3F10, // MCR p15, #0, r3, c1, c0, #0  (SCTLR = r3, enables the MMU)
            0xE585_4000, // STR r4, [r5]                 -- r5 has no first-level entry
        ],
        0x8000,
    );
    cpu.load_initial_registers([
        0x0000_4000, 0xC02, 1, 1, 0, 0x0070_0000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);

    for _ in 0..5 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.registers.pc(),
        0x10,
        "should be at the Data Abort vector"
    );
    assert_eq!(cpu.cp15.read(15, 0, 5, 0, 0), 0b00101 | (1 << 11));
    assert_eq!(cpu.cp15.read(15, 0, 6, 0, 0), 0x0070_0000);
}

#[test]
fn test_vldmia_single_precision_with_writeback_fills_s_register_halves() {
    let mut cpu = default_cpu(&[0xECB0_0A04]); // vldmia r0!, {s0-s3}
    cpu.registers[0] = 0x40;
    for (i, value) in [1u32, 2, 3, 4].into_iter().enumerate() {
        cpu.memory
            .write_word32(value, 0x40 + (i * 4) as u32)
            .unwrap();
    }
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.neon[0], 0x0000_0002_0000_0001,
        "S0 is D0's low half, S1 its high half"
    );
    assert_eq!(cpu.neon[1], 0x0000_0004_0000_0003);
    assert_eq!(cpu.registers[0], 0x50);
}

#[test]
fn test_vmov_between_core_register_pair_and_d_register() {
    let mut to_d = default_cpu(&[0xEC41_0B30]); // vmov d16, r0, r1
    to_d.registers[0] = 0xAAAA_AAAA;
    to_d.registers[1] = 0xBBBB_BBBB;
    to_d.step();
    assert!(to_d.last_error.is_none(), "{:?}", to_d.last_error);
    assert_eq!(to_d.neon[16], 0xBBBB_BBBB_AAAA_AAAA);

    let mut to_core = default_cpu(&[0xEC51_0B30]); // vmov r0, r1, d16
    to_core.neon[16] = 0x1111_2222_3333_4444;
    to_core.step();
    assert!(to_core.last_error.is_none(), "{:?}", to_core.last_error);
    assert_eq!(to_core.registers[0], 0x3333_4444);
    assert_eq!(to_core.registers[1], 0x1111_2222);
}

/// ARM-state `WFI` with nothing pending skips virtual time straight to
/// the next device event, exactly like the Thumb form
#[test]
fn test_arm_wait_for_interrupt_skips_to_next_device_event() {
    let mut cpu = default_cpu(&[0xE320_F003]); // wfi
    cpu.next_device_event_at = 5_000;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 4);
    assert_eq!(cpu.idle_instructions_skipped, 5_000);
}

/// WFI wakes on the pin even while the interrupt is masked (CPSR.I
/// set, as in XNU's `cpu_idle`), so a pending IRQ means no skip
#[test]
fn test_arm_wait_for_interrupt_does_not_skip_with_masked_interrupt_pending() {
    let mut cpu = default_cpu(&[0xE320_F003]); // wfi
    cpu.cpsr.set_irq_disabled(true);
    cpu.irq_asserted = true;
    cpu.next_device_event_at = 5_000;
    cpu.step();
    assert_eq!(cpu.idle_instructions_skipped, 0);
}

#[test]
fn test_conditional_wait_for_interrupt_not_taken_does_not_skip() {
    let mut cpu = default_cpu(&[0x0320_F003]); // wfieq
    cpu.cpsr.set_zero(false);
    cpu.next_device_event_at = 5_000;
    cpu.step();
    assert_eq!(cpu.idle_instructions_skipped, 0);
}

/// `LDREXD`/`STREXD` obey their condition like every other ARM
/// instruction: a failed `strexdne` must leave memory, the status
/// register and the monitor alone
#[test]
fn test_conditional_exclusive_double_not_taken_has_no_effect() {
    let mut cpu = default_cpu(&[
        0x11B2_2F9F, // ldrexdne r2, r3, [r2] — skipped
        0x11A0_1F92, // strexdne r1, r2, r3, [r0] — skipped
    ]);
    cpu.cpsr.set_zero(true);
    cpu.registers[0] = 0x80;
    cpu.registers[1] = 0xAAAA_AAAA;
    cpu.registers[2] = 0x40;
    cpu.step();
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xAAAA_AAAA);
    assert_eq!(cpu.registers[2], 0x40);
    assert_eq!(cpu.memory.read_word32(0x80).unwrap(), 0);
}

/// `svc #0x80` from User mode: SVC mode, LR_svc = next instruction,
/// SPSR_svc = the User CPSR, vector 0x08, how every syscall enters
#[test]
fn test_supervisor_call_from_user_mode() {
    let mut cpu = make_cpu(&[0xEF00_0080], 0x1000);
    cpu.cpsr.raw_value = Cpu::USER_MODE_BITS;
    cpu.registers.set_sp(0x800);
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::SVC_MODE_BITS);
    assert_eq!(cpu.registers.lr(), 4);
    assert_eq!(cpu.registers.pc(), 0x08);
    assert!(cpu.cpsr.irq_disabled());
    assert_eq!(
        cpu.saved_program_status(Cpu::SVC_MODE_BITS).map(|v| v & 0x1F),
        Some(Cpu::USER_MODE_BITS)
    );
}

/// `stm r0, {sp, lr}^` in SVC mode stores the *User* SP and LR, and
/// `ldm sp!, {r0, pc}^` returns to User mode through SPSR
#[test]
fn test_user_bank_transfer_and_exception_return() {
    let mut cpu = make_cpu(
        &[
            0xEF00_0000, // svc #0 (from User mode)
            0xE8C0_6000, // at 0x08 (the SVC vector): stm r0, {sp, lr}^
            0xE8FD_8001, // ldm sp!, {r0, pc}^
        ],
        0x1000,
    );
    cpu.cpsr.raw_value = Cpu::USER_MODE_BITS;
    cpu.registers.set_sp(0x1111);
    cpu.registers.set_lr(0x2222);
    cpu.step(); // svc: now in SVC mode at 0x08
    // Put the stm/ldm at the vector
    cpu.memory.write_word32(0xE8C0_6000, 0x08).unwrap();
    cpu.memory.write_word32(0xE8FD_8001, 0x0C).unwrap();
    cpu.registers[0] = 0x400;
    cpu.registers.set_sp(0x800);
    cpu.memory.write_word32(0xAAAA, 0x800).unwrap();
    cpu.memory.write_word32(0x0100, 0x804).unwrap();
    cpu.step(); // stm ... ^
    assert_eq!(
        cpu.memory.read_word32(0x400).unwrap(),
        0x1111,
        "User SP, not SVC SP"
    );
    assert_eq!(
        cpu.memory.read_word32(0x404).unwrap(),
        0x2222,
        "User LR, not SVC LR"
    );
    cpu.step(); // ldm sp!, {r0, pc}^
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::USER_MODE_BITS);
    assert_eq!(cpu.registers.pc(), 0x100);
    assert_eq!(cpu.registers[0], 0xAAAA);
    assert_eq!(cpu.registers.sp(), 0x1111, "back on the User stack");
}

/// `srsdb sp!, #0x13` then `rfeia sp!`: the return state goes to the
/// SVC stack and comes back as PC and CPSR
#[test]
fn test_store_return_state_and_return_from_exception() {
    let mut cpu = make_cpu(&[0xEF00_0000], 0x1000); // svc #0 from User
    cpu.cpsr.raw_value = Cpu::USER_MODE_BITS;
    cpu.step();
    cpu.memory.write_word32(0xF96D_0513, 0x08).unwrap(); // srsdb sp!, #0x13
    cpu.memory.write_word32(0xF8BD_0A00, 0x0C).unwrap(); // rfeia sp!
    cpu.registers.set_sp(0x800);
    cpu.step();
    assert_eq!(cpu.registers.sp(), 0x7F8);
    assert_eq!(cpu.memory.read_word32(0x7F8).unwrap(), 4, "LR_svc");
    assert_eq!(
        cpu.memory.read_word32(0x7FC).unwrap() & 0x1F,
        Cpu::USER_MODE_BITS,
        "SPSR_svc"
    );
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 4);
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::USER_MODE_BITS);
}

/// the TLB caches a translation until the ios invalidates it, as a
/// real one does: after a section is remapped, TLBIALL makes the next
/// load see the new mapping
#[test]
fn test_tlb_invalidation_picks_up_a_remapped_section() {
    let mut cpu = make_cpu(
        &[
            0xEE02_0F10, // MCR p15, #0, r0, c2, c0, #0  (TTBR0 = r0)
            0xEE03_2F10, // MCR p15, #0, r2, c3, c0, #0  (DACR = r2)
            0xE580_1000, // STR r1, [r0]                 (table[0]: identity section for code and data)
            0xEE01_3F10, // MCR p15, #0, r3, c1, c0, #0  (SCTLR.M = 1)
            0xE595_4000, // LDR r4, [r5]                 (VA 0x00100000, section 1)
            0xE580_6004, // STR r6, [r0, #4]             (remap section 1)
            0xEE08_0F17, // MCR p15, #0, r0, c8, c7, #0  (TLBIALL)
            0xE595_4000, // LDR r4, [r5]
        ],
        0x30_0000,
    );
    cpu.memory.write_word32(0x0010_0C02, 0x4004).unwrap(); // section 1 -> 0x00100000
    cpu.memory.write_word32(0x1111_1111, 0x0010_0000).unwrap();
    cpu.memory.write_word32(0x2222_2222, 0x0020_0000).unwrap();
    cpu.load_initial_registers([
        0x0000_4000, 0xC02, 1, 1, 0, 0x0010_0000, 0x0020_0C02, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    for _ in 0..5 {
        cpu.step();
    }
    assert_eq!(cpu.registers[4], 0x1111_1111);
    for _ in 0..3 {
        cpu.step();
    }
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.registers[4], 0x2222_2222,
        "the invalidated TLB re-walked the table"
    );
}

/// the TLB tags entries with the ASID (CONTEXTIDR) active when they
/// were cached, and doesn't need a flush on an ordinary TTBR0/
/// CONTEXTIDR context switch, this proves that's actually safe
#[test]
fn test_tlb_distinguishes_address_spaces_by_asid_without_explicit_invalidate() {
    let mut cpu = make_cpu(&[], 0x40_0000);
    let table_a: u32 = 0x1_0000;
    let table_b: u32 = 0x2_0000;
    cpu.memory.write_word32(0x0000_0C02, table_a).unwrap(); // section 0 identity
    cpu.memory.write_word32(0x0020_0C02, table_a + 4).unwrap(); // section 1 -> 0x200000
    cpu.memory.write_word32(0x0000_0C02, table_b).unwrap();
    cpu.memory.write_word32(0x0030_0C02, table_b + 4).unwrap(); // section 1 -> 0x300000
    cpu.memory.write_word32(0xAAAA_AAAA, 0x20_0000).unwrap();
    cpu.memory.write_word32(0xBBBB_BBBB, 0x30_0000).unwrap();

    fn set_up_address_space(cpu: &mut Cpu, table: u32, asid: u32) {
        cpu.cp15.write(15, 0, 2, 0, 0, table); // TTBR0
        cpu.cp15.write(15, 0, 13, 0, 1, asid); // CONTEXTIDR
    }
    cpu.cp15.write(15, 0, 3, 0, 0, 1); // DACR: domain 0 client
    cpu.cp15.write(15, 0, 1, 0, 0, 1); // SCTLR.M = 1

    set_up_address_space(&mut cpu, table_a, 1);
    assert_eq!(
        cpu.translated_address(0x10_0000, Access::Read).unwrap(),
        0x20_0000
    );
    let pa = cpu.translated_address(0x10_0000, Access::Read).unwrap();
    assert_eq!(cpu.memory.read_word32(pa).unwrap(), 0xAAAA_AAAA);

    set_up_address_space(&mut cpu, table_b, 2);
    assert_eq!(
        cpu.translated_address(0x10_0000, Access::Read).unwrap(),
        0x30_0000,
        "different ASID, different mapping for the same VA"
    );
    let pa = cpu.translated_address(0x10_0000, Access::Read).unwrap();
    assert_eq!(cpu.memory.read_word32(pa).unwrap(), 0xBBBB_BBBB);

    // Switch back to A with no TLBI in between, must still see A's
    // mapping, not a stale/cross-contaminated hit from B
    set_up_address_space(&mut cpu, table_a, 1);
    assert_eq!(
        cpu.translated_address(0x10_0000, Access::Read).unwrap(),
        0x20_0000,
        "back on A: A's mapping, not B's"
    );
}

/// a VST1/VLD1 word straddling a page boundary must be translated per
/// page
#[test]
fn test_vst1_across_page_boundary_translates_each_page() {
    let mut cpu = make_cpu(
        &[
            0xF401_070F, // vst1.8 {d0}, [r1]
            0xF421_170F, // vld1.8 {d1}, [r1]
        ],
        0x60_0000,
    );
    let table: u32 = 0x1_0000;
    cpu.memory.write_word32(0x0000_0C02, table).unwrap(); // VA 0x000000 -> PA 0x000000
    cpu.memory.write_word32(0x0020_0C02, table + 4).unwrap(); // VA 0x100000 -> PA 0x200000
    cpu.memory.write_word32(0x0040_0C02, table + 8).unwrap(); // VA 0x200000 -> PA 0x400000
    cpu.memory.write_word32(0xCCCC_CCCC, 0x30_0000).unwrap(); // physically right after VA 0x1FFFFF
    cpu.cp15.write(15, 0, 2, 0, 0, table);
    cpu.cp15.write(15, 0, 3, 0, 0, 1);
    cpu.cp15.write(15, 0, 1, 0, 0, 1);
    cpu.registers[1] = 0x1F_FFFE;
    cpu.neon[0] = 0x1122_3344_5566_7788;

    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.memory.read_byte(0x2F_FFFE).unwrap(), 0x88);
    assert_eq!(cpu.memory.read_byte(0x2F_FFFF).unwrap(), 0x77);
    assert_eq!(
        cpu.memory.read_word32(0x40_0000).unwrap(),
        0x3344_5566,
        "the rest goes to the second page's own physical memory"
    );
    assert_eq!(
        cpu.memory.read_word32(0x30_0000).unwrap(),
        0xCCCC_CCCC,
        "nothing spills into the physically adjacent page"
    );

    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(
        cpu.neon[1], 0x1122_3344_5566_7788,
        "VLD1 reads back across the same boundary"
    );
}

/// a user process running a word this CPU can't execute gets the
/// Undefined Instruction exception, like real hardware, instead of
/// halting the whole emulator
#[test]
fn test_user_mode_unexecutable_instruction_takes_undefined_exception() {
    let mut cpu = default_cpu(&[0xF04F_2116]);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !0x1F) | Cpu::USER_MODE_BITS;
    let reported = Rc::new(RefCell::new(None::<(u32, u32)>));
    let captured = Rc::clone(&reported);
    cpu.user_undefined_instruction_handler = Some(Box::new(move |address, raw_word| {
        *captured.borrow_mut() = Some((address, raw_word));
    }));
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::UNDEFINED_MODE_BITS);
    assert_eq!(cpu.registers.pc(), 0x04);
    assert_eq!(
        cpu.registers.lr(),
        4,
        "LR_und = the instruction's address + 4 in ARM state"
    );
    assert_eq!(
        cpu.saved_program_status(Cpu::UNDEFINED_MODE_BITS).map(|v| v & 0x1F),
        Some(Cpu::USER_MODE_BITS)
    );
    let reported = reported.borrow();
    assert_eq!(reported.and_then(|(address, _)| Some(address)), Some(0));
    assert_eq!(
        reported.and_then(|(_, raw_word)| Some(raw_word)),
        Some(0xF04F_2116)
    );
}

/// the same word in a privileged mode still halts: the kernel hitting
/// it means a gap in this CPU, which must stay loud
#[test]
fn test_privileged_unexecutable_instruction_still_halts() {
    let mut cpu = default_cpu(&[0xF04F_2116]);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !0x1F) | Cpu::SVC_MODE_BITS;
    cpu.step();
    assert_eq!(
        cpu.last_error,
        Some(CpuError::UnsupportedInstruction {
            raw_word: 0xF04F_2116,
            address: 0
        })
    );
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::SVC_MODE_BITS);
}

/// Thumb state too: LR_und = the address + 2, and SPSR keeps T set so
/// the ios kernel sees a Thumb fault
#[test]
fn test_user_mode_undefined_thumb_instruction_takes_undefined_exception() {
    let hw: u16 = 0xDE00; // udf #0
    match ThumbDecoder::decode(hw, 0) {
        ThumbInstruction::Undefined { .. } | ThumbInstruction::Unsupported { .. } => {}
        other => panic!("expected 0xDE00 to be undefined/unsupported in Thumb, got {other:?}"),
    }
    let mut cpu = default_cpu(&[hw as u32]);
    cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !0x1F) | Cpu::USER_MODE_BITS;
    cpu.cpsr.set_thumb_state(true);
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value & 0x1F, Cpu::UNDEFINED_MODE_BITS);
    assert!(!cpu.cpsr.thumb_state(), "exception entry is in ARM state");
    assert_eq!(cpu.registers.lr(), 2);
    assert_eq!(
        cpu.saved_program_status(Cpu::UNDEFINED_MODE_BITS).map(|v| v & 0x20),
        Some(0x20)
    );
}
