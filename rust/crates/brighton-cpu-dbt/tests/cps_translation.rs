use std::collections::HashSet;

use brighton_cpu_dbt::a64_assembler::A64Assembler;
use brighton_cpu_dbt::arm_translator;
use brighton_cpu_dbt::block_emitter::BlockEmitter;
use brighton_cpu_dbt::constants::{Context, Host};

const BX_LR: u32 = 0xE12F_FF1E;
const CALL_INTERPRETER: u32 = 0x9400_0000;

fn block(program: &[u32]) -> Vec<u32> {
    let mut page = vec![0u8; 4096];
    for (index, word) in program.iter().enumerate() {
        page[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut emitter = BlockEmitter::new(0x10, 0x20, 0x30, 0x40, false, 0x8000_0000, None, Vec::new());
    let count = arm_translator::translate(
        &mut emitter,
        0x8000_0000,
        &page,
        &HashSet::new(),
    );
    assert_eq!(count, program.len());
    emitter.finish()
}

fn stores_mirror() -> u32 {
    let mut a = A64Assembler::new();
    a.str_w_imm(0, Host::CONTEXT, Context::CPSR_CONTROL);
    a.words[0]
}

/// `CPSID` without a mode change is translated in line, the forms that unmask
/// or change the mode still go to the interpreter.
#[test]
fn masking_stays_in_translated_code() {
    for word in [0xF10C_0080, 0xF10C_00C0, 0xF10C_01C0, 0xF10C_0140] {
        let words = block(&[word, BX_LR]);
        assert!(!words.contains(&CALL_INTERPRETER), "{word:08x}");
        assert!(words.contains(&stores_mirror()), "{word:08x}");
    }
}

#[test]
fn unmasking_and_mode_changes_still_go_to_the_interpreter() {
    for word in [0xF108_0080, 0xF108_00C0, 0xF102_0013, 0xF10E_0093] {
        let words = block(&[word, BX_LR]);
        assert!(words.contains(&CALL_INTERPRETER), "{word:08x}");
        assert!(!words.contains(&stores_mirror()), "{word:08x}");
    }
}
