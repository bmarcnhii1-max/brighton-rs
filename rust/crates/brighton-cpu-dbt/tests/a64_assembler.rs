use brighton_cpu_dbt::a64_assembler::A64Assembler;

#[test]
fn adjacent_register_store_forwards_with_a_32bit_move() {
    let mut a = A64Assembler::new();
    a.str_w_imm(4, 19, 8);
    a.load_register_word(5, 19, 8);
    assert_eq!(a.words, [0xB900_0A64, 0x2A04_03E5]);
}

#[test]
fn label_and_intervening_instruction_keep_the_load() {
    for barrier in [false, true] {
        let mut a = A64Assembler::new();
        a.str_w_imm(4, 19, 8);
        if barrier {
            let label = a.new_label();
            a.bind(label);
        } else {
            a.mov_w_imm(4, 99);
        }
        a.load_register_word(5, 19, 8);
        assert_eq!(*a.words.last().unwrap(), 0xB940_0A65);
    }
    let mut a = A64Assembler::new();
    a.str_w_imm(4, 19, 8);
    a.load_register_word(5, 19, 12);
    assert_eq!(*a.words.last().unwrap(), 0xB940_0E65);
}

#[test]
fn branches_and_slots_resolve_forward_and_backward() {
    let mut a = A64Assembler::new();
    let start = a.new_label();
    a.bind(start);
    a.nop();
    let forward = a.new_label();
    a.b_cond(brighton_cpu_dbt::a64_assembler::Condition::Ne, forward);
    a.cbz_w(3, forward);
    a.tbz(4, 40, forward);
    a.bind(forward);
    a.b(start);
    let words = a.finalized_words();
    // conditional branch at word 1 to word 4: delta 3 encoded in bits 23:5
    assert_eq!((words[1] >> 5) & 0x7FFFF, 3);
    // cbz at word 2 to word 4: delta 2 encoded in bits 23:5
    assert_eq!((words[2] >> 5) & 0x7FFFF, 2);
    // backward branch at word 4 to word 0: delta -4
    let delta = ((words[4] & 0x03FF_FFFF) << 6) as i32 >> 6;
    assert_eq!(delta, -4);
}

#[test]
fn logical_immediates_round_trip() {
    let cases: &[(u32, u32, u32)] = &[
        (0xFF, 0, 0x07),
        (0xFFFF, 0, 0x0F),
        (0xFF00, 24, 0x07),
        (0x8000_0000, 1, 0x00),
    ];
    for &(value, immr, imms) in cases {
        assert_eq!(A64Assembler::logical_immediate32(value), Some((immr, imms)));
    }
    assert_eq!(A64Assembler::logical_immediate32(0), None);
    assert_eq!(A64Assembler::logical_immediate32(0xFFFF_FFFF), None);
}

#[test]
fn load_store_encodings_match_expected_bases() {
    let mut a = A64Assembler::new();
    a.ldr_w_imm(0, 19, 0);
    a.str_w_imm(0, 19, 4);
    a.ldr_x_imm(0, 19, 8);
    a.str_x_imm(0, 19, 16);
    assert_eq!(a.words[0], 0xB940_0260);
    assert_eq!(a.words[1], 0xB900_0660);
    assert_eq!(a.words[2], 0xF940_0660);
    assert_eq!(a.words[3], 0xF900_0A60);
}
