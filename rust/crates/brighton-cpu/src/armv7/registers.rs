//! The 16 architectural registers plus the banked SP/LR/SPSR words and the
//! VFP/NEON extension register file, ported from `Registers.swift` and
//! `NEONRegisters.swift`.

use std::collections::BTreeMap;

use std::ops::{Index, IndexMut};

/// The VFPv3/NEON extension register file: 32 64-bit `D` registers
/// (`D0`-`D31`), each pair also addressable as one 128-bit `Q` register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeonRegisters {
    d: [u64; 32],
}

impl NeonRegisters {
    pub fn new() -> Self {
        Self { d: [0; 32] }
    }

    pub fn get(&self, index: usize) -> u64 {
        assert!(index < 32, "D register index out of range: {index}");
        self.d[index]
    }

    pub fn set(&mut self, index: usize, value: u64) {
        assert!(index < 32, "D register index out of range: {index}");
        self.d[index] = value;
    }

    /// Single-precision `S` registers alias the low 16 `D` registers:
    /// `S(2n)` is the low half of `D(n)`, `S(2n+1)` the high half.
    pub fn single(&self, index: usize) -> u32 {
        assert!(index < 32, "S register index out of range: {index}");
        let low = index & 1 == 0;
        let d = self.d[index / 2];
        if low {
            d as u32
        } else {
            (d >> 32) as u32
        }
    }

    pub fn set_single(&mut self, index: usize, value: u32) {
        assert!(index < 32, "S register index out of range: {index}");
        let low = index & 1 == 0;
        let d = &mut self.d[index / 2];
        if low {
            *d = (*d & 0xFFFF_FFFF_0000_0000) | value as u64;
        } else {
            *d = (*d & 0x0000_0000_FFFF_FFFF) | ((value as u64) << 32);
        }
    }
}

impl Default for NeonRegisters {
    fn default() -> Self {
        Self::new()
    }
}

impl Index<usize> for NeonRegisters {
    type Output = u64;
    fn index(&self, index: usize) -> &u64 {
        assert!(index < 32, "D register index out of range: {index}");
        &self.d[index]
    }
}

impl IndexMut<usize> for NeonRegisters {
    fn index_mut(&mut self, index: usize) -> &mut u64 {
        assert!(index < 32, "D register index out of range: {index}");
        &mut self.d[index]
    }
}

/// The 16 architectural registers ARM code addresses directly: r0-r12
/// general purpose, r13 (SP), r14 (LR), r15 (PC), plus the per-mode banks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registers {
    gpr: [u32; 16],
    banked_sp: [u32; 32],
    banked_lr: [u32; 32],
    saved_status: [u32; 32],
    pub(crate) bank_presence: [u32; 3],
    pub(crate) fiq_bank: [u32; 5],
    pub(crate) shared_bank: [u32; 5],
}

impl Registers {
    pub const PC_INDEX: usize = 15;
    pub const LR_INDEX: usize = 14;
    pub const SP_INDEX: usize = 13;

    pub fn new() -> Self {
        Self {
            gpr: [0; 16],
            banked_sp: [0; 32],
            banked_lr: [0; 32],
            saved_status: [0; 32],
            bank_presence: [0; 3],
            fiq_bank: [0; 5],
            shared_bank: [0; 5],
        }
    }

    #[inline]
    fn bank_index(mode_bits: u32) -> usize {
        assert!(mode_bits <= 0x1F, "processor mode must fit five bits");
        mode_bits as usize
    }

    #[inline]
    pub fn banked_stack_pointer(&self, mode_bits: u32) -> u32 {
        self.banked_sp[Self::bank_index(mode_bits)]
    }

    #[inline]
    pub fn set_banked_stack_pointer(&mut self, value: u32, mode_bits: u32) {
        let index = Self::bank_index(mode_bits);
        self.banked_sp[index] = value;
        self.bank_presence[0] |= 1 << mode_bits;
    }

    #[inline]
    pub fn banked_link_register(&self, mode_bits: u32) -> u32 {
        self.banked_lr[Self::bank_index(mode_bits)]
    }

    #[inline]
    pub fn set_banked_link_register(&mut self, value: u32, mode_bits: u32) {
        let index = Self::bank_index(mode_bits);
        self.banked_lr[index] = value;
        self.bank_presence[1] |= 1 << mode_bits;
    }

    #[inline]
    pub fn saved_program_status(&self, mode_bits: u32) -> Option<u32> {
        let index = Self::bank_index(mode_bits);
        if self.bank_presence[2] & (1 << mode_bits) == 0 {
            None
        } else {
            Some(self.saved_status[index])
        }
    }

    #[inline]
    pub fn set_saved_program_status(&mut self, value: u32, mode_bits: u32) {
        let index = Self::bank_index(mode_bits);
        self.saved_status[index] = value;
        self.bank_presence[2] |= 1 << mode_bits;
    }

    #[inline]
    pub fn pc(&self) -> u32 {
        self.gpr[15]
    }

    #[inline]
    pub fn set_pc(&mut self, value: u32) {
        self.gpr[15] = value;
    }

    #[inline]
    pub fn lr(&self) -> u32 {
        self.gpr[14]
    }

    #[inline]
    pub fn set_lr(&mut self, value: u32) {
        self.gpr[14] = value;
    }

    #[inline]
    pub fn sp(&self) -> u32 {
        self.gpr[13]
    }

    #[inline]
    pub fn set_sp(&mut self, value: u32) {
        self.gpr[13] = value;
    }

    /// The value an instruction sees when it reads r15 as an operand:
    /// the address of the instruction currently executing, plus 8.
    #[inline]
    pub fn pc_for_operand_read(&self) -> u32 {
        self.pc().wrapping_add(4)
    }

    pub fn reset(&mut self) {
        self.gpr = [0; 16];
    }

    /// Diagnostic snapshots for the banked SP/LR words: mode bits -> value,
    /// only modes whose bank has been populated.
    pub fn banked_sp_snapshot(&self) -> BTreeMap<u32, u32> {
        let mut result = BTreeMap::new();
        for mode in 0..32u32 {
            if self.bank_presence[0] & (1 << mode) != 0 {
                result.insert(mode, self.banked_sp[mode as usize]);
            }
        }
        result
    }

    pub fn banked_lr_snapshot(&self) -> BTreeMap<u32, u32> {
        let mut result = BTreeMap::new();
        for mode in 0..32u32 {
            if self.bank_presence[1] & (1 << mode) != 0 {
                result.insert(mode, self.banked_lr[mode as usize]);
            }
        }
        result
    }

    pub fn fiq_r8_to_r12(&self) -> [u32; 5] {
        self.fiq_bank
    }

    pub fn shared_r8_to_r12(&self) -> [u32; 5] {
        self.shared_bank
    }
}

impl Default for Registers {
    fn default() -> Self {
        Self::new()
    }
}

impl Index<usize> for Registers {
    type Output = u32;
    fn index(&self, index: usize) -> &u32 {
        assert!(index < 16, "Register index out of range: {index}");
        &self.gpr[index]
    }
}

impl IndexMut<usize> for Registers {
    fn index_mut(&mut self, index: usize) -> &mut u32 {
        assert!(index < 16, "Register index out of range: {index}");
        &mut self.gpr[index]
    }
}
