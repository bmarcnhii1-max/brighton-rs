use std::collections::{HashMap, HashSet};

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

fn starts_with_interpret_call(words: &[u32], next: u32) -> bool {
    words.len() >= 4
        && words[0] == 0x5280_0009
        && words[1] == (0x5280_0000 | (next << 5) | 1)
        && words[2] == 0x5280_000F
        && words[3] == 0x9400_0000
}

fn assert_arm_native(word: u32) {
    let page = arm_page(&[word, 0xEAFF_FFFE]);
    let settings = settings();
    let block = DBTEngine::make_block(0, false, &page, &settings, None, None)
        .unwrap_or_else(|| panic!("{word:08x} did not translate"));
    assert!(
        !starts_with_interpret_call(&block.words, 4),
        "{word:08x} left first instruction to interpreter"
    );
    assert!(block.instructions >= 1);
}

fn assert_thumb_native(page: &[u8], next: u32, label: &str) {
    let settings = settings();
    let block = DBTEngine::make_block(0, true, page, &settings, None, None)
        .unwrap_or_else(|| panic!("{label} did not translate"));
    assert!(
        !starts_with_interpret_call(&block.words, next),
        "{label} left first instruction to interpreter"
    );
}

fn assert_thumb16_native(halfword: u16) {
    let page = thumb_page(&[halfword, 0xE7FE]);
    assert_thumb_native(&page, 2, &format!("thumb16 {halfword:04x}"));
}

fn assert_thumb32_native(word: u32) {
    let page = thumb_word_page(word, 0);
    assert_thumb_native(&page, 4, &format!("thumb32 {word:08x}"));
}

#[test]
fn arm_core_forms_translate_natively() {
    for word in [
        0xE3A0_0001, // mov r0, #1
        0xE080_1000, // add r1, r0, r0
        0xE591_2000, // ldr r2, [r1]
        0xE581_2004, // str r2, [r1, #4]
        0xE591_2003, // ldr r2, [r1, r3] register offset
        0xE1C0_10B2, // strh r1, [r0, #2]
        0xE1D0_10B2, // ldrh r1, [r0, #2]
        0xE353_0000, // cmp r3, #0
        0x1A00_0001, // bne
        0xEA00_0001, // b
        0xEB00_0001, // bl
        0xFA00_0001, // blx immediate
        0xE12F_FF1E, // bx lr
        0xE12F_FF30, // blx r0
        0xE92D_4000, // push {lr}
        0xE8BD_8000, // pop {pc}
        0xE6BF_0F30, // rev r0, r0
        0xE16F_0F11, // clz r0, r1
        0xE7D3_0802, // bfi r0, r2, #16, #4
        0xE7E9_31D0, // ubfx r3, r0, #3, #10
        0xE000_0394, // mul r0, r3, r4
        0xF57F_F01F, // clrex
        0xF57F_F04F, // dsb sy
        0xE490_3004, // ldr r3, [r0], #4
        0xE5A0_3004, // str r3, [r0, #4]!
        0xE150_0000, // cmp r0, r0 (register)
        0xE020_0001, // eor r0, r0, r1
    ] {
        assert_arm_native(word);
    }
}

#[test]
fn arm_integer_flag_forms_translate() {
    for word in [
        0xE090_0001, // adds r0, r0, r1
        0xE0B0_0001, // adcs r0, r0, r1
        0xE0D0_0001, // sbcs r0, r0, r1
        0xE050_0001, // subs r0, r0, r1
        0xE070_0001, // rsbs r0, r0, r1
        0xE1B0_0001, // movs r0, r1
        0xE1F0_0001, // mvns r0, r1
        0xE130_0001, // teq r0, r1
        0xE1D0_0001, // bics r0, r0, r1
        0xE3A0_2001, // mov r0, immediate
    ] {
        assert_arm_native(word);
    }
}

#[test]
fn thumb16_core_forms_translate_natively() {
    for halfword in [
        0x2005u16, // movs r0, #5
        0x3003,    // adds r0, #3
        0x3801,    // subs r0, #1
        0x2800,    // cmp r0, #0
        0x1840,    // adds r0, r0, r1
        0x1A08,    // subs r0, r1, r0
        0x4008,    // ands r0, r1
        0x4048,    // eors r0, r1
        0x4308,    // orrs r0, r1
        0x4388,    // bics r0, r1
        0x43C8,    // mvns r0, r1
        0x0048,    // lsls r0, r1, #1
        0x0848,    // lsrs r0, r1, #1
        0x1048,    // asrs r0, r1, #1
        0x4770,    // bx lr
        0x4440,    // add r0, r8
        0x6808,    // ldr r0, [r1]
        0x6008,    // str r0, [r1]
        0x4800,    // ldr r0, [pc, #0]
        0x7848,    // ldrb r0, [r1, #1]
        0x8008,    // strh r0, [r1]
        0x8848,    // ldrh r0, [r1, #2]
        0x9800,    // ldr r0, [sp, #0]
        0x9000,    // str r0, [sp, #0]
        0xA800,    // add r0, sp, #0
        0xA000,    // add r0, pc, #0
        0xB082,    // sub sp, #8
        0xB500,    // push {lr}
        0xBD00,    // pop {pc}
        0xB2C8,    // uxtb r0, r1
        0xB248,    // sxtb r0, r1
        0xB2C0,    // uxth r0, r0
        0xE7FE,    // b .
        0xD0FE,    // beq .
        0xB100,    // cbz r0, .
        0xBF00,    // nop
        0xC301,    // stmia r3!, {r0}
        0xCB02,    // ldmia r3!, {r1}
    ] {
        assert_thumb16_native(halfword);
    }
}

#[test]
fn thumb32_core_forms_translate_natively() {
    for word in [
        0xF240_0001, // movw r0, #1
        0xF2C0_0001, // movt r0, #1
        0xF204_40D4, // addw r0, r4, #0x4d4
        0xF2A4_40D4, // subw r0, r4, #0x4d4
        0xF3C0_0040, // ubfx r0, r0, #1, #1
        0xF345_0500, // sbfx r5, r5, #0, #1
        0xF36F_000F, // bfc r0, #0, #16? (msb=15, lsb=0)
        0xF44F_4080, // mov.w r0, #0x100? modified immediate
        0xEA00_0000, // and.w r0, r0, r0
        0xFBA0_5203, // umull r5, r2, r0, r3
        0xFB00_F102, // mul r1, r0, r2
        0xFA01_F002, // lsl.w r0, r1, r2 (register-controlled shift)
        0xFA5F_F080, // uxtb.w r0, r0? extend
        0xF3BF_8F4F, // dsb
        0xF3BF_8F2F, // clrex
        0xF3AF_8000, // nop.w
        0xE8BD_8000, // pop.w {pc}
        0xE92D_4000, // push.w {lr}
        0xE8D0_F001, // ldrex r0, [r0]
        0xE840_1002, // strex r0, r1, [r0]
        0xF8D0_1000, // ldr.w r1, [r0]
        0xF890_1000, // ldrb.w r1, [r0]
        0xF8B0_1000, // ldrh.w r1, [r0]
        0xF990_1000, // ldrsb.w r1, [r0]
        0xF850_1001, // ldr.w r1, [r0, r1] register offset
        0xF000_F800, // bl
        0xF000_B800, // b.w
        0xF000_8000, // beq.w? (conditional b.w)
    ] {
        assert_thumb32_native(word);
    }
}

#[test]
fn thumb_it_group_translates_members_together() {
    // it eq; movs r1, #7; adds r0, r1; b .
    let page = thumb_page(&[0xBF08, 0x2107, 0x1840, 0xE7FE]);
    let settings = settings();
    let block = DBTEngine::make_block(0, true, &page, &settings, None, None).expect("block");
    assert_eq!(block.instructions, 4);
}

#[test]
fn arm_and_thumb_condition_and_register_forwarding_edges() {
    // add r2, r1, r0, rrx (forwarded result across RRX)
    let page = arm_page(&[
        0xE3A0_0003, // mov r0, #3
        0xE080_1000, // add r1, r0, r0
        0xE081_2060, // add r2, r1, r0, rrx
        0x03A0_2000, // moveq r2, #0
        0xE282_3001, // add r3, r2, #1
        0xEAFF_FFFE,
    ]);
    let settings = settings();
    let block = DBTEngine::make_block(0, false, &page, &settings, None, None).unwrap();
    assert_eq!(block.instructions, 6);
}
