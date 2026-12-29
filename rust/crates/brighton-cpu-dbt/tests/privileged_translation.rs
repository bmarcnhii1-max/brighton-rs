use std::collections::{HashMap, HashSet};

use brighton_cpu_dbt::a64_assembler::A64Assembler;
use brighton_cpu_dbt::arm_decoder::ARMDecoder;
use brighton_cpu_dbt::arm_instruction::ARMInstruction;
use brighton_cpu_dbt::block_emitter::Relocation;
use brighton_cpu_dbt::constants::{registers, Context, Host};
use brighton_cpu_dbt::dbt_engine::DBTEngine;
use brighton_cpu_dbt::translated_block::TranslationSettings;

mod common;
use common::{arm_page, thumb_page, thumb_word_page};

fn settings() -> TranslationSettings {
    TranslationSettings::new(
        HashSet::new(),
        HashMap::new(),
        0x10,
        0x20,
        0x30,
        0x40,
        Vec::new(),
    )
}

fn arm_block(word: u32) -> Vec<u32> {
    let page = arm_page(&[word, 0xEAFF_FFFE]);
    let settings = settings();
    let block = DBTEngine::make_block(0, false, &page, &settings, None, None)
        .unwrap_or_else(|| panic!("{word:08x} did not translate"));
    block.words
}

fn arm_instructions(word: u32) -> usize {
    let page = arm_page(&[word, 0xEAFF_FFFE]);
    let settings = settings();
    DBTEngine::make_block(0, false, &page, &settings, None, None)
        .unwrap_or_else(|| panic!("{word:08x} did not translate"))
        .instructions
}

#[test]
fn arm_privileged_forms_compile_to_blocks() {
    for word in [
        0xE328_F20F, // msr immediate
        0xE121_F000, // msr cpsr_c, r0
        0xE10F_0000, // mrs r0, cpsr
        0xE121_F040, // msr cpsr_f, #0
        0xE16F_F000, // msr spsr, r0 (or cpsr)
        0xF108_0080, // cpsie i
        0xF10C_0080, // cpsid i
        0xEE0D_0F50, // mcr p15 thread ID write
        0xEE1D_1F50, // mrc p15 thread ID read
        0xEE1D_2F30, // mrc p15 CONTEXTIDR
        0xEE02_0F10, // mcr p15 TTBR0
        0xEE02_0F50, // mcr p15 TTBCR
        0xEE0D_0F30, // mcr p15 CONTEXTIDR
        0xEEF8_0A10, // mrc p10 FPEXC read
    ] {
        assert!(arm_instructions(word) >= 1, "{word:08x}");
    }
}

#[test]
fn cp15_address_space_write_leaves_the_block_with_a_state_exit() {
    let page = arm_page(&[0xEE02_0F10, 0xEAFF_FFFE]);
    let settings = settings();
    let block = DBTEngine::make_block(0, false, &page, &settings, None, None).unwrap();
    assert_eq!(block.instructions, 1);
    let expected_store = {
        let mut a = A64Assembler::new();
        a.str_w_imm(0, Host::CONTEXT, Context::TTBR0);
        a.words[0]
    };
    assert!(block.words.contains(&expected_store));
    assert!(block.relocations.iter().any(|relocation| {
        matches!(relocation, Relocation::Branch { target, .. } if *target == settings.exit_word)
    }));
}

#[test]
fn thread_id_and_fpexc_reads_use_the_context_mirror() {
    let fpexc_page = arm_page(&[0xEEF8_0A10, 0xEAFF_FFFE]);
    let settings = settings();
    let fpexc = DBTEngine::make_block(0, false, &fpexc_page, &settings, None, None).unwrap();
    let fpexc_load = {
        let mut a = A64Assembler::new();
        a.ldr_w_imm(0, Host::REGISTERS, registers::FPEXC_OFFSET);
        a.words[0]
    };
    assert!(fpexc.words.contains(&fpexc_load));

    let thread_page = arm_page(&[0xEE1D_1F50, 0xEAFF_FFFE]);
    let thread = DBTEngine::make_block(0, false, &thread_page, &settings, None, None).unwrap();
    let mut found = false;
    for offset in (0..=8).step_by(4) {
        let mut a = A64Assembler::new();
        a.ldr_w_imm(0, Host::CONTEXT, Context::THREAD_ID + offset);
        if thread.words.contains(&a.words[0]) {
            found = true;
        }
    }
    assert!(found, "thread ID read should load the mirrored context field");
}

#[test]
fn msr_and_mrs_compile_consistently() {
    // MSR with immediate source compares the written state mask and can
    // slow-path; MRS reads CPSR control plus host flags.
    for word in [0xE328_F20F, 0xE121_F000, 0xE121_F040, 0xE10F_0000] {
        assert!(arm_instructions(word) >= 1, "{word:08x}");
    }
    let cpsr_read = arm_block(0xE10F_0000);
    let mut a = A64Assembler::new();
    a.mrs_nzcv(0);
    assert!(cpsr_read.contains(&a.words[0]));
}

#[test]
fn thumb_it_address_space_writes_stay_in_interpreter() {
    for word in [0xEE02_0F10u32, 0xEE02_0F50, 0xEE0D_0F30] {
        let page = thumb_page(&[
            0xBF08, // it eq
            (word >> 16) as u16,
            word as u16,
            0x2107, // movs r1, #7
            0xE7FE,
        ]);
        let settings = settings();
        assert!(
            DBTEngine::make_block(0, true, &page, &settings, None, None).is_none(),
            "{word:08x} inside IT must not translate"
        );
    }
}

#[test]
fn thumb_privileged_forms_compile_to_blocks() {
    for word in [
        0xEE02_0F10u32,
        0xEE02_0F50,
        0xEE0D_0F30,
        0xEE0D_0F50,
        0xEEF8_0A10,
    ] {
        let page = thumb_word_page(word, 0);
        let settings = settings();
        let block = DBTEngine::make_block(0, true, &page, &settings, None, None)
            .unwrap_or_else(|| panic!("{word:08x} did not translate"));
        assert!(block.instructions >= 1);
    }
}

#[test]
fn decoder_views_of_privileged_words() {
    let decoded = ARMDecoder::decode(0xEE02_0F10);
    match decoded {
        ARMInstruction::CoprocessorRegisterTransfer(i) => {
            assert_eq!(i.coprocessor, 15);
            assert!(!i.is_load);
            assert_eq!(i.crn, 2);
            assert_eq!(i.opc2, 0);
        }
        other => panic!("unexpected decode: {other:?}"),
    }
    let decoded = ARMDecoder::decode(0xF10C_0080);
    assert!(matches!(decoded, ARMInstruction::ChangeProcessorState(_)));
}
