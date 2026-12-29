//! Ported from `tests/swift/cpu/ThumbExecutionTests.swift`.
//!
//! Runs real Thumb instruction sequences through the full
//! fetch/decode/execute pipeline against a real `FlatPhysicalMemory`.

use brighton_cpu::armv7::*;
use brighton_memory::{FlatPhysicalMemory, MemoryBus};

fn make_thumb_cpu(program: &[u16], memory_size: usize) -> Cpu {
    let mut memory = FlatPhysicalMemory::new(memory_size, 0);
    for (index, halfword) in program.iter().enumerate() {
        memory
            .write_word16(*halfword, (index * 2) as u32)
            .unwrap();
    }
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.cpsr.set_thumb_state(true);
    // the VFP/NEON tests need the unit on (it resets disabled)
    cpu.fpexc = Cpu::FPEXC_ENABLE_BIT;
    cpu
}

fn thumb_cpu(program: &[u16]) -> Cpu {
    make_thumb_cpu(program, 256)
}

#[test]
fn thumb_apsr_round_trip_preserves_carry_and_processor_state() {
    let mut cpu = thumb_cpu(&[
        0xF3EF, 0x8500, // mrs r5, apsr
        0x2001, // movs r0, #1
        0xF385, 0x8800, // msr apsr_nzcvq, r5
        0xEB50, 0x0000, // adcs.w r0, r0, r0
    ]);
    cpu.cpsr.raw_value = 0x6805_0030;

    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[5], 0x6805_0000);
    cpu.step();
    assert!(!cpu.cpsr.zero());
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value, 0x6805_0030);
    cpu.step();
    assert_eq!(cpu.registers[0], 3);
}

#[test]
fn thumb_apsr_selective_write_does_not_change_other_fields() {
    let mut cpu = thumb_cpu(&[0xF385, 0x8400, 0xF385, 0x8800]);
    cpu.cpsr.raw_value = 0x6805_0030;
    cpu.registers[5] = u32::MAX;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value, 0x680F_0030);
    cpu.registers[5] = 0;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.cpsr.raw_value, 0x000F_0030);
}

#[test]
fn bx_from_arm_switches_to_thumb_and_executes_real_instruction() {
    // Entered the only way real ios code would: an ARM-state BX
    // whose target has bit 0 set. Confirms the interworking switch
    // itself, not just Thumb execution in isolation
    let mut memory = FlatPhysicalMemory::new(256, 0);
    memory.write_word32(0xE12F_FF10, 0).unwrap(); // BX r0
    memory.write_word16(0x2105, 8).unwrap(); // movs r1, #5 (Thumb, at address 8)

    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.load_initial_registers([9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // r0 = 9: target 8, bit0 set.

    cpu.step(); // BX r0
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.thumb_state());
    assert_eq!(cpu.registers.pc(), 8);

    cpu.step(); // movs r1, #5, now genuinely fetched/decoded/executed as Thumb.
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 5);
}

#[test]
fn it_block_executes_instruction_when_condition_holds() {
    let mut cpu = thumb_cpu(&[
        0x2000, // movs r0, #0   (sets Z)
        0xbf08, // it eq
        0x2107, // moveq r1, #7
    ]);
    for _ in 0..3 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 7);
}

#[test]
fn it_block_skips_instruction_when_condition_fails() {
    let mut cpu = thumb_cpu(&[
        0x2001, // movs r0, #1   (clears Z)
        0xbf08, // it eq
        0x2107, // moveq r1, #7 -- must NOT execute
    ]);
    for _ in 0..3 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0);
}

#[test]
fn push_then_pop_round_trips_registers() {
    let mut cpu = make_thumb_cpu(
        &[
            0x2404, // movs r4, #4
            0x2505, // movs r5, #5
            0xb430, // push {r4, r5}
            0x2400, // movs r4, #0   -- clobber before reloading
            0x2500, // movs r5, #0   -- clobber before reloading
            0xbc30, // pop {r4, r5}
        ],
        256,
    );
    cpu.registers.set_sp(128);
    for _ in 0..6 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 4);
    assert_eq!(cpu.registers[5], 5);
    assert_eq!(cpu.registers.sp(), 128);
}

#[test]
fn bl_branches_and_sets_lr_with_thumb_bit() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf000, 0xf802, // bl +4 (from address 0 to address 8)
            0x0000, 0x0000, // padding at addresses 4 and 6 (never executed)
            0x2209, // movs r2, #9 (at address 8, the bl target)
        ],
        256,
    );
    cpu.step(); // bl
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 8);
    assert_eq!(cpu.registers.lr(), 5); // instruction-after-bl address (4), with the Thumb bit set

    cpu.step(); // movs r2, #9 at the bl target
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 9);
}

#[test]
fn movw_then_movt_builds_full_constant() {
    let mut cpu = thumb_cpu(&[
        0xf649, 0x6464, // movw r4, #0x9e64, real word from the actual kernel
        0xf2c0, 0x0404, // movt r4, #4, real word from the actual kernel
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 0x0004_9E64);
}

#[test]
fn bic_modified_immediate_clears_bit() {
    let mut cpu = thumb_cpu(&[
        0x21FF, // movs r1, #0xFF
        0xf021, 0x0101, // bic r1, r1, #1, real word from the actual kernel
    ]);
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xFE);
}

#[test]
fn add_w_modified_immediate_computes_real_kernel_constant() {
    // add.w r0, r4, #0x120, real word from the actual kernel,
    // independently confirming the ThumbExpandImm rotate-case math
    // at the CPU level, not just via the decoder unit test
    let mut cpu = thumb_cpu(&[0xf504, 0x7090]);
    cpu.registers[4] = 0x8000_0000;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x8000_0120);
}

#[test]
fn lsls_wide_register_sets_flags_and_plain_form_keeps_them() {
    // lsls.w r2, r5, r2, then lsl.w r3, r5, r2 with the flags of the first
    let mut cpu = thumb_cpu(&[0xFA15, 0xF202, 0xFA05, 0xF302]);
    cpu.registers[5] = 0x8000_0001;
    cpu.registers[2] = 1;
    cpu.cpsr.set_zero(true);
    cpu.step();
    assert_eq!(cpu.registers[2], 2);
    assert!(cpu.cpsr.carry(), "bit 31 shifted out");
    assert!(!cpu.cpsr.zero());
    assert!(!cpu.cpsr.negative());
    cpu.registers[2] = 32;
    cpu.step();
    assert_eq!(cpu.registers[3], 0);
    assert!(cpu.cpsr.carry(), "the plain form leaves C");
    assert!(!cpu.cpsr.zero(), "and Z");
}

#[test]
fn lsr_by_immediate_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0x0A00, // lsr r0, r0, #8, real word from the actual kernel
    ]);
    cpu.registers[0] = 0xABCD_1234;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x00AB_CD12);
}

#[test]
fn asr_by_zero_immediate_means_shift_by_thirty_two() {
    let mut cpu = thumb_cpu(&[
        0x1023, // asr r3, r4, #0 (encoded 0 means #32, same convention as ARM state)
    ]);
    cpu.registers[4] = 0x8000_0000; // negative
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 0xFFFF_FFFF); // sign-filled
    assert!(cpu.cpsr.carry()); // bit 31 shifted out last
}

#[test]
fn strh_then_ldrh_round_trips_only_the_low_halfword() {
    let mut cpu = thumb_cpu(&[
        0x8091, // strh r1, [r2, #4]
        0x8890, // ldrh r0, [r2, #4]
    ]);
    cpu.registers[1] = 0xAABB_CCDD;
    cpu.registers[2] = 0;
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xCCDD);
}

#[test]
fn ldrh_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0x8D60, // ldrh r0, [r4, #42], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[4] = 0;
    cpu.memory.write_word16(0xBEEF, 42).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xBEEF);
}

#[test]
fn strb_then_ldrb_round_trips_only_the_low_byte() {
    let mut cpu = thumb_cpu(&[
        0xF886, 0x0064, // strb r0, [r6, #0x64], real word from the actual kernel
        0xF896, 0x1064, // ldrb r1, [r6, #0x64]
    ]);
    cpu.registers[0] = 0xAABB_CCDD;
    cpu.registers[6] = 0;
    cpu.step();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xDD);
}

#[test]
fn mrc_round_trips_through_cp15_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xee1d, 0x0f90, // mrc p15, #0, r0, c13, c0, #4, real word from the actual kernel
    ]);
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0); // never-written CP15 register reads as 0
    assert_eq!(cpu.cp15.read(15, 0, 13, 0, 4), 0);
}

#[test]
fn beq_w_branches_when_zero_flag_set() {
    let mut cpu = thumb_cpu(&[
        0x2000, // movs r0, #0   (sets Z)
        0xf000, 0x8001, // beq.w +2 (real word shape from the actual kernel, retargeted for this small test buffer)
        0x2101, // movs r1, #1 -- must NOT execute
    ]);
    cpu.step(); // movs r0, #0
    cpu.step(); // beq.w -- branches since Z is set

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 8); // instrAddr(2) + 4 + offset(2) == 8, landing past the "must not execute" word
}

#[test]
fn beq_w_skipped_when_zero_flag_clear() {
    let mut cpu = thumb_cpu(&[
        0x2001, // movs r0, #1   (clears Z)
        0xf000, 0x8001, // beq.w +2
        0x2101, // movs r1, #1 -- must execute since the branch is not taken
    ]);
    for _ in 0..3 {
        cpu.step();
    }

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 1);
}

#[test]
fn ldmia_loads_registers_and_skips_writeback_when_base_in_list_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xce4c, // ldm r6, {r2, r3, r6}, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[6] = 100;
    cpu.memory.write_word32(0x1111_1111, 100).unwrap();
    cpu.memory.write_word32(0x2222_2222, 104).unwrap();
    cpu.memory.write_word32(0x3333_3333, 108).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0x1111_1111);
    assert_eq!(cpu.registers[3], 0x2222_2222);
    // r6 (the base) is both loaded from the list and used as the
    // base -- no separate writeback, so it ends up with the
    // loaded value, not the incremented base address
    assert_eq!(cpu.registers[6], 0x3333_3333);
}

#[test]
fn push_w_db_direction_stores_below_original_sp() {
    let mut cpu = make_thumb_cpu(
        &[
            0xe92d, 0x0d00, // push.w {r8, sl, fp}, real word from the actual kernel
        ],
        256,
    );
    cpu.registers.set_sp(100);
    cpu.registers[8] = 0x8888_8888;
    cpu.registers[10] = 0xAAAA_AAAA;
    cpu.registers[11] = 0xBBBB_BBBB;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.sp(), 88); // 100 - 3*4
    assert_eq!(cpu.memory.read_word32(88).unwrap(), 0x8888_8888); // r8, lowest register, lowest address
    assert_eq!(cpu.memory.read_word32(92).unwrap(), 0xAAAA_AAAA); // r10
    assert_eq!(cpu.memory.read_word32(96).unwrap(), 0xBBBB_BBBB); // r11
}

#[test]
fn stm_w_stores_registers_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xe881, 0x0009, // stm.w r1, {r0, r3}, real word from the actual kernel
            0xF8D1, 0x2000, // ldr.w r2, [r1]       -- readback of the first stored word
            0xF8D1, 0x4004, // ldr.w r4, [r1, #4]   -- readback of the second stored word
        ],
        256,
    );
    cpu.registers[0] = 0x1111_1111;
    cpu.registers[3] = 0x3333_3333;
    cpu.registers[1] = 64;
    for _ in 0..3 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 3 instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[2], 0x1111_1111); // r0, the lowest-numbered register, at the lowest address
    assert_eq!(cpu.registers[4], 0x3333_3333); // r3 immediately after
    assert_eq!(cpu.registers[1], 64, "stm.w without '!' must not write back the base");
}

#[test]
fn uxtb_zero_extends_low_byte() {
    let mut cpu = thumb_cpu(&[
        0xb2c0, // uxtb r0, r0, real word from the actual kernel
    ]);
    cpu.registers[0] = 0xAABB_CCDD;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xDD);
}

#[test]
fn sxtb_sign_extends_negative_byte() {
    let mut cpu = thumb_cpu(&[
        0xb241, // sxtb r1, r0
    ]);
    cpu.registers[0] = 0x0000_00FF; // low byte 0xFF: negative as a signed byte
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xFFFF_FFFF);
}

#[test]
fn cbz_branches_when_register_is_zero() {
    let mut cpu = thumb_cpu(&[
        0x2000, // movs r0, #0
        0xb130, // cbz r0, <offset> (real word from the actual kernel)
        0x2107, // movs r1, #7 -- must NOT execute
    ]);
    cpu.step(); // movs r0, #0
    cpu.step(); // cbz -- branches

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // cbz is at byte address 2; target = 2 + 4 + 12 (this word's
    // encoded offset) = 0x12
    assert_eq!(cpu.registers.pc(), 0x12);
}

#[test]
fn real_kernel_prologue_instructions_run_without_halting() {
    // the actual opening instruction sequence of the real kernel's
    // struct-initializer function at 0x802b8268 (see
    // `ThumbDecoder`'s doc comment), confirms the pieces work
    // together, not just each in isolation. Only the pure
    // register/memory-independent prefix is included (the tail
    // reads/writes through pointers this small test buffer doesn't
    // back)
    let mut cpu = make_thumb_cpu(
        &[
            0xb5f0, // push {r4,r5,r6,r7,lr}
            0xf649, 0x6464, // movw r4, #0x9e64
            0x2600, // movs r6, #0
            0xf2c0, 0x0404, // movt r4, #4
        ],
        4096,
    );
    cpu.registers.set_sp(256);

    for _ in 0..4 {
        cpu.step();
    }

    assert!(
        cpu.last_error.is_none(),
        "Expected all 4 real kernel instructions to run; halted with {:?}",
        cpu.last_error
    );
    assert_eq!(cpu.registers[4], 0x0004_9E64);
    assert_eq!(cpu.registers[6], 0);
    assert_eq!(cpu.registers.sp(), 256 - 20); // 5 registers pushed
}

#[test]
fn ldr_w_register_offset_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf855, 0x3030, // ldr.w r3, [r5, r0, lsl #3], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[5] = 0;
    cpu.registers[0] = 2; // offset = r0 << 3 = 16
    cpu.memory.write_word32(0xC0FF_EE00, 16).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[3], 0xC0FF_EE00);
}

/// Traced back from a real mid-boot halt (`unsupportedInstruction` at
/// 0x80033a44 ...) ... All 5 real words are from the actual kernel at
/// 0x80033336
#[test]
fn and_inside_it_block_does_not_clobber_flags_real_kernel_words() {
    let mut cpu = make_thumb_cpu(
        &[
            0x2900, // cmp r1, #0
            0xbf1f, // itttt ne
            0xf8db, 0x0000, // ldrne.w r0, [fp]  (fp == r11)
            0x3801, // subne r0, #1
            0x4030, // andne r0, r6
            0xeb01, 0x0080, // addne.w r0, r1, r0, lsl #2
        ],
        256,
    );
    cpu.registers[1] = 0xC058_C000; // non-zero: NE holds throughout
    cpu.registers[6] = 0;
    cpu.registers[11] = 64; // fp
    cpu.memory.write_word32(0x200, 64).unwrap();

    for _ in 0..6 {
        cpu.step();
        assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    }

    // ldrne: r0 = 0x200; subne: r0 = 0x1ff; andne: r0 = 0x1ff & r6(0) = 0,
    // and must NOT touch Z; addne.w: r0 = r1 + (r0 << 2) = 0xC058C000 + 0 = 0xC058C000
    assert_eq!(cpu.registers[0], 0xC058_C000);
}

#[test]
fn vmov_i32_q_register_immediate_zero_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xefc0, 0x0050, // vmov.i32 q8, #0, real word from the actual kernel
        ],
        256,
    );
    cpu.neon[16] = 0xFFFF_FFFF_FFFF_FFFF;
    cpu.neon[17] = 0xFFFF_FFFF_FFFF_FFFF;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0); // D16 (low half of Q8)
    assert_eq!(cpu.neon[17], 0); // D17 (high half of Q8)
}

#[test]
fn vmov_i32_q_register_immediate_nonzero_replicates_across_lanes() {
    let mut cpu = make_thumb_cpu(
        &[
            0xefc0, 0x0051, // vmov.i32 q8, #1 (hw1 bit0 flipped from the real word)
        ],
        256,
    );
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0x0000_0001_0000_0001);
    assert_eq!(cpu.neon[17], 0x0000_0001_0000_0001);
}

#[test]
fn vstmia_double_register_list_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xecc2, 0x0b04, // vstmia r2, {d16, d17}, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[2] = 32;
    cpu.neon[16] = 0x1111_1111_2222_2222;
    cpu.neon[17] = 0x3333_3333_4444_4444;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.memory.read_word32(32).unwrap(), 0x2222_2222); // D16 low word
    assert_eq!(cpu.memory.read_word32(36).unwrap(), 0x1111_1111); // D16 high word
    assert_eq!(cpu.memory.read_word32(40).unwrap(), 0x4444_4444); // D17 low word
    assert_eq!(cpu.memory.read_word32(44).unwrap(), 0x3333_3333); // D17 high word
    assert_eq!(cpu.registers[2], 32); // no writeback in this real word
}

#[test]
fn smmul_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xfb50, 0xf001, // smmul r0, r0, r1, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[0] = 0x8000_0000; // -2^31
    cpu.registers[1] = 2;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // (-2^31 * 2) = -2^32; top 32 bits of the 64-bit result = -1
    assert_eq!(cpu.registers[0], 0xFFFF_FFFF);
}

#[test]
fn pkhbt_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xeac1, 0x0000, // pkhbt r0, r1, r0, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 0x1111_2222;
    cpu.registers[0] = 0x3333_4444;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // Rd[31:16] = Rm[31:16] (no shift), Rd[15:0] = Rn[15:0]
    assert_eq!(cpu.registers[0], 0x3333_2222);
}

#[test]
fn rbit_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xfa91, 0xf0a1, // rbit r0, r1, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 0x0000_0001;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x8000_0000);
}

#[test]
fn mls_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xfb01, 0x3010, // mls r0, r1, r0, r3, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 5;
    cpu.registers[0] = 3;
    cpu.registers[3] = 100;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // r0 = ra(100) - rn(5)*rm(3, the OLD r0) = 100 - 15 = 85
    assert_eq!(cpu.registers[0], 85);
}

#[test]
fn rev_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xba00, // rev r0, r0, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[0] = 0x1122_3344;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x4433_2211);
}

#[test]
fn rev16() {
    let mut cpu = make_thumb_cpu(
        &[
            0xba40, // rev16 r0, r0 (base word with bit6 set)
        ],
        256,
    );
    cpu.registers[0] = 0x1122_3344;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x2211_4433);
}

#[test]
fn ldr_pc_relative_wide_at_unaligned_address_real_kernel_word() {
    let mut memory = FlatPhysicalMemory::new(0x200, 0);
    memory.write_word16(0xf8df, 2).unwrap(); // ldr.w r8, [pc, #0x158] — real word from the actual kernel, at 0x8023083e
    memory.write_word16(0x8158, 4).unwrap(); // second halfword of the same instruction
    // Correct literal address: Align(2+4,4) + 0x158 == 4 + 0x158 == 0x15c.
    // The pre-fix bug would instead read from the unaligned (2+4) +
    // 0x158 == 0x15e, landing 2 bytes into this word plus 2 bytes of
    // whatever follows it, never equal to the correct value below
    memory.write_word32(0xC0FF_EE00, 0x15c).unwrap();

    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.cpsr.set_thumb_state(true);
    cpu.registers.set_pc(2);

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[8], 0xC0FF_EE00);
}

#[test]
fn strh_w_register_offset_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf821, 0x2023, // strh.w r2, [r1, r3, lsl #2], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 0;
    cpu.registers[3] = 2; // offset = r3 << 2 = 8
    cpu.registers[2] = 0xC0FF_EE55;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.memory.read_word16(8).unwrap(), 0xEE55);
}

#[test]
fn sub_w_shifted_register_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xeba3, 0x0109, // sub.w r1, r3, sb (r9), real word from the actual kernel
    ]);
    cpu.registers[3] = 100;
    cpu.registers[9] = 30;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 70);
}

#[test]
fn ldrsb_sign_extends_negative_byte_real_kernel_word_and_writes_back() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf915, 0x0f01, // ldrsb r0, [r5, #1]!, real word from the actual kernel
        ],
        256,
    );
    cpu.registers[5] = 10;
    cpu.memory.write_byte(0xFF, 11).unwrap(); // -1 as a signed byte.
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xFFFF_FFFF);
    assert_eq!(cpu.registers[5], 11); // pre-indexed with writeback.
}

#[test]
fn ldrsb_w_register_offset_sign_extends_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf911, 0x8000, // ldrsb.w r8, [r1, r0], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 10;
    cpu.registers[0] = 5;
    cpu.memory.write_byte(0xFF, 15).unwrap(); // -1 as a signed byte.
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[8], 0xFFFF_FFFF);
}

#[test]
fn ldrsh_wide_sign_extends_negative_halfword_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf9b6, 0x2000, // ldrsh.w r2, [r6], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[6] = 10;
    cpu.memory.write_word16(0xFFFE, 10).unwrap(); // -2 as a signed halfword.
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0xFFFF_FFFE);
}

#[test]
fn ldrh_wide_loads_halfword_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0xf8b8, 0x1000, // ldrh.w r1, [r8], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[8] = 10;
    cpu.memory.write_word16(0xBEEF, 10).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xBEEF);
}

#[test]
fn subs_immediate3_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0x1f3c, // subs r4, r7, #4, real word from the actual kernel
    ]);
    cpu.registers[7] = 10;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 6);
    assert!(!cpu.cpsr.zero());
    assert!(cpu.cpsr.carry()); // No borrow.
}

#[test]
fn adds_register_format2() {
    let mut cpu = thumb_cpu(&[
        0x1888, // adds r0, r1, r2 (format 2, register)
    ]);
    cpu.registers[1] = 5;
    cpu.registers[2] = 3;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 8);
}

#[test]
fn ldrb_register_offset_real_kernel_word() {
    let mut cpu = make_thumb_cpu(
        &[
            0x5c08, // ldrb r0, [r1, r0], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 10;
    cpu.registers[0] = 5;
    cpu.memory.write_byte(0xAB, 15).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xAB);
}

#[test]
fn ldrsh_register_offset_sign_extends() {
    let mut cpu = make_thumb_cpu(
        &[
            0x5f1a, // ldrsh r2, [r3, r4]
        ],
        256,
    );
    cpu.registers[3] = 10;
    cpu.registers[4] = 4;
    cpu.memory.write_word16(0x8000, 14).unwrap(); // -32768 as a signed halfword.
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 0xFFFF_8000);
}

#[test]
fn tbh_real_kernel_word_branches_through_jump_table() {
    let mut cpu = make_thumb_cpu(
        &[
            0xe8df, 0xf011, // tbh [pc, r1, lsl #1], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[1] = 2; // index 2 into the halfword table.
    // Table follows the instruction at Align(instructionAddress+4, 4) == 4;
    // entry 2 is at 4 + 2*2 == 8
    cpu.memory.write_word16(5, 8).unwrap();
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 14); // (0 + 4) + 5*2
}

#[test]
fn tbb_at_unaligned_address_reads_table_right_after_instruction_real_kernel_word() {
    let mut memory = FlatPhysicalMemory::new(256, 0);
    memory.write_word16(0xe8df, 2).unwrap(); // tbb [pc, r1] — real word from the actual kernel, at 0x80090232
    memory.write_word16(0xf001, 4).unwrap(); // second halfword of the same instruction
    memory.write_word16(0xCC03, 6).unwrap(); // table[0] = 3 (low byte) right after the instruction; high byte (0xCC) is unused filler

    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.cpsr.set_thumb_state(true);
    cpu.registers.set_pc(2);
    cpu.registers[1] = 0; // index 0

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // Correct: base = instructionAddress(2) + 4 == 6 (no extra
    // word-alignment), table[0] == 3, target = 6 + 2*3 == 12.
    assert_eq!(cpu.registers.pc(), 12);
}

#[test]
fn umull_real_kernel_word_computes_64bit_product() {
    let mut cpu = thumb_cpu(&[
        0xfba0, 0x5203, // umull r5, r2, r0, r3, real word from the actual kernel
    ]);
    cpu.registers[0] = 0xFFFF_FFFF;
    cpu.registers[3] = 2;
    cpu.step();

    // 0xFFFFFFFF * 2 = 0x1_FFFFFFFE
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[5], 0xFFFF_FFFE); // RdLo
    assert_eq!(cpu.registers[2], 1); // RdHi
}

#[test]
fn smull_real_kernel_word_computes_signed_64bit_product() {
    let mut cpu = thumb_cpu(&[
        0xfb80, 0x100b, // smull r1, r0, r0, fp, real word from the actual kernel
    ]);
    cpu.registers[0] = (-5i32) as u32; // 0xFFFFFFFB
    cpu.registers[11] = 3;
    cpu.step();

    // -5 * 3 = -15 = 0xFFFFFFFF_FFFFFFF1
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xFFFF_FFF1); // RdLo
    assert_eq!(cpu.registers[0], 0xFFFF_FFFF); // RdHi
}

#[test]
fn mul_wide_real_kernel_word_computes_product() {
    let mut cpu = thumb_cpu(&[
        0xfb00, 0xf102, // mul r1, r0, r2, real word from the actual kernel
    ]);
    cpu.registers[0] = 6;
    cpu.registers[2] = 7;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 42);
}

#[test]
fn mla_real_kernel_word_multiplies_and_accumulates() {
    let mut cpu = thumb_cpu(&[
        0xfb01, 0x2403, // mla r4, r1, r3, r2, real word from the actual kernel
    ]);
    cpu.registers[1] = 6;
    cpu.registers[3] = 7;
    cpu.registers[2] = 100;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[4], 142); // 6*7 + 100
}

#[test]
fn strd_real_kernel_word_stores_consecutive_words() {
    let mut cpu = make_thumb_cpu(
        &[
            0xe9c8, 0x0100, // strd r0, r1, [r8], real word from the actual kernel
        ],
        256,
    );
    cpu.registers[8] = 16;
    cpu.registers[0] = 0x1111_1111;
    cpu.registers[1] = 0x2222_2222;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.memory.read_word32(16).unwrap(), 0x1111_1111);
    assert_eq!(cpu.memory.read_word32(20).unwrap(), 0x2222_2222);
    assert_eq!(cpu.registers[8], 16); // No writeback.
}

#[test]
fn ubfx_extracts_bit_field_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xf3c0, 0x0040, // ubfx r0, r0, #1, #1, real word from the actual kernel
    ]);
    cpu.registers[0] = 0b110; // bit 1 set
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 1);
}

#[test]
fn ldr_pc_relative_loads_from_aligned_literal_pool() {
    // ldr r0, [pc, #0x24], real word from the actual kernel, the
    // instruction that halted execution before format 6 was decoded
    // at all. At address 0: base = Align(0+4,4) = 4, so the literal
    // lives at 4 + 0x24 = 0x28
    let mut cpu = thumb_cpu(&[0x4809]);
    cpu.memory.write_word32(0xDEAD_BEEF, 0x28).unwrap();

    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0xDEAD_BEEF);
}

#[test]
fn sbfx_sign_extends_bit_field_real_kernel_word() {
    // sbfx r5, r5, #0, #1, real word from the actual kernel, the
    // instruction that halted execution before SBFX was decoded at
    // all. Extracting a single set bit sign-extends it to all 1s,
    // not just 1, the whole point of `S` vs `U`BFX
    let mut cpu = thumb_cpu(&[
        0xf345, 0x0500, // sbfx r5, r5, #0, #1, real word from the actual kernel
    ]);
    cpu.registers[5] = 0b1; // bit 0 set
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[5], 0xFFFF_FFFF);
}

#[test]
fn sbfx_extracts_zero_bit_as_zero() {
    let mut cpu = thumb_cpu(&[
        0xf345, 0x0500, // sbfx r5, r5, #0, #1, real word from the actual kernel
    ]);
    cpu.registers[5] = 0b10; // bit 0 clear, bit 1 set (outside the extracted field)
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[5], 0);
}

#[test]
fn bfc_clears_bit_field_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xf36f, 0x000b, // bfc r0, #0, #0xc, real word from the actual kernel
    ]);
    cpu.registers[0] = 0xFFFF_FFFF;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // Low 12 bits cleared to zero, rest of r0 untouched
    assert_eq!(cpu.registers[0], 0xFFFF_F000);
}

#[test]
fn clz_wide_counts_leading_zeros_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xfab5, 0xf185, // clz r1, r5, real word from the actual kernel
    ]);
    cpu.registers[5] = 0x0000_0010; // bit 4 set: 27 leading zeros
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 27);
}

#[test]
fn lsl_register_wide_shifts_by_register_amount_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xfa05, 0xf202, // lsl.w r2, r5, r2, real word from the actual kernel
    ]);
    cpu.registers[5] = 1;
    cpu.registers[2] = 4;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[2], 16); // 1 << 4
}

#[test]
fn ror_register_wide_rotates_by_register_amount_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xfa62, 0xf101, // ror.w r1, r2, r1, real word from the actual kernel
    ]);
    cpu.registers[2] = 0x0000_0001;
    cpu.registers[1] = 4;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0x1000_0000); // ROR(1, #4)
}

#[test]
fn uxtb_wide_zero_extends_high_register_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xfa5f, 0xf18a, // uxtb.w r1, r10, real word from the actual kernel
    ]);
    cpu.registers[10] = 0xAABB_CCDD;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0xDD);
}

#[test]
fn uxtb16_extracts_and_zero_extends_two_bytes_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xfa3f, 0xf383, // uxtb16 r3, r3, real word from the actual kernel
    ]);
    cpu.registers[3] = 0xAABB_CCDD;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // byte0 (0xDD) -> low halfword, byte2 (0xBB) -> high halfword
    assert_eq!(cpu.registers[3], 0x00BB_00DD);
}

#[test]
fn uxth_wide_zero_extends_high_register_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xfa1f, 0xf88b, // uxth.w r8, fp, real word from the actual kernel
    ]);
    cpu.registers[11] = 0xAABB_CCDD;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[8], 0xCCDD);
}

#[test]
fn dsb_is_a_no_op_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xf3bf, 0x8f4f, // dsb sy, real word from the actual kernel
    ]);
    cpu.registers[0] = 42;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 42); // Nothing should change.
}

#[test]
fn mvn_immediate_negates_modified_immediate_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xf06f, 0x4570, // mvn r5, #0xf0000000, real word from the actual kernel
    ]);
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[5], 0x0FFF_FFFF);
}

#[test]
fn mov_pc_from_hi_register_stays_in_thumb_even_with_target_bit0_clear() {
    // mov pc, r5 -- real word from the actual kernel at 0x80020110,
    // part of an ordinary compiled switch-statement jump table
    // (adr.w r2,#table / add.w r5,r2,r6,lsl#2 / mov pc,r5, indexing
    // into a table of b.w slots). Confirms the real-architecture
    // fix: a hi-register MOV/ADD into PC, unlike BX, does NOT
    // interwork -- it must stay in Thumb even though the jump
    // table's own address (and so every slot address) isn't
    // 4-byte aligned and has bit 0 clear
    let mut cpu = thumb_cpu(&[
        0x46af, // mov pc, r5
    ]);
    cpu.registers[5] = 0x80020112; // even address, bit 0 clear
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(
        cpu.cpsr.thumb_state(),
        "A hi-register MOV/ADD to PC must not interwork -- it stays in whatever state it was already in"
    );
    assert_eq!(cpu.registers.pc(), 0x80020112);
}

#[test]
fn adr_computes_pc_relative_address_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xf20f, 0x0216, // addw r2, pc, #0x16 (ADR), real word from the actual kernel, at address 0
    ]);
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    // Align(PC, 4) + imm12 = Align(0 + 4, 4) + 0x16 = 4 + 22 = 26
    assert_eq!(cpu.registers[2], 26);
}

#[test]
fn addw_adds_plain_immediate_real_kernel_word() {
    let mut cpu = thumb_cpu(&[
        0xf204, 0x40d4, // addw r0, r4, #0x4d4, real word from the actual kernel
    ]);
    cpu.registers[4] = 100;
    cpu.step();

    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 100 + 0x4D4);
}

/// `uxtab r1, r5, r1`, the real kernel word at 0x800940F6 that halted
/// boot before the accumulating extend forms were decoded
#[test]
fn uxtab_adds_zero_extended_byte_to_rn() {
    let mut cpu = thumb_cpu(&[0xFA55, 0xF181]);
    cpu.registers[1] = 0xDEAD_BEF0;
    cpu.registers[5] = 0x1000;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 0x1000 + 0xF0);
}

/// `uxtb.w r0, r1, ror #8`, a nonzero rotation, which the decoder
/// used to reject by requiring hw1 bits[7:4] == 1000 exactly
#[test]
fn uxtb_wide_honors_rotation() {
    let mut cpu = thumb_cpu(&[0xFA5F, 0xF091]);
    cpu.registers[1] = 0x1234_5678;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 0x56);
}

/// `sxtah r1, r4, r2, ror #16`: sign-extends the rotated low halfword
#[test]
fn sxtah_sign_extends_rotated_halfword_and_adds() {
    let mut cpu = thumb_cpu(&[0xFA04, 0xF1A2]);
    cpu.registers[2] = 0xFFFE_0000; // after ror #16: low halfword 0xFFFE (-2)
    cpu.registers[4] = 10;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[1], 8);
}

/// `uxtab16`/`sxtab16 r3, r2, r4`: bytes 0 and 2 extended to 16 bits
/// and added to each halfword of Rn separately, wrapping per lane
#[test]
fn dual_lane_extend_and_add() {
    let mut unsigned_cpu = thumb_cpu(&[0xFA32, 0xF384]);
    unsigned_cpu.registers[2] = 0x0001_FFFF;
    unsigned_cpu.registers[4] = 0x0080_0002;
    unsigned_cpu.step();
    assert!(unsigned_cpu.last_error.is_none(), "{:?}", unsigned_cpu.last_error);
    assert_eq!(unsigned_cpu.registers[3], 0x0081_0001);

    let mut signed_cpu = thumb_cpu(&[0xFA22, 0xF384]);
    signed_cpu.registers[2] = 0x0001_FFFF;
    signed_cpu.registers[4] = 0x0080_0002;
    signed_cpu.step();
    assert!(signed_cpu.last_error.is_none(), "{:?}", signed_cpu.last_error);
    assert_eq!(signed_cpu.registers[3], 0xFF81_0001);
}

/// `vmov.i32 d16, #0`, the real kernel word in `IOService::addPowerChild`
/// that halted boot, decoded through the shared ARM-form NEON path
#[test]
fn thumb_neon_move_immediate_d_register() {
    let mut cpu = thumb_cpu(&[0xEFC0, 0x0010]);
    cpu.neon[16] = 0xDEAD_BEEF_DEAD_BEEF;
    cpu.neon[17] = 0x1234;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[16], 0);
    assert_eq!(cpu.neon[17], 0x1234, "D form must not touch the next register");
}

/// `vmov.i32 q8, #0` (the Q form the old Thumb-only path handled) and
/// `vmov.i8 d0, #0xff` with U=1, the `0xFF` prefix used to alias onto
/// `0xFB` (long multiply)
#[test]
fn thumb_neon_q_form_and_u_equals_one_prefix() {
    let mut q = thumb_cpu(&[0xEFC0, 0x0050]);
    q.neon[16] = 1;
    q.neon[17] = 2;
    q.step();
    assert!(q.last_error.is_none(), "{:?}", q.last_error);
    assert_eq!(q.neon[16], 0);
    assert_eq!(q.neon[17], 0);

    let mut u = thumb_cpu(&[0xFF87, 0x0E1F]);
    u.step();
    assert!(u.last_error.is_none(), "{:?}", u.last_error);
    assert_eq!(u.neon[0], 0xFFFF_FFFF_FFFF_FFFF);
}

/// `vstr d16, [sp, #8]`, the real kernel word in
/// `IOService::addPowerChild` that halted boot next
#[test]
fn thumb_vstr_stores_double_at_offset() {
    let mut cpu = thumb_cpu(&[0xEDCD, 0x0B02]);
    cpu.registers.set_sp(0x80);
    cpu.neon[16] = 0x1122_3344_5566_7788;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.memory.read_word32(0x88).unwrap(), 0x5566_7788);
    assert_eq!(cpu.memory.read_word32(0x8C).unwrap(), 0x1122_3344);
    assert_eq!(cpu.registers.sp(), 0x80, "VSTR never writes back");
}

/// `vldr d0, [pc, #8]` in Thumb: the base is Align(instruction + 4, 4),
/// not ARM's instruction + 8, even though it decodes via its ARM form
#[test]
fn thumb_vldr_literal_uses_thumb_pc() {
    let mut cpu = thumb_cpu(&[0x0000, 0xED9F, 0x0B02]);
    cpu.registers.set_pc(2); // the VLDR sits at 2: base = Align(6, 4) = 4, address = 12
    cpu.memory.write_word32(0xAAAA_0001, 12).unwrap();
    cpu.memory.write_word32(0xBBBB_0002, 16).unwrap();
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.neon[0], 0xBBBB_0002_AAAA_0001);
}

/// an IRQ taken right after `IT` (inside the block) must save ITSTATE
/// in SPSR and restore it on `SUBS PC, LR, #4`, so the rest of the
/// block still runs under its conditions, here Z is clear, so only
/// the `movne` may write r0
#[test]
fn interrupt_inside_it_block_preserves_it_state() {
    let mut memory = FlatPhysicalMemory::new(0x200, 0);
    memory.write_word32(0xE25E_F004, 0x18).unwrap(); // IRQ vector: subs pc, lr, #4 (ARM)
    memory.write_word16(0xBF0C, 0x100).unwrap(); // ite eq
    memory.write_word16(0x2001, 0x102).unwrap(); // moveq r0, #1
    memory.write_word16(0x2002, 0x104).unwrap(); // movne r0, #2
    let mut cpu = Cpu::new(Box::new(memory));
    cpu.reset();
    cpu.cpsr.set_thumb_state(true);
    cpu.cpsr.set_irq_disabled(false);
    cpu.cpsr.set_zero(false);
    cpu.registers.set_pc(0x100);
    cpu.registers[0] = 0xFF;

    cpu.run_max_units(1); // ite eq
    assert_ne!(cpu.it_state, 0);
    cpu.irq_asserted = true;
    cpu.run_max_units(1); // IRQ taken, then the handler's subs pc, lr, #4 runs
    cpu.irq_asserted = false;
    assert_eq!(cpu.registers.pc(), 0x102, "should return to the interrupted IT block");
    assert!(cpu.cpsr.thumb_state());
    assert_ne!(cpu.it_state, 0, "ITSTATE must come back from SPSR");

    cpu.run_max_units(2);
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers[0], 2);
    assert_eq!(cpu.it_state, 0);
}

/// the real `ipc_kobject_destroy` dispatch at 0x8001a6c2: `cmp r1, #0x1c;
/// it eq; beq.w mach_destroy_memory_entry`. The T4 `B.W` must obey the IT
/// condition, ignoring it sent every destroyed port down the named-
/// memory-entry path and panicked the kernel (kotype 1 != 0x1c)
#[test]
fn wide_branch_inside_it_block_obeys_it_condition() {
    fn run(r1: u32) -> u32 {
        let base: u32 = 0x8001_a6c2;
        let mut memory = FlatPhysicalMemory::new(0x10_0000, 0x8000_0000);
        for (offset, halfword) in [0x291Cu16, 0xBF08, 0xF054, 0xBEC9].iter().enumerate() {
            memory
                .write_word16(*halfword, base + (offset * 2) as u32)
                .unwrap();
        }
        let mut cpu = Cpu::new(Box::new(memory));
        cpu.reset();
        cpu.cpsr.set_thumb_state(true);
        cpu.registers.set_pc(base);
        cpu.registers[1] = r1;
        cpu.run_max_units(3);
        assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
        cpu.registers.pc()
    }
    assert_eq!(run(1), 0x8001_a6ca, "kotype 1: must fall through");
    assert_eq!(run(0x1C), 0x8006_f45c, "kotype 0x1c: must branch");
}

/// `tst.w r3, #0xf00` (real kernel word): a rotated modified immediate,
/// so C becomes bit 31 of the constant (0), not left unchanged
#[test]
fn thumb2_logical_rotated_immediate_sets_carry_from_constant() {
    let mut cpu = thumb_cpu(&[0xF413, 0x6F70]);
    cpu.cpsr.set_carry(true);
    cpu.registers[3] = 0;
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert!(cpu.cpsr.zero());
    assert!(!cpu.cpsr.carry());

    // `tst.w r0, #0xff` is unrotated: C must stay as it was
    let mut unrotated = thumb_cpu(&[0xF010, 0x0FFF]);
    unrotated.cpsr.set_carry(true);
    unrotated.step();
    assert!(unrotated.last_error.is_none(), "{:?}", unrotated.last_error);
    assert!(unrotated.cpsr.carry());
}

/// Thumb-2 literal loads: with Rn == PC, hw0 bit[7] is U and the offset
/// is always imm12 from Align(PC, 4). `ldr.w r2, [pc, #-0x178]` is the
/// real kext word that halted boot; `#-0x978` has imm12 bit 11 set,
/// which the old T3/T4 split misread as a T4 load
#[test]
fn thumb2_literal_loads_with_negative_offsets() {
    fn load(hw0: u16, hw1: u16, literal_at: u32, value: u32) -> Cpu {
        let mut memory = FlatPhysicalMemory::new(0x4000, 0);
        memory.write_word16(hw0, 0x2000).unwrap();
        memory.write_word16(hw1, 0x2002).unwrap();
        memory.write_word32(value, literal_at).unwrap();
        let mut cpu = Cpu::new(Box::new(memory));
        cpu.reset();
        cpu.cpsr.set_thumb_state(true);
        cpu.registers.set_pc(0x2000);
        cpu.step();
        cpu
    }
    let near = load(0xF85F, 0x2178, 0x2004 - 0x178, 0xCAFE_F00D);
    assert!(near.last_error.is_none(), "{:?}", near.last_error);
    assert_eq!(near.registers[2], 0xCAFE_F00D);

    let far = load(0xF85F, 0x2978, 0x2004 - 0x978, 0x1234_5678);
    assert!(far.last_error.is_none(), "{:?}", far.last_error);
    assert_eq!(far.registers[2], 0x1234_5678);
    assert_eq!(far.registers.pc(), 0x2004);

    let signed = load(0xF93F, 0x1008, 0x2004 - 8, 0x0000_8001); // ldrsh.w r1, [pc, #-8]
    assert!(signed.last_error.is_none(), "{:?}", signed.last_error);
    assert_eq!(signed.registers[1], 0xFFFF_8001);
}

#[test]
fn thumb2_preload_hint_does_not_load_into_pc() {
    let mut cpu = thumb_cpu(&[0xF81F, 0xF001]); // pld [pc, #-1]
    cpu.step();
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    assert_eq!(cpu.registers.pc(), 4);
}

/// Instructions the kernelcache sweep found the decoder missing
fn run_thumb(halfwords: &[u16], setup: impl FnOnce(&mut Cpu)) -> Cpu {
    let mut cpu = make_thumb_cpu(halfwords, 0x400);
    setup(&mut cpu);
    let mut steps = 0;
    while cpu.registers.pc() < (halfwords.len() * 2) as u32 && steps < 64 {
        cpu.step();
        steps += 1;
    }
    assert!(cpu.last_error.is_none(), "{:?}", cpu.last_error);
    cpu
}

#[test]
fn subw_and_subtracting_adr() {
    // subw r4, r4, #0xa0c (0x80A51AB4 in the real kexts); subw r2, pc, #0x40c
    let cpu = run_thumb(&[0xF6A4, 0x240C, 0xF2AF, 0x420C], |cpu| {
        cpu.registers[4] = 0x1000
    });
    assert_eq!(cpu.registers[4], 0x1000 - 0xA0C);
    assert_eq!(
        cpu.registers[2],
        0x8u32.wrapping_sub(0x40C),
        "Align(PC, 4) - imm12, PC = 4 + 4"
    );
}

#[test]
fn sixteen_bit_stmia_stores_and_writes_back() {
    let mut cpu = run_thumb(&[0xC00C], |cpu| {
        // stm r0!, {r2, r3}
        cpu.registers[0] = 0x200;
        cpu.registers[2] = 0x1111_1111;
        cpu.registers[3] = 0x2222_2222;
    });
    assert_eq!(cpu.memory.read_word32(0x200).unwrap(), 0x1111_1111);
    assert_eq!(cpu.memory.read_word32(0x204).unwrap(), 0x2222_2222);
    assert_eq!(cpu.registers[0], 0x208);
}

#[test]
fn reverse_byte_families() {
    // revsh r4, r5; rev.w r9, r3; rev16.w r10, r3 (rev16.w sb -> use r10 via its own word)
    let cpu = run_thumb(&[0xBAEC, 0xFA93, 0xF983], |cpu| {
        cpu.registers[5] = 0x0000_80FF;
        cpu.registers[3] = 0x1122_3344;
    });
    assert_eq!(
        cpu.registers[4], 0xFFFF_FF80,
        "0x80FF byte-swapped is 0xFF80, sign-extended"
    );
    assert_eq!(cpu.registers[9], 0x4433_2211);
    match ThumbDecoder::decode(0xFA93, 0xF993) {
        ThumbInstruction::ReverseBytes(rev16) => {
            assert_eq!(rev16.kind, ThumbReverseBytesKind::HalfwordWise);
        }
        other => panic!("Expected rev16.w, got {other:?}"),
    }
}

#[test]
fn sixteen_bit_cps() {
    let cpu = run_thumb(&[0xB662, 0xB676], |cpu| {
        // cpsie i; cpsid ai
        cpu.cpsr.raw_value = (cpu.cpsr.raw_value & !0x1F) | Cpu::SVC_MODE_BITS;
        cpu.cpsr.set_irq_disabled(true);
    });
    assert!(cpu.cpsr.irq_disabled(), "cpsid ai re-masked IRQs");
    assert_ne!(cpu.cpsr.raw_value & Cpu::ASYNC_ABORT_DISABLED_BIT, 0);
}

#[test]
fn thumb_exclusives_pair_and_fail_after_clear() {
    // ldrex r1, [r0, #4]; strex r2, r1, [r0, #4] would need a word; use:
    // ldrex r1, [r0]; adds r1, #1; strex r2, r1, [r0]
    let mut cpu = run_thumb(&[0xE850, 0x1F00, 0x3101, 0xE840, 0x1200], |cpu| {
        cpu.registers[0] = 0x300;
        cpu.memory.write_word32(41, 0x300).unwrap();
    });
    assert_eq!(cpu.memory.read_word32(0x300).unwrap(), 42);
    assert_eq!(cpu.registers[2], 0, "strex succeeded");

    // a strex with no ldrex before it fails and stores nothing
    let mut lonely = run_thumb(&[0xE840, 0x1200], |cpu| {
        cpu.registers[0] = 0x300;
        cpu.registers[1] = 7;
    });
    assert_eq!(lonely.registers[2], 1);
    assert_eq!(lonely.memory.read_word32(0x300).unwrap(), 0);
}

#[test]
fn thumb_byte_and_doubleword_exclusives() {
    // ldrexb r1, [r0]; strexb r2, r1, [r0, #0] at 0x301; ldrexd r2, r3, [r0]; strexd r4, r2, r3, [r0]
    let cpu = run_thumb(
        &[
            0xE8D0, 0x1F4F, 0xE8C0, 0x1F42, 0xE8D0, 0x237F, 0xE8C0, 0x2374,
        ],
        |cpu| {
            cpu.registers[0] = 0x300;
            cpu.memory.write_word32(0x1234_56AB, 0x300).unwrap();
            cpu.memory.write_word32(0xCAFE_BABE, 0x304).unwrap();
        },
    );
    assert_eq!(cpu.registers[1], 0xAB, "ldrexb zero-extends one byte");
    assert_eq!(cpu.registers[2], 0x1234_56AB, "ldrexd low word into Rt");
    assert_eq!(cpu.registers[3], 0xCAFE_BABE, "ldrexd high word into Rt2");
    assert_eq!(cpu.registers[4], 0, "strexd succeeded");
}

#[test]
fn wide_wait_for_interrupt_decodes() {
    match ThumbDecoder::decode(0xF3AF, 0x8003) {
        ThumbInstruction::Hint(ProcessorHint::WaitForInterrupt) => {}
        other => panic!("Expected wfi.w, got {other:?}"),
    }
}

/// ldrsh.w r0, [r0, r1, lsl #1], from ICU in backboardd
#[test]
fn ldrsh_w_register_offset() {
    let cpu = run_thumb(&[0xF930, 0x0011], |cpu| {
        cpu.registers[0] = 0x300;
        cpu.registers[1] = 2;
        cpu.memory.write_word16(0x8001, 0x304).unwrap();
    });
    assert_eq!(cpu.registers[0], 0xFFFF_8001);
}
