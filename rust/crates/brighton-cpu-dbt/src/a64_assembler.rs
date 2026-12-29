//! An AArch64 code buffer with the instruction encodings the binary
//! translator emits, ported from `engine/cpu/dbt/A64Assembler.swift`.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Label {
    id: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Condition {
    Eq = 0,
    Ne = 1,
    Hs = 2,
    Lo = 3,
    Mi = 4,
    Pl = 5,
    Vs = 6,
    Vc = 7,
    Hi = 8,
    Ls = 9,
    Ge = 10,
    Lt = 11,
    Gt = 12,
    Le = 13,
    Al = 14,
}

impl Condition {
    pub fn inverted(self) -> Condition {
        match self {
            Condition::Eq => Condition::Ne,
            Condition::Ne => Condition::Eq,
            Condition::Hs => Condition::Lo,
            Condition::Lo => Condition::Hs,
            Condition::Mi => Condition::Pl,
            Condition::Pl => Condition::Mi,
            Condition::Vs => Condition::Vc,
            Condition::Vc => Condition::Vs,
            Condition::Hi => Condition::Ls,
            Condition::Ls => Condition::Hi,
            Condition::Ge => Condition::Lt,
            Condition::Lt => Condition::Ge,
            Condition::Gt => Condition::Le,
            Condition::Le => Condition::Gt,
            Condition::Al => Condition::Al,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Shift {
    Lsl = 0,
    Lsr = 1,
    Asr = 2,
    Ror = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixupKind {
    Branch26,
    Branch19,
    Branch14,
}

#[derive(Clone, Copy, Debug)]
struct Fixup {
    index: usize,
    label: Label,
    kind: FixupKind,
}

#[derive(Clone, Debug, Default)]
pub struct A64Assembler {
    pub words: Vec<u32>,
    label_offsets: Vec<Option<usize>>,
    last_label_position: isize,
    fixups: Vec<Fixup>,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatOperation {
    Mul = 0x1E20_0800,
    Div = 0x1E20_1800,
    Add = 0x1E20_2800,
    Sub = 0x1E20_3800,
    Max = 0x1E20_4800,
    Min = 0x1E20_5800,
    Nmul = 0x1E20_8800,
    Mov = 0x1E20_4000,
    Abs = 0x1E20_C000,
    Neg = 0x1E21_4000,
    Sqrt = 0x1E21_C000,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Conversion {
    Fcvtzs = 0x1E38_0000,
    Fcvtzu = 0x1E39_0000,
    Fcvtns = 0x1E20_0000,
    Fcvtnu = 0x1E21_0000,
    Scvtf = 0x1E22_0000,
    Ucvtf = 0x1E23_0000,
    FmovToW = 0x1E26_0000,
    FmovFromW = 0x1E27_0000,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VectorOperation {
    Add = 0x0E20_8400,
    Sub = 0x2E20_8400,
    Mul = 0x0E20_9C00,
    Pmul = 0x2E20_9C00,
    Mla = 0x0E20_9400,
    Mls = 0x2E20_9400,
    Shadd = 0x0E20_0400,
    Uhadd = 0x2E20_0400,
    Srhadd = 0x0E20_1400,
    Urhadd = 0x2E20_1400,
    Shsub = 0x0E20_2400,
    Uhsub = 0x2E20_2400,
    Sqadd = 0x0E20_0C00,
    Uqadd = 0x2E20_0C00,
    Sqsub = 0x0E20_2C00,
    Uqsub = 0x2E20_2C00,
    Cmgt = 0x0E20_3400,
    Cmhi = 0x2E20_3400,
    Cmge = 0x0E20_3C00,
    Cmhs = 0x2E20_3C00,
    Sshl = 0x0E20_4400,
    Ushl = 0x2E20_4400,
    Srshl = 0x0E20_5400,
    Urshl = 0x2E20_5400,
    Smax = 0x0E20_6400,
    Umax = 0x2E20_6400,
    Smin = 0x0E20_6C00,
    Umin = 0x2E20_6C00,
    Sabd = 0x0E20_7400,
    Uabd = 0x2E20_7400,
    Saba = 0x0E20_7C00,
    Uaba = 0x2E20_7C00,
    Cmtst = 0x0E20_8C00,
    Cmeq = 0x2E20_8C00,
    Smaxp = 0x0E20_A400,
    Umaxp = 0x2E20_A400,
    Sminp = 0x0E20_AC00,
    Uminp = 0x2E20_AC00,
    Addp = 0x0E20_BC00,
    And = 0x0E20_1C00,
    Bic = 0x0E60_1C00,
    Orr = 0x0EA0_1C00,
    Orn = 0x0EE0_1C00,
    Eor = 0x2E20_1C00,
    Bsl = 0x2E60_1C00,
    Bit = 0x2EA0_1C00,
    Bif = 0x2EE0_1C00,
    Fadd = 0x0E20_D400,
    Fsub = 0x0EA0_D400,
    Fmul = 0x2E20_DC00,
    Fabd = 0x2EA0_D400,
    Faddp = 0x2E20_D400,
    Fmax = 0x0E20_F400,
    Fmin = 0x0EA0_F400,
    Fmaxp = 0x2E20_F400,
    Fminp = 0x2EA0_F400,
    Fcmeq = 0x0E20_E400,
    Fcmge = 0x2E20_E400,
    Fcmgt = 0x2EA0_E400,
    Facge = 0x2E20_EC00,
    Facgt = 0x2EA0_EC00,
    Saddl = 0x0E20_0000,
    Uaddl = 0x2E20_0000,
    Saddw = 0x0E20_1000,
    Uaddw = 0x2E20_1000,
    Ssubl = 0x0E20_2000,
    Usubl = 0x2E20_2000,
    Ssubw = 0x0E20_3000,
    Usubw = 0x2E20_3000,
    Addhn = 0x0E20_4000,
    Raddhn = 0x2E20_4000,
    Subhn = 0x0E20_6000,
    Rsubhn = 0x2E20_6000,
    Sabal = 0x0E20_5000,
    Uabal = 0x2E20_5000,
    Sabdl = 0x0E20_7000,
    Uabdl = 0x2E20_7000,
    Smlal = 0x0E20_8000,
    Umlal = 0x2E20_8000,
    Smlsl = 0x0E20_A000,
    Umlsl = 0x2E20_A000,
    Smull = 0x0E20_C000,
    Umull = 0x2E20_C000,
    Pmull = 0x0E20_E000,
    Zip1 = 0x0E00_3800,
    Zip2 = 0x0E00_7800,
    Uzp1 = 0x0E00_1800,
    Uzp2 = 0x0E00_5800,
    Trn1 = 0x0E00_2800,
    Trn2 = 0x0E00_6800,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VectorUnaryOperation {
    Rev64 = 0x0E20_0800,
    Rev32 = 0x2E20_0800,
    Rev16 = 0x0E20_1800,
    Saddlp = 0x0E20_2800,
    Uaddlp = 0x2E20_2800,
    Sadalp = 0x0E20_6800,
    Uadalp = 0x2E20_6800,
    Cls = 0x0E20_4800,
    Clz = 0x2E20_4800,
    Cnt = 0x0E20_5800,
    Not = 0x2E20_5800,
    Cmgt0 = 0x0E20_8800,
    Cmge0 = 0x2E20_8800,
    Cmeq0 = 0x0E20_9800,
    Cmle0 = 0x2E20_9800,
    Cmlt0 = 0x0E20_A800,
    Abs = 0x0E20_B800,
    Neg = 0x2E20_B800,
    Xtn = 0x0E21_2800,
    Shll = 0x0E21_3800,
    Fcmgt0 = 0x0EA0_C800,
    Fcmeq0 = 0x0EA0_D800,
    Fcmlt0 = 0x0EA0_E800,
    Fcmge0 = 0x2EA0_C800,
    Fcmle0 = 0x2EA0_D800,
    Fabs = 0x0EA0_F800,
    Fneg = 0x2EA0_F800,
    Fcvtzs = 0x0EA1_B800,
    Fcvtzu = 0x2EA1_B800,
    Scvtf = 0x0E21_D800,
    Ucvtf = 0x2E21_D800,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VectorShift {
    Sshr = 0x0F00_0400,
    Ushr = 0x2F00_0400,
    Ssra = 0x0F00_1400,
    Usra = 0x2F00_1400,
    Srshr = 0x0F00_2400,
    Ursr = 0x2F00_2400,
    Srsra = 0x0F00_3400,
    Ursra = 0x2F00_3400,
    Sri = 0x2F00_4400,
    Shl = 0x0F00_5400,
    Sli = 0x2F00_5400,
    Shrn = 0x0F00_8400,
    Rshrn = 0x0F00_8C00,
    Sshll = 0x0F00_A400,
    Ushll = 0x2F00_A400,
    Sqshrn = 0x0F00_9400,
    Uqshrn = 0x2F00_9400,
    Sqshrun = 0x2F00_8400,
    Sqrshrn = 0x0F00_9C00,
    Uqrshrn = 0x2F00_9C00,
    Sqrshrun = 0x2F00_8C00,
    Sqshl = 0x0F00_7400,
    Uqshl = 0x2F00_7400,
}

impl VectorShift {
    pub fn is_left(self) -> bool {
        matches!(
            self,
            Self::Shl | Self::Sli | Self::Sshll | Self::Ushll | Self::Sqshl | Self::Uqshl
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VectorByElement {
    Mla = 0x2F00_0000,
    Mls = 0x2F00_4000,
    Mul = 0x0F00_8000,
    Smlal = 0x0F00_2000,
    Umlal = 0x2F00_2000,
    Smlsl = 0x0F00_6000,
    Umlsl = 0x2F00_6000,
    Smull = 0x0F00_A000,
    Umull = 0x2F00_A000,
    Fmul = 0x0F80_9000,
}

impl A64Assembler {
    pub fn new() -> Self {
        Self { words: Vec::new(), label_offsets: Vec::new(), last_label_position: -1, fixups: Vec::new() }
    }

    pub fn count(&self) -> usize {
        self.words.len()
    }

    pub fn emit(&mut self, word: u32) {
        self.words.push(word);
    }

    pub fn new_label(&mut self) -> Label {
        self.label_offsets.push(None);
        Label { id: self.label_offsets.len() - 1 }
    }

    pub fn bind(&mut self, label: Label) {
        self.label_offsets[label.id] = Some(self.words.len());
        self.last_label_position = self.words.len() as isize;
    }

    pub fn load_register_word(&mut self, rt: usize, base: usize, offset: usize) {
        if self.last_label_position != self.words.len() as isize
            && offset % 4 == 0
            && offset / 4 < 4096
        {
            if let Some(&previous) = self.words.last() {
                let expected = 0xB900_0000u32
                    | ((offset / 4) as u32) << 10
                    | ((base as u32) << 5);
                if previous & !31u32 == expected {
                    self.mov_w_reg(rt, (previous & 31) as usize);
                    return;
                }
            }
        }
        self.ldr_w_imm(rt, base, offset);
    }

    pub fn finalize(&mut self) {
        for fixup in self.fixups.iter() {
            let target = match self.label_offsets[fixup.label.id] {
                Some(target) => target,
                None => panic!("unbound label"),
            };
            let delta = (target as i64 - fixup.index as i64) as i32;
            match fixup.kind {
                FixupKind::Branch26 => self.words[fixup.index] |= (delta as u32) & 0x03FF_FFFF,
                FixupKind::Branch19 => {
                    self.words[fixup.index] |= ((delta as u32) & 0x7FFFF) << 5;
                }
                FixupKind::Branch14 => {
                    self.words[fixup.index] |= ((delta as u32) & 0x3FFF) << 5;
                }
            }
        }
        self.fixups.clear();
    }

    fn add_fixup(&mut self, label: Label, kind: FixupKind) -> usize {
        let index = self.words.len();
        self.fixups.push(Fixup { index, label, kind });
        index
    }

    pub fn b(&mut self, label: Label) {
        self.add_fixup(label, FixupKind::Branch26);
        self.emit(0x1400_0000);
    }

    pub fn bl(&mut self, label: Label) {
        self.add_fixup(label, FixupKind::Branch26);
        self.emit(0x9400_0000);
    }

    pub fn b_cond(&mut self, condition: Condition, label: Label) {
        self.add_fixup(label, FixupKind::Branch19);
        self.emit(0x5400_0000 | condition as u32);
    }

    pub fn cbz_w(&mut self, rt: usize, label: Label) {
        self.add_fixup(label, FixupKind::Branch19);
        self.emit(0x3400_0000 | rt as u32);
    }

    pub fn cbnz_w(&mut self, rt: usize, label: Label) {
        self.add_fixup(label, FixupKind::Branch19);
        self.emit(0x3500_0000 | rt as u32);
    }

    pub fn tbz(&mut self, rt: usize, bit: usize, label: Label) {
        self.add_fixup(label, FixupKind::Branch14);
        self.emit(
            0x3600_0000
                | (((bit & 0x20) as u32) << 26)
                | (((bit & 0x1F) as u32) << 19)
                | rt as u32,
        );
    }

    pub fn tbnz(&mut self, rt: usize, bit: usize, label: Label) {
        self.add_fixup(label, FixupKind::Branch14);
        self.emit(
            0x3700_0000
                | (((bit & 0x20) as u32) << 26)
                | (((bit & 0x1F) as u32) << 19)
                | rt as u32,
        );
    }

    pub fn cbz_x(&mut self, rt: usize, label: Label) {
        self.add_fixup(label, FixupKind::Branch19);
        self.emit(0xB400_0000 | rt as u32);
    }

    pub fn cbnz_x(&mut self, rt: usize, label: Label) {
        self.add_fixup(label, FixupKind::Branch19);
        self.emit(0xB500_0000 | rt as u32);
    }

    pub fn blr(&mut self, rn: usize) {
        self.emit(0xD63F_0000 | (rn as u32) << 5);
    }

    pub fn ret(&mut self) {
        self.emit(0xD65F_03C0);
    }

    pub fn movz_w(&mut self, rd: usize, imm16: u16, shift: usize) {
        self.emit(0x5280_0000 | ((shift / 16) as u32) << 21 | (imm16 as u32) << 5 | rd as u32);
    }

    pub fn movk_w(&mut self, rd: usize, imm16: u16, shift: usize) {
        self.emit(0x7280_0000 | ((shift / 16) as u32) << 21 | (imm16 as u32) << 5 | rd as u32);
    }

    pub fn movz_x(&mut self, rd: usize, imm16: u16, shift: usize) {
        self.emit(0xD280_0000 | ((shift / 16) as u32) << 21 | (imm16 as u32) << 5 | rd as u32);
    }

    pub fn movk_x(&mut self, rd: usize, imm16: u16, shift: usize) {
        self.emit(0xF280_0000 | ((shift / 16) as u32) << 21 | (imm16 as u32) << 5 | rd as u32);
    }

    /// Loads any 32-bit constant in one or two instructions
    pub fn mov_w_imm(&mut self, rd: usize, value: u32) {
        if value & 0xFFFF_0000 == 0 {
            self.movz_w(rd, value as u16, 0);
        } else if value & 0xFFFF == 0 {
            self.movz_w(rd, (value >> 16) as u16, 16);
        } else if (!value) & 0xFFFF_0000 == 0 {
            self.emit(0x1280_0000 | (((!value & 0xFFFF) as u32) << 5) | rd as u32);
        } else {
            self.movz_w(rd, (value & 0xFFFF) as u16, 0);
            self.movk_w(rd, (value >> 16) as u16, 16);
        }
    }

    /// Loads a 64-bit constant in up to four instructions
    pub fn mov_x_imm(&mut self, rd: usize, value: u64) {
        self.movz_x(rd, (value & 0xFFFF) as u16, 0);
        for shift in (16..64).step_by(16) {
            if (value >> shift) & 0xFFFF != 0 {
                self.movk_x(rd, ((value >> shift) & 0xFFFF) as u16, shift);
            }
        }
    }

    pub fn mov_w_reg(&mut self, rd: usize, rm: usize) {
        self.emit(0x2A00_03E0 | (rm as u32) << 16 | rd as u32);
    }

    pub fn mov_x_reg(&mut self, rd: usize, rm: usize) {
        self.emit(0xAA00_03E0 | (rm as u32) << 16 | rd as u32);
    }

    fn add_sub(&mut self, op: u32, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        assert!(shift != Shift::Ror);
        self.emit(
            0x0B00_0000
                | op << 29
                | (shift as u32) << 22
                | (rm as u32) << 16
                | ((amount & 31) as u32) << 10
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn add_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.add_sub(0, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn adds_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.add_sub(1, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn sub_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.add_sub(2, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn subs_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.add_sub(3, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn add_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.add_sub(0, rd, rn, rm, shift, amount);
    }
    pub fn adds_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.add_sub(1, rd, rn, rm, shift, amount);
    }
    pub fn sub_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.add_sub(2, rd, rn, rm, shift, amount);
    }
    pub fn subs_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.add_sub(3, rd, rn, rm, shift, amount);
    }

    fn add_sub_immediate(&mut self, op: u32, rd: usize, rn: usize, imm: u32) {
        assert!(imm < 4096);
        self.emit(0x1100_0000 | op << 29 | imm << 10 | (rn as u32) << 5 | rd as u32);
    }

    pub fn add_w_imm(&mut self, rd: usize, rn: usize, imm: u32) {
        self.add_sub_immediate(0, rd, rn, imm);
    }
    pub fn adds_w_imm(&mut self, rd: usize, rn: usize, imm: u32) {
        self.add_sub_immediate(1, rd, rn, imm);
    }
    pub fn sub_w_imm(&mut self, rd: usize, rn: usize, imm: u32) {
        self.add_sub_immediate(2, rd, rn, imm);
    }
    pub fn subs_w_imm(&mut self, rd: usize, rn: usize, imm: u32) {
        self.add_sub_immediate(3, rd, rn, imm);
    }

    pub fn add_x_imm(&mut self, rd: usize, rn: usize, imm: u32) {
        assert!(imm < 4096);
        self.emit(0x9100_0000 | imm << 10 | (rn as u32) << 5 | rd as u32);
    }

    pub fn sub_x_imm(&mut self, rd: usize, rn: usize, imm: u32) {
        assert!(imm < 4096);
        self.emit(0xD100_0000 | imm << 10 | (rn as u32) << 5 | rd as u32);
    }

    pub fn add_x_uxtw(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x8B20_4000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn add_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x8B00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn adc_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1A00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn adcs_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x3A00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn sbc_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x5A00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn sbcs_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x7A00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn cmp_w_reg(&mut self, rn: usize, rm: usize) {
        self.subs_w(31, rn, rm);
    }

    pub fn cmp_w_imm(&mut self, rn: usize, imm: u32) {
        self.subs_w_imm(31, rn, imm);
    }

    fn logical(&mut self, opc: u32, invert: bool, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.emit(
            0x0A00_0000
                | opc << 29
                | (shift as u32) << 22
                | (if invert { 1u32 << 21 } else { 0 })
                | (rm as u32) << 16
                | ((amount & 31) as u32) << 10
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn and_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(0, false, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn orr_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(1, false, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn eor_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(2, false, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn ands_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(3, false, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn bic_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(0, true, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn orn_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(1, true, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn eon_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.logical(2, true, rd, rn, rm, Shift::Lsl, 0);
    }
    pub fn and_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(0, false, rd, rn, rm, shift, amount);
    }
    pub fn orr_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(1, false, rd, rn, rm, shift, amount);
    }
    pub fn eor_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(2, false, rd, rn, rm, shift, amount);
    }
    pub fn ands_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(3, false, rd, rn, rm, shift, amount);
    }
    pub fn bic_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(0, true, rd, rn, rm, shift, amount);
    }
    pub fn orn_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(1, true, rd, rn, rm, shift, amount);
    }
    pub fn eon_w_shift(&mut self, rd: usize, rn: usize, rm: usize, shift: Shift, amount: usize) {
        self.logical(2, true, rd, rn, rm, shift, amount);
    }
    pub fn mvn_w(&mut self, rd: usize, rm: usize) {
        self.orn_w(rd, 31, rm);
    }
    pub fn tst_w(&mut self, rn: usize, rm: usize) {
        self.ands_w(31, rn, rm);
    }
    pub fn and_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x8A00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn orr_x_lsl(&mut self, rd: usize, rn: usize, rm: usize, amount: usize) {
        self.emit(
            0xAA00_0000 | (rm as u32) << 16 | ((amount & 63) as u32) << 10 | (rn as u32) << 5 | rd as u32,
        );
    }
    pub fn eor_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0xCA00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn lslv_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1AC0_2000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn lsrv_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1AC0_2400 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn asrv_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1AC0_2800 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn rorv_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1AC0_2C00 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn lsrv_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x9AC0_2400 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn lslv_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x9AC0_2000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    fn bitfield(&mut self, op: u32, rd: usize, rn: usize, immr: usize, imms: usize) {
        self.emit(
            0x1300_0000
                | op << 29
                | ((immr & 31) as u32) << 16
                | ((imms & 31) as u32) << 10
                | (rn as u32) << 5
                | rd as u32,
        );
    }
    fn bitfield64(&mut self, op: u32, rd: usize, rn: usize, immr: usize, imms: usize) {
        self.emit(
            0x9340_0000
                | op << 29
                | ((immr & 63) as u32) << 16
                | ((imms & 63) as u32) << 10
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn lsl_w(&mut self, rd: usize, rn: usize, amount: usize) {
        self.bitfield(2, rd, rn, (32 - amount) & 31, 31 - amount);
    }
    pub fn lsr_w(&mut self, rd: usize, rn: usize, amount: usize) {
        self.bitfield(2, rd, rn, amount, 31);
    }
    pub fn asr_w(&mut self, rd: usize, rn: usize, amount: usize) {
        self.bitfield(0, rd, rn, amount, 31);
    }
    pub fn ror_w(&mut self, rd: usize, rn: usize, amount: usize) {
        self.emit(
            0x1380_0000 | (rn as u32) << 16 | ((amount & 31) as u32) << 10 | (rn as u32) << 5 | rd as u32,
        );
    }
    pub fn lsr_x(&mut self, rd: usize, rn: usize, amount: usize) {
        self.bitfield64(2, rd, rn, amount, 63);
    }
    pub fn lsl_x(&mut self, rd: usize, rn: usize, amount: usize) {
        self.bitfield64(2, rd, rn, (64 - amount) & 63, 63 - amount);
    }
    pub fn ubfx_w(&mut self, rd: usize, rn: usize, lsb: usize, width: usize) {
        self.bitfield(2, rd, rn, lsb, lsb + width - 1);
    }
    pub fn sbfx_w(&mut self, rd: usize, rn: usize, lsb: usize, width: usize) {
        self.bitfield(0, rd, rn, lsb, lsb + width - 1);
    }
    pub fn bfi_w(&mut self, rd: usize, rn: usize, lsb: usize, width: usize) {
        self.bitfield(1, rd, rn, (32 - lsb) & 31, width - 1);
    }
    pub fn uxtb_w(&mut self, rd: usize, rn: usize) {
        self.bitfield(2, rd, rn, 0, 7);
    }
    pub fn uxth_w(&mut self, rd: usize, rn: usize) {
        self.bitfield(2, rd, rn, 0, 15);
    }
    pub fn sxtb_w(&mut self, rd: usize, rn: usize) {
        self.bitfield(0, rd, rn, 0, 7);
    }
    pub fn sxth_w(&mut self, rd: usize, rn: usize) {
        self.bitfield(0, rd, rn, 0, 15);
    }
    pub fn uxtw_x(&mut self, rd: usize, rn: usize) {
        self.mov_w_reg(rd, rn);
    }
    pub fn sxtw_x(&mut self, rd: usize, rn: usize) {
        self.bitfield64(0, rd, rn, 0, 31);
    }

    pub fn clz_w(&mut self, rd: usize, rn: usize) {
        self.emit(0x5AC0_1000 | (rn as u32) << 5 | rd as u32);
    }
    pub fn rbit_w(&mut self, rd: usize, rn: usize) {
        self.emit(0x5AC0_0000 | (rn as u32) << 5 | rd as u32);
    }
    pub fn rev_w(&mut self, rd: usize, rn: usize) {
        self.emit(0x5AC0_0800 | (rn as u32) << 5 | rd as u32);
    }
    pub fn rev16_w(&mut self, rd: usize, rn: usize) {
        self.emit(0x5AC0_0400 | (rn as u32) << 5 | rd as u32);
    }

    pub fn madd_w(&mut self, rd: usize, rn: usize, rm: usize, ra: usize) {
        self.emit(0x1B00_0000 | (rm as u32) << 16 | (ra as u32) << 10 | (rn as u32) << 5 | rd as u32);
    }
    pub fn msub_w(&mut self, rd: usize, rn: usize, rm: usize, ra: usize) {
        self.emit(0x1B00_8000 | (rm as u32) << 16 | (ra as u32) << 10 | (rn as u32) << 5 | rd as u32);
    }
    pub fn mul_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.madd_w(rd, rn, rm, 31);
    }
    pub fn umaddl_x(&mut self, rd: usize, rn: usize, rm: usize, ra: usize) {
        self.emit(0x9BA0_0000 | (rm as u32) << 16 | (ra as u32) << 10 | (rn as u32) << 5 | rd as u32);
    }
    pub fn smaddl_x(&mut self, rd: usize, rn: usize, rm: usize, ra: usize) {
        self.emit(0x9B20_0000 | (rm as u32) << 16 | (ra as u32) << 10 | (rn as u32) << 5 | rd as u32);
    }
    pub fn udiv_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1AC0_0800 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }
    pub fn sdiv_w(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x1AC0_0C00 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn csel_w(&mut self, rd: usize, rn: usize, rm: usize, condition: Condition) {
        self.emit(
            0x1A80_0000
                | (rm as u32) << 16
                | (condition as u32) << 12
                | (rn as u32) << 5
                | rd as u32,
        );
    }
    pub fn csinc_w(&mut self, rd: usize, rn: usize, rm: usize, condition: Condition) {
        self.emit(
            0x1A80_0400
                | (rm as u32) << 16
                | (condition as u32) << 12
                | (rn as u32) << 5
                | rd as u32,
        );
    }
    pub fn cset_w(&mut self, rd: usize, condition: Condition) {
        self.csinc_w(rd, 31, 31, condition.inverted());
    }

    pub fn mrs_nzcv(&mut self, rt: usize) {
        self.emit(0xD53B_4200 | rt as u32);
    }
    pub fn msr_nzcv(&mut self, rt: usize) {
        self.emit(0xD51B_4200 | rt as u32);
    }

    fn load_store(&mut self, size: u32, opc: u32, rt: usize, rn: usize, offset: isize) {
        let scaled = offset >> size;
        assert!(
            offset >= 0 && (scaled << size) == offset && scaled < 4096,
            "offset {offset} not encodable"
        );
        self.emit(
            0x3900_0000
                | size << 30
                | opc << 22
                | (scaled as u32) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn ldr_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(2, 1, rt, rn, offset as isize);
    }
    pub fn str_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(2, 0, rt, rn, offset as isize);
    }
    pub fn ldr_x_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(3, 1, rt, rn, offset as isize);
    }
    pub fn str_x_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(3, 0, rt, rn, offset as isize);
    }
    pub fn ldrh_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(1, 1, rt, rn, offset as isize);
    }
    pub fn strh_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(1, 0, rt, rn, offset as isize);
    }
    pub fn ldrb_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(0, 1, rt, rn, offset as isize);
    }
    pub fn strb_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(0, 0, rt, rn, offset as isize);
    }
    pub fn ldrsh_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(1, 3, rt, rn, offset as isize);
    }
    pub fn ldrsb_w_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store(0, 3, rt, rn, offset as isize);
    }

    fn load_store_register(
        &mut self,
        size: u32,
        opc: u32,
        rt: usize,
        rn: usize,
        rm: usize,
        shifted: bool,
    ) {
        self.emit(
            0x3820_6800
                | size << 30
                | opc << 22
                | (rm as u32) << 16
                | (if shifted { 1u32 << 12 } else { 0 })
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn ldr_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(2, 1, rt, rn, rm, false);
    }
    pub fn str_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(2, 0, rt, rn, rm, false);
    }
    pub fn ldrh_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(1, 1, rt, rn, rm, false);
    }
    pub fn strh_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(1, 0, rt, rn, rm, false);
    }
    pub fn ldrb_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(0, 1, rt, rn, rm, false);
    }
    pub fn strb_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(0, 0, rt, rn, rm, false);
    }
    pub fn ldrsh_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(1, 3, rt, rn, rm, false);
    }
    pub fn ldrsb_w_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(0, 3, rt, rn, rm, false);
    }

    pub fn stp_pre_index_x(&mut self, rt: usize, rt2: usize, sp_offset: isize) {
        self.emit(
            0xA980_0000
                | ((((sp_offset / 8) & 0x7F) as u32) << 15)
                | (rt2 as u32) << 10
                | 31 << 5
                | rt as u32,
        );
    }
    pub fn ldp_post_index_x(&mut self, rt: usize, rt2: usize, sp_offset: isize) {
        self.emit(
            0xA8C0_0000
                | ((((sp_offset / 8) & 0x7F) as u32) << 15)
                | (rt2 as u32) << 10
                | 31 << 5
                | rt as u32,
        );
    }

    pub fn nop(&mut self) {
        self.emit(0xD503_201F);
    }

    /// the `(immr, imms)` of `value` as an AArch64 32-bit bitmask immediate
    pub fn logical_immediate32(value: u32) -> Option<(u32, u32)> {
        if value == 0 || value == 0xFFFF_FFFF {
            return None;
        }
        let mut size: u32 = 32;
        while size > 2 {
            let half = size / 2;
            let mask: u32 = (1u32 << half) - 1;
            if value & mask != (value >> half) & mask {
                break;
            }
            size = half;
        }
        let mask: u64 = if size == 32 { 0xFFFF_FFFF } else { (1u64 << size) - 1 };
        let element = u64::from(value) & mask;
        let ones = element.count_ones();
        let pattern: u64 = (1u64 << ones) - 1;
        for rotation in 0..u64::from(size) {
            let rotated = if rotation == 0 {
                pattern
            } else {
                ((pattern >> rotation) | (pattern << (u64::from(size) - rotation))) & mask
            };
            if rotated == element {
                let imms = ((!(2 * size - 1)) & 0x3F) | (ones - 1);
                return Some((rotation as u32, imms));
            }
        }
        None
    }

    fn logical_immediate(&mut self, opc: u32, rd: usize, rn: usize, value: u32) -> bool {
        match Self::logical_immediate32(value) {
            None => false,
            Some((immr, imms)) => {
                self.emit(
                    0x1200_0000
                        | opc << 29
                        | immr << 16
                        | imms << 10
                        | (rn as u32) << 5
                        | rd as u32,
                );
                true
            }
        }
    }

    pub fn and_w_imm(&mut self, rd: usize, rn: usize, value: u32, scratch: usize) {
        if value == 0xFFFF_FFFF {
            if rd != rn {
                self.mov_w_reg(rd, rn);
            }
            return;
        }
        if value == 0 {
            self.mov_w_reg(rd, 31);
            return;
        }
        if !self.logical_immediate(0, rd, rn, value) {
            self.mov_w_imm(scratch, value);
            self.and_w(rd, rn, scratch);
        }
    }

    pub fn orr_w_imm(&mut self, rd: usize, rn: usize, value: u32, scratch: usize) {
        if value == 0 {
            if rd != rn {
                self.mov_w_reg(rd, rn);
            }
            return;
        }
        if !self.logical_immediate(1, rd, rn, value) {
            self.mov_w_imm(scratch, value);
            self.orr_w(rd, rn, scratch);
        }
    }

    pub fn eor_w_imm(&mut self, rd: usize, rn: usize, value: u32, scratch: usize) {
        if value == 0 {
            if rd != rn {
                self.mov_w_reg(rd, rn);
            }
            return;
        }
        if !self.logical_immediate(2, rd, rn, value) {
            self.mov_w_imm(scratch, value);
            self.eor_w(rd, rn, scratch);
        }
    }

    pub fn ands_w_imm(&mut self, rd: usize, rn: usize, value: u32, scratch: usize) {
        if !self.logical_immediate(3, rd, rn, value) {
            self.mov_w_imm(scratch, value);
            self.ands_w(rd, rn, scratch);
        }
    }

    pub fn add_w_any_imm(&mut self, rd: usize, rn: usize, value: u32, scratch: usize) {
        if value < 4096 {
            if value != 0 || rd != rn {
                self.add_w_imm(rd, rn, value);
            }
        } else if 0u32.wrapping_sub(value) < 4096 {
            self.sub_w_imm(rd, rn, 0u32.wrapping_sub(value));
        } else if value & 0xFFF == 0 && value >> 12 < 4096 {
            self.emit(
                0x1140_0000 | (value >> 12) << 10 | (rn as u32) << 5 | rd as u32,
            );
        } else {
            self.mov_w_imm(scratch, value);
            self.add_w(rd, rn, scratch);
        }
    }

    pub fn neg_w(&mut self, rd: usize, rm: usize) {
        self.sub_w(rd, 31, rm);
    }

    pub fn add_x_lsl(&mut self, rd: usize, rn: usize, rm: usize, amount: usize) {
        self.emit(
            0x8B00_0000 | (rm as u32) << 16 | ((amount & 63) as u32) << 10 | (rn as u32) << 5 | rd as u32,
        );
    }

    pub fn sub_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0xCB00_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn asrv_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x9AC0_2800 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn asr_x(&mut self, rd: usize, rn: usize, amount: usize) {
        self.bitfield64(0, rd, rn, amount, 63);
    }

    pub fn ubfx_x(&mut self, rd: usize, rn: usize, lsb: usize, width: usize) {
        self.bitfield64(2, rd, rn, lsb, lsb + width - 1);
    }

    pub fn ldr_w_shifted_index(&mut self, rt: usize, rn: usize, index: usize) {
        self.load_store_register(2, 1, rt, rn, index, true);
    }

    pub fn ldr_x_shifted_index(&mut self, rt: usize, rn: usize, index: usize) {
        self.load_store_register(3, 1, rt, rn, index, true);
    }

    pub fn ldr_x_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(3, 1, rt, rn, rm, false);
    }

    pub fn ldp_x(&mut self, rt: usize, rt2: usize, rn: usize, offset: isize) {
        self.emit(
            0xA940_0000
                | ((((offset / 8) & 0x7F) as u32) << 15)
                | (rt2 as u32) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn stp_x(&mut self, rt: usize, rt2: usize, rn: usize, offset: isize) {
        self.emit(
            0xA900_0000
                | ((((offset / 8) & 0x7F) as u32) << 15)
                | (rt2 as u32) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn ldp_q(&mut self, rt: usize, rt2: usize, rn: usize, offset: isize) {
        self.emit(
            0xAD40_0000
                | ((((offset / 16) & 0x7F) as u32) << 15)
                | (rt2 as u32) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn stp_q(&mut self, rt: usize, rt2: usize, rn: usize, offset: isize) {
        self.emit(
            0xAD00_0000
                | ((((offset / 16) & 0x7F) as u32) << 15)
                | (rt2 as u32) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn bic_x(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x8A20_0000 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    fn load_store_vector(&mut self, base: u32, scale: usize, rt: usize, rn: usize, offset: usize) {
        let scaled = offset >> scale;
        assert!(
            (scaled << scale) == offset && scaled < 4096,
            "offset {offset} not encodable"
        );
        self.emit(base | (scaled as u32) << 10 | (rn as u32) << 5 | rt as u32);
    }

    pub fn ldr_s_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store_vector(0xBD40_0000, 2, rt, rn, offset);
    }
    pub fn str_s_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store_vector(0xBD00_0000, 2, rt, rn, offset);
    }
    pub fn ldr_d_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store_vector(0xFD40_0000, 3, rt, rn, offset);
    }
    pub fn str_d_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store_vector(0xFD00_0000, 3, rt, rn, offset);
    }
    pub fn ldr_q_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store_vector(0x3DC0_0000, 4, rt, rn, offset);
    }
    pub fn str_q_imm(&mut self, rt: usize, rn: usize, offset: usize) {
        self.load_store_vector(0x3D80_0000, 4, rt, rn, offset);
    }

    pub fn ldr_d_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.emit(0xFC60_6800 | (rm as u32) << 16 | (rn as u32) << 5 | rt as u32);
    }
    pub fn str_d_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.emit(0xFC20_6800 | (rm as u32) << 16 | (rn as u32) << 5 | rt as u32);
    }
    pub fn ldr_q_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.emit(0x3CE0_6800 | (rm as u32) << 16 | (rn as u32) << 5 | rt as u32);
    }
    pub fn str_q_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.emit(0x3CA0_6800 | (rm as u32) << 16 | (rn as u32) << 5 | rt as u32);
    }

    pub fn str_x_reg(&mut self, rt: usize, rn: usize, rm: usize) {
        self.load_store_register(3, 0, rt, rn, rm, false);
    }

    pub fn float_op(&mut self, op: FloatOperation, double: bool, rd: usize, rn: usize, rm: usize) {
        self.emit(
            (op as u32)
                | (if double { 1u32 << 22 } else { 0 })
                | (rm as u32) << 16
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn fcmp(&mut self, double: bool, rn: usize, rm: Option<usize>) {
        let rm_value = rm.unwrap_or(0) as u32;
        self.emit(
            0x1E20_2000
                | (if double { 1u32 << 22 } else { 0 })
                | rm_value << 16
                | (rn as u32) << 5
                | (if rm.is_none() { 8 } else { 0 }),
        );
    }

    pub fn fcvt(&mut self, to_double: bool, rd: usize, rn: usize) {
        self.emit(
            (if to_double { 0x1E22_C000 } else { 0x1E62_4000 })
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn convert(&mut self, op: Conversion, double: bool, rd: usize, rn: usize) {
        self.emit(
            (op as u32)
                | (if double { 1u32 << 22 } else { 0 })
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn fmov_d_x(&mut self, rd: usize, rn: usize) {
        self.emit(0x9E67_0000 | (rn as u32) << 5 | rd as u32);
    }
    pub fn fmov_x_d(&mut self, rd: usize, rn: usize) {
        self.emit(0x9E66_0000 | (rn as u32) << 5 | rd as u32);
    }
    pub fn fmov_w_s(&mut self, rd: usize, rn: usize) {
        self.emit(0x1E26_0000 | (rn as u32) << 5 | rd as u32);
    }

    pub fn mrs_fpcr(&mut self, rt: usize) {
        self.emit(0xD53B_4400 | rt as u32);
    }
    pub fn msr_fpcr(&mut self, rt: usize) {
        self.emit(0xD51B_4400 | rt as u32);
    }
    pub fn mrs_fpsr(&mut self, rt: usize) {
        self.emit(0xD53B_4420 | rt as u32);
    }
    pub fn msr_fpsr(&mut self, rt: usize) {
        self.emit(0xD51B_4420 | rt as u32);
    }

    pub fn vector3(
        &mut self,
        op: VectorOperation,
        q: bool,
        size: usize,
        rd: usize,
        rn: usize,
        rm: usize,
    ) {
        self.emit(
            (op as u32)
                | (if q { 1u32 << 30 } else { 0 })
                | (size as u32) << 22
                | (rm as u32) << 16
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn vector_unary(
        &mut self,
        op: VectorUnaryOperation,
        q: bool,
        size: usize,
        rd: usize,
        rn: usize,
    ) {
        self.emit(
            (op as u32)
                | (if q { 1u32 << 30 } else { 0 })
                | (size as u32) << 22
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn vector_shift(
        &mut self,
        op: VectorShift,
        q: bool,
        esize: usize,
        amount: usize,
        rd: usize,
        rn: usize,
    ) {
        let immhb = if op.is_left() { esize + amount } else { 2 * esize - amount };
        assert!(
            immhb >= esize && immhb < 2 * esize,
            "shift not encodable"
        );
        self.emit(
            (op as u32)
                | (if q { 1u32 << 30 } else { 0 })
                | (immhb as u32) << 16
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn vector_element(
        &mut self,
        op: VectorByElement,
        q: bool,
        size: usize,
        rd: usize,
        rn: usize,
        rm: usize,
        index: usize,
    ) {
        let h: u32;
        let l: u32;
        let m: u32;
        if size == 1 {
            assert!(rm < 16 && index < 8);
            h = ((index >> 2) & 1) as u32;
            l = ((index >> 1) & 1) as u32;
            m = (index & 1) as u32;
        } else {
            assert!(index < 4);
            h = ((index >> 1) & 1) as u32;
            l = (index & 1) as u32;
            m = (rm >> 4) as u32;
        }
        let size_bits: u32 = if op == VectorByElement::Fmul { 0 } else { (size as u32) << 22 };
        self.emit(
            (op as u32)
                | (if q { 1u32 << 30 } else { 0 })
                | size_bits
                | l << 21
                | m << 20
                | ((rm & 15) as u32) << 16
                | h << 11
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn ext(&mut self, q: bool, rd: usize, rn: usize, rm: usize, index: usize) {
        self.emit(
            0x2E00_0000
                | (if q { 1u32 << 30 } else { 0 })
                | (rm as u32) << 16
                | (index as u32) << 11
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn structure_multiple(&mut self, kind: usize, load: bool, esize: usize, rt: usize, rn: usize) {
        let opcode: u32 = match kind {
            1 => 0b0111,
            2 => 0b1000,
            3 => 0b0100,
            4 => 0b0000,
            _ => panic!("kind 1...4"),
        };
        let size: u32 = match esize {
            8 => 0,
            16 => 1,
            32 => 2,
            64 => 3,
            _ => panic!("esize 8...64"),
        };
        self.emit(
            0x0C00_0000
                | (if load { 1u32 << 22 } else { 0 })
                | ((opcode << 2) | size) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn structure_lane(
        &mut self,
        kind: usize,
        load: bool,
        esize: usize,
        index: usize,
        rt: usize,
        rn: usize,
    ) {
        let field: u32;
        let q: u32;
        match esize {
            8 => {
                field = index as u32;
                q = 0;
            }
            16 => {
                field = 16 | (index as u32) << 1;
                q = 0;
            }
            32 => {
                field = 32 | (index as u32) << 2;
                q = 0;
            }
            64 => {
                field = 33;
                q = index as u32;
            }
            _ => panic!("esize 8...64"),
        }
        let opc2: u32 = if kind == 2 || kind == 4 { 1 << 21 } else { 0 };
        let opc3: u32 = if kind == 3 || kind == 4 { 1 << 13 } else { 0 };
        self.emit(
            0x0D00_0000
                | (if load { 1u32 << 22 } else { 0 })
                | opc2
                | opc3
                | q << 30
                | field << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn structure_replicate(&mut self, kind: usize, esize: usize, rt: usize, rn: usize) {
        let opc2: u32 = if kind == 2 || kind == 4 { 1 << 21 } else { 0 };
        let opc3: u32 = if kind == 3 || kind == 4 { 1 << 13 } else { 0 };
        let size: u32 = match esize {
            8 => 0,
            16 => 1,
            32 => 2,
            64 => 3,
            _ => panic!("esize 8...64"),
        };
        self.emit(
            0x0D00_0000
                | 1 << 22
                | opc2
                | opc3
                | (48 | size) << 10
                | (rn as u32) << 5
                | rt as u32,
        );
    }

    pub fn tbl(&mut self, q: bool, extends: bool, rd: usize, rn: usize, length: usize, rm: usize) {
        let opcode: u32 = 0x0E00_0000
            | (if q { 1u32 << 30 } else { 0 })
            | (if extends { 1u32 << 12 } else { 0 });
        let table = ((length - 1) as u32) << 13 | (rn as u32) << 5;
        self.emit(opcode | (rm as u32) << 16 | table | rd as u32);
    }

    pub fn dup_element(&mut self, q: bool, rd: usize, rn: usize, imm5: usize) {
        self.emit(
            0x0E00_0400
                | (if q { 1u32 << 30 } else { 0 })
                | (imm5 as u32) << 16
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn dup_general(&mut self, q: bool, rd: usize, rn: usize, imm5: usize) {
        self.emit(
            0x0E00_0C00
                | (if q { 1u32 << 30 } else { 0 })
                | (imm5 as u32) << 16
                | (rn as u32) << 5
                | rd as u32,
        );
    }

    pub fn add_scalar_d(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x5EE0_8400 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn sub_scalar_d(&mut self, rd: usize, rn: usize, rm: usize) {
        self.emit(0x7EE0_8400 | (rm as u32) << 16 | (rn as u32) << 5 | rd as u32);
    }

    pub fn b_word_delta(&mut self, delta: i64) {
        assert!(delta >= -(1 << 25) && delta < (1 << 25), "branch out of range");
        self.emit(0x1400_0000 | (delta as u32) & 0x03FF_FFFF);
    }

    pub fn bl_word_delta(&mut self, delta: i64) {
        assert!(delta >= -(1 << 25) && delta < (1 << 25), "branch out of range");
        self.emit(0x9400_0000 | (delta as u32) & 0x03FF_FFFF);
    }

    pub fn br(&mut self, rn: usize) {
        self.emit(0xD61F_0000 | (rn as u32) << 5);
    }

    pub fn brk(&mut self, imm: u16) {
        self.emit(0xD420_0000 | (imm as u32) << 5);
    }

    pub fn finalized_words(&mut self) -> Vec<u32> {
        self.finalize();
        self.words.clone()
    }

    pub fn position(&self) -> usize {
        self.words.len()
    }

    pub fn offset_of(&self, label: Label) -> Option<usize> {
        self.label_offsets[label.id]
    }
}
