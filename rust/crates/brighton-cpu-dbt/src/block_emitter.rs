//! `BlockEmitter`, ported from `engine/cpu/dbt/BlockEmitter.swift`.

use std::collections::HashMap;

use crate::a64_assembler::{A64Assembler, Condition, FloatOperation, Label, VectorByElement, VectorOperation, VectorShift, VectorUnaryOperation};
use crate::arm_instruction::*;
use crate::constants::{cpu, registers, Context, Host};
use crate::shifter::ARMCondition;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relocation {
    Branch { index: usize, target: usize },
    Slot { index: usize, local: usize },
}

pub struct BlockEmitter {
    pub a: A64Assembler,
    pub dispatch_word: usize,
    pub dispatch_link_word: usize,
    pub exit_word: usize,
    pub interpret_word: usize,
    pub refill_thunks: Vec<usize>,
    pub thumb: bool,
    pub page: u32,
    pub link_slots: Vec<usize>,
    pub successors: Vec<u32>,
    pub count: usize,
    pub pc_read: u32,
    stubs: Vec<Stub>,
    pub relocations: Vec<Relocation>,
    refills: Vec<Refill>,
    pending_resumes: Vec<Label>,
    vector_unit_checked: bool,
    pub snippets: HashMap<u32, (usize, u32)>,
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
enum Stub {
    StateExit { label: Label, pc: u32, executed: usize },
    Deopt { label: Label, pc: u32, it_state: u8, executed: usize },
    Interpret { label: Label, pc: u32, next: u32, executed: usize, resume: Label },
    Jump { label: Label, pc: u32, thumb: bool, executed: usize },
    Leave { label: Label, executed: usize },
}

struct Refill {
    slow: Label,
    miss: Label,
    retry: Label,
    thunk: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carry {
    Keep,
    Register(usize),
    Constant(bool),
}

pub fn a64_condition(condition: ARMCondition) -> Condition {
    match condition {
        ARMCondition::Equal => Condition::Eq,
        ARMCondition::NotEqual => Condition::Ne,
        ARMCondition::CarrySet => Condition::Hs,
        ARMCondition::CarryClear => Condition::Lo,
        ARMCondition::Negative => Condition::Mi,
        ARMCondition::PositiveOrZero => Condition::Pl,
        ARMCondition::Overflow => Condition::Vs,
        ARMCondition::NoOverflow => Condition::Vc,
        ARMCondition::UnsignedHigher => Condition::Hi,
        ARMCondition::UnsignedLowerOrSame => Condition::Ls,
        ARMCondition::GreaterOrEqual => Condition::Ge,
        ARMCondition::LessThan => Condition::Lt,
        ARMCondition::GreaterThan => Condition::Gt,
        ARMCondition::LessOrEqual => Condition::Le,
        ARMCondition::Always => Condition::Al,
        ARMCondition::Never => Condition::Al,
    }
}

impl BlockEmitter {
    pub fn new(
        dispatch_word: usize,
        dispatch_link_word: usize,
        exit_word: usize,
        interpret_word: usize,
        thumb: bool,
        page: u32,
        counter_address: Option<u64>,
        refill_thunks: Vec<usize>,
    ) -> Self {
        let mut a = A64Assembler::new();
        if let Some(counter) = counter_address {
            a.mov_x_imm(9, counter);
            a.ldr_x_imm(10, 9, 0);
            a.add_x_imm(10, 10, 1);
            a.str_x_imm(10, 9, 0);
        }
        Self {
            a,
            dispatch_word,
            dispatch_link_word,
            exit_word,
            interpret_word,
            refill_thunks,
            thumb,
            page,
            link_slots: Vec::new(),
            successors: Vec::new(),
            count: 0,
            pc_read: 0,
            stubs: Vec::new(),
            relocations: Vec::new(),
            refills: Vec::new(),
            pending_resumes: Vec::new(),
            vector_unit_checked: false,
            snippets: HashMap::new(),
        }
    }

    fn branch(&mut self, to_word: usize) {
        self.relocations.push(Relocation::Branch {
            index: self.a.position(),
            target: to_word,
        });
        self.a.b_word_delta(0);
    }

    pub fn load(&mut self, host: usize, ios: usize) {
        if ios == 15 {
            self.a.mov_w_imm(host, self.pc_read);
        } else {
            self.a.load_register_word(host, Host::REGISTERS, ios * 4);
        }
    }

    pub fn store(&mut self, ios: usize, host: usize) {
        assert!(ios != 15, "r15 writes are branches");
        self.a.str_w_imm(host, Host::REGISTERS, ios * 4);
    }

    pub fn read(&mut self, host: usize, ios: usize, pc_value: u32) {
        if ios == 15 {
            self.a.mov_w_imm(host, pc_value);
        } else {
            self.load(host, ios);
        }
    }

    pub fn constant(&mut self, host: usize, value: u32) {
        self.a.mov_w_imm(host, value);
    }

    pub fn set_nz(&mut self, result: usize, carry: Carry) {
        self.a.mrs_nzcv(13);
        match carry {
            Carry::Keep => {}
            Carry::Register(r) => self.a.bfi_w(13, r, 29, 1),
            Carry::Constant(true) => self.a.orr_w_imm(13, 13, 0x2000_0000, 15),
            Carry::Constant(false) => self.a.and_w_imm(13, 13, 0x1000_0000, 15),
        }
        self.a.tst_w(result, result);
        self.a.mrs_nzcv(14);
        self.a.bfi_w(14, 13, 0, 30);
        self.a.msr_nzcv(14);
    }

    pub fn carry_flag(&mut self, host: usize) {
        self.a.mrs_nzcv(host);
        self.a.ubfx_w(host, host, 29, 1);
    }

    pub fn save_flags(&mut self) {
        self.a.mrs_nzcv(13);
    }

    pub fn restore_flags(&mut self) {
        self.a.msr_nzcv(13);
    }

    pub fn skip_unless(&mut self, condition: ARMCondition) -> Option<Label> {
        if condition == ARMCondition::Always {
            return None;
        }
        let skip = self.a.new_label();
        if condition == ARMCondition::Never {
            self.a.b(skip);
        } else {
            self.a.b_cond(a64_condition(condition).inverted(), skip);
        }
        Some(skip)
    }

    pub fn bind(&mut self, label: Option<Label>) {
        if let Some(label) = label {
            self.a.bind(label);
        }
    }

    pub fn slow_path(&mut self, pc: u32, next: u32, it_state: u8) -> Label {
        let label = self.a.new_label();
        if it_state == 0 {
            let resume = self.a.new_label();
            self.pending_resumes.push(resume);
            self.stubs.push(Stub::Interpret {
                label,
                pc,
                next,
                executed: self.count,
                resume,
            });
        } else {
            self.stubs.push(Stub::Deopt {
                label,
                pc,
                it_state,
                executed: self.count,
            });
        }
        label
    }

    pub fn bind_resumes(&mut self) -> bool {
        let any = !self.pending_resumes.is_empty();
        for label in self.pending_resumes.drain(..) {
            self.a.bind(label);
        }
        any
    }

    pub fn interpret(&mut self, pc: u32, next: u32) {
        self.emit_interpret_call(pc, next, self.count);
    }

    fn emit_interpret_call(&mut self, pc: u32, next: u32, executed: usize) {
        self.a.mov_w_imm(9, pc);
        self.a.mov_w_imm(1, next);
        self.a.mov_w_imm(15, executed as u32);
        self.relocations.push(Relocation::Branch {
            index: self.a.position(),
            target: self.interpret_word,
        });
        self.a.bl_word_delta(0);
    }

    pub fn jump(&mut self, pc: u32, thumb: bool) {
        self.exit(pc, thumb, self.count + 1);
    }

    fn exit(&mut self, pc: u32, thumb: bool, executed: usize) {
        if executed > 0 {
            self.a.add_x_imm(Host::RETIRED, Host::RETIRED, executed as u32);
        }
        if pc & 0xFFFF_F000 != self.page || thumb != self.thumb {
            self.a.mov_w_imm(0, pc);
            self.a.mov_w_imm(1, if thumb { 1 } else { 0 });
            self.branch(self.dispatch_word);
            return;
        }
        if !self.successors.contains(&pc) {
            self.successors.push(pc);
        }
        let unlinked = self.a.new_label();
        self.a.sub_x(9, Host::LIMIT, Host::RETIRED);
        self.a.cbz_x(9, unlinked);
        self.a.tbnz(9, 63, unlinked);
        let slot = self.a.position();
        self.link_slots.push(slot);
        self.a.b(unlinked);
        self.a.bind(unlinked);
        self.a.mov_w_imm(0, pc);
        self.a.mov_w_imm(1, if thumb { 1 } else { 0 });
        self.relocations.push(Relocation::Slot {
            index: self.a.position(),
            local: slot,
        });
        self.a.movz_w(2, 0, 0);
        self.a.movk_w(2, 0, 16);
        self.branch(self.dispatch_link_word);
    }

    pub fn jump_label(&mut self, pc: u32, thumb: bool) -> Label {
        let label = self.a.new_label();
        self.stubs.push(Stub::Jump {
            label,
            pc,
            thumb,
            executed: self.count + 1,
        });
        label
    }

    pub fn jump_dynamic(&mut self) {
        self.a.add_x_imm(Host::RETIRED, Host::RETIRED, (self.count + 1) as u32);
        self.branch(self.dispatch_word);
    }

    pub fn fall_through(&mut self, pc: u32, thumb: bool) {
        self.exit(pc, thumb, self.count);
    }

    pub fn locate(&mut self, address: usize, width: usize, access: Access, deopt: Label) {
        let tags = if access == Access::Read { Host::READ_TAGS } else { Host::WRITE_TAGS };
        let hosts = if access == Access::Read { Host::READ_HOSTS } else { Host::WRITE_HOSTS };
        let thunk = if self.refill_thunks.is_empty() || address >= cpu::REFILL_REGISTERS {
            None
        } else {
            let index = (if access == Access::Read { 0 } else { 1 }) * cpu::REFILL_REGISTERS + address;
            Some(self.refill_thunks[index])
        };
        let retry = self.a.new_label();
        let miss = if thunk.is_none() { deopt } else { self.a.new_label() };
        self.a.bind(retry);
        self.a.lsr_w(9, address, 12);
        self.a.eor_w(9, 9, Host::ASID_MIX);
        self.a.and_w_imm(9, 9, (cpu::TLB_ENTRIES - 1) as u32, 15);
        self.a.ldr_w_shifted_index(10, tags, 9);
        self.a.and_w_imm(11, address, 0xFFFF_F000, 15);
        self.a.orr_w(11, 11, Host::ASID_TAG);
        self.a.eor_w(10, 10, 11);
        self.a.cbnz_w(10, miss);
        if let Some(thunk) = thunk {
            self.refills.push(Refill { slow: deopt, miss, retry, thunk });
        }
        self.a.ldr_x_shifted_index(10, hosts, 9);
        self.a.cbz_x(10, deopt);
        self.a.and_w_imm(11, address, 0xFFF, 15);
        if width > 1 {
            self.a.add_w_imm(12, 11, (width - 1) as u32);
            self.a.tbnz(12, 12, deopt);
        }
    }

    pub fn load_memory(&mut self, host: usize, address: usize, width: usize, signed: bool, deopt: Label) {
        self.locate(address, width, Access::Read, deopt);
        match (width, signed) {
            (1, false) => self.a.ldrb_w_reg(host, 10, 11),
            (1, true) => self.a.ldrsb_w_reg(host, 10, 11),
            (2, false) => self.a.ldrh_w_reg(host, 10, 11),
            (2, true) => self.a.ldrsh_w_reg(host, 10, 11),
            _ => self.a.ldr_w_reg(host, 10, 11),
        }
    }

    pub fn store_memory(&mut self, host: usize, address: usize, width: usize, deopt: Label) {
        self.locate(address, width, Access::Write, deopt);
        match width {
            1 => self.a.strb_w_reg(host, 10, 11),
            2 => self.a.strh_w_reg(host, 10, 11),
            _ => self.a.str_w_reg(host, 10, 11),
        }
    }

    pub fn locate_run(&mut self, address: usize, width: usize, access: Access, deopt: Label) {
        self.locate(address, width, access, deopt);
        self.a.add_x(10, 10, 11);
    }

    pub fn load_exclusive(
        &mut self,
        rt: usize,
        rt2: Option<usize>,
        rn: usize,
        offset: u32,
        size: usize,
        slow: Label,
    ) {
        self.load(1, rn);
        self.a.add_w_any_imm(1, 1, offset, 15);
        if let Some(rt2) = rt2 {
            self.locate_run(1, 8, Access::Read, slow);
            self.a.ldr_w_imm(4, 10, 0);
            self.a.ldr_w_imm(5, 10, 4);
            self.store(rt, 4);
            self.store(rt2, 5);
        } else {
            self.load_memory(0, 1, size, false, slow);
            self.store(rt, 0);
        }
        self.a.str_w_imm(1, Host::CONTEXT, Context::MONITOR_ADDRESS);
        self.a.mov_w_imm(9, 1);
        self.a.str_w_imm(9, Host::CONTEXT, Context::MONITOR_VALID);
    }

    pub fn store_exclusive(
        &mut self,
        rd: usize,
        rt: usize,
        rt2: Option<usize>,
        rn: usize,
        offset: u32,
        size: usize,
        slow: Label,
    ) {
        let fail = self.a.new_label();
        let done = self.a.new_label();
        self.load(1, rn);
        self.a.add_w_any_imm(1, 1, offset, 15);
        self.a.ldr_w_imm(9, Host::CONTEXT, Context::MONITOR_VALID);
        self.a.cbz_w(9, fail);
        self.a.ldr_w_imm(9, Host::CONTEXT, Context::MONITOR_ADDRESS);
        self.a.eor_w(9, 9, 1);
        self.a.cbnz_w(9, fail);
        if let Some(rt2) = rt2 {
            self.locate_run(1, 8, Access::Write, slow);
            self.load(4, rt);
            self.load(5, rt2);
            self.a.str_w_imm(4, 10, 0);
            self.a.str_w_imm(5, 10, 4);
        } else {
            self.load(0, rt);
            self.store_memory(0, 1, size, slow);
        }
        self.a.str_w_imm(31, Host::CONTEXT, Context::MONITOR_VALID);
        self.store(rd, 31);
        self.a.b(done);
        self.a.bind(fail);
        self.a.str_w_imm(31, Host::CONTEXT, Context::MONITOR_VALID);
        self.a.mov_w_imm(2, 1);
        self.store(rd, 2);
        self.a.bind(done);
    }

    pub fn clear_exclusive(&mut self) {
        self.a.str_w_imm(31, Host::CONTEXT, Context::MONITOR_VALID);
    }

    pub fn read_thread_id(&mut self, instruction: &CoprocessorRegisterTransferInstruction) -> bool {
        if !(instruction.is_load
            && instruction.coprocessor == 15
            && instruction.opc1 == 0
            && instruction.crn == 13
            && instruction.crm == 0
            && (2..=4).contains(&instruction.opc2)
            && instruction.rt != 15)
        {
            return false;
        }
        self.a.ldr_w_imm(0, Host::CONTEXT, Context::THREAD_ID + (instruction.opc2 - 2) * 4);
        self.store(instruction.rt, 0);
        true
    }

    pub fn begin_saturation(&mut self) {
        self.a.msr_fpsr(31);
    }

    pub fn end_saturation(&mut self) {
        self.a.mrs_fpsr(9);
        self.a.ldr_w_imm(10, Host::REGISTERS, registers::FPSCR_OFFSET);
        self.a.orr_w(10, 10, 9);
        self.a.str_w_imm(10, Host::REGISTERS, registers::FPSCR_OFFSET);
    }

    pub fn read_cpsr(&mut self, rd: usize) {
        self.a.mrs_nzcv(0);
        self.a.ldr_w_imm(1, Host::CONTEXT, Context::CPSR_CONTROL);
        self.a.orr_w(0, 0, 1);
        self.store(rd, 0);
    }

    pub fn mask_interrupts(&mut self, abort: bool, irq: bool, fiq: bool) {
        let bits: u32 = (if abort { 0x100 } else { 0 })
            | (if irq { 0x80 } else { 0 })
            | (if fiq { 0x40 } else { 0 });
        let user = self.a.new_label();
        self.a.ldr_w_imm(0, Host::CONTEXT, Context::CPSR_CONTROL);
        self.a.and_w_imm(1, 0, 0x1F, 15);
        self.a.eor_w_imm(1, 1, 0x10, 15);
        self.a.cbz_w(1, user);
        self.a.orr_w_imm(0, 0, bits, 15);
        self.a.str_w_imm(0, Host::CONTEXT, Context::CPSR_CONTROL);
        self.a.bind(user);
    }

    pub fn load_s(&mut self, v: usize, s: usize) {
        self.a.ldr_s_imm(v, Host::REGISTERS, registers::EXTENSION_OFFSET + 4 * s);
    }

    pub fn store_s(&mut self, s: usize, v: usize) {
        self.a.str_s_imm(v, Host::REGISTERS, registers::EXTENSION_OFFSET + 4 * s);
    }

    pub fn load_d(&mut self, v: usize, d: usize) {
        self.a.ldr_d_imm(v, Host::REGISTERS, registers::EXTENSION_OFFSET + 8 * d);
    }

    pub fn store_d(&mut self, d: usize, v: usize) {
        self.a.str_d_imm(v, Host::REGISTERS, registers::EXTENSION_OFFSET + 8 * d);
    }

    pub fn load_vector(&mut self, v: usize, d: usize, quad: bool) {
        if quad {
            self.a.ldr_q_imm(v, Host::REGISTERS, registers::EXTENSION_OFFSET + 8 * d);
        } else {
            self.load_d(v, d);
        }
    }

    pub fn store_vector(&mut self, d: usize, v: usize, quad: bool) {
        if quad {
            self.a.str_q_imm(v, Host::REGISTERS, registers::EXTENSION_OFFSET + 8 * d);
        } else {
            self.store_d(d, v);
        }
    }

    pub fn require_vector_unit(&mut self, pc: u32, it_state: u8) {
        if self.vector_unit_checked {
            return;
        }
        self.vector_unit_checked = true;
        let leave = self.deopt(pc, it_state);
        self.a.ldr_w_imm(9, Host::CONTEXT, Context::VECTOR_READY);
        self.a.cbz_w(9, leave);
    }

    pub fn deopt(&mut self, pc: u32, it_state: u8) -> Label {
        let label = self.a.new_label();
        self.stubs.push(Stub::Deopt {
            label,
            pc,
            it_state,
            executed: self.count,
        });
        label
    }

    pub fn leave_after(&mut self, pc: u32) {
        let label = self.a.new_label();
        self.stubs.push(Stub::StateExit {
            label,
            pc,
            executed: self.count + 1,
        });
        self.a.b(label);
    }

    pub fn coprocessor_transfer(
        &mut self,
        i: &CoprocessorRegisterTransferInstruction,
        pc: u32,
        next: u32,
        it_state: u8,
    ) {
        if crate::arm_translator::is_cache_maintenance(i) || self.read_thread_id(i) {
            return;
        }
        if crate::arm_translator::is_fpexc_read(i) {
            let slow = self.slow_path(pc, next, it_state);
            self.a.ldr_w_imm(0, Host::CONTEXT, Context::CPSR_CONTROL);
            self.a.and_w_imm(0, 0, 0x1F, 15);
            self.a.eor_w_imm(0, 0, 0x10, 15);
            self.a.cbz_w(0, slow);
            self.a.ldr_w_imm(0, Host::REGISTERS, registers::FPEXC_OFFSET);
            self.store(i.rt, 0);
        } else if crate::arm_translator::is_cp15_write(i) {
            self.load(0, i.rt);
            let offset = if i.crn == 2 {
                if i.opc2 == 0 { Context::TTBR0 } else { Context::TTBCR }
            } else if i.opc2 == 1 {
                Context::CONTEXT_ID
            } else {
                Context::THREAD_ID + (i.opc2 - 2) * 4
            };
            self.a.str_w_imm(0, Host::CONTEXT, offset);
            self.a.mov_w_imm(1, 1);
            self.a.str_w_imm(1, Host::CONTEXT, Context::CP15_DIRTY);
            if i.crn == 2 {
                let kernel = self.a.new_label();
                self.a.ldr_w_imm(0, Host::CONTEXT, Context::TTBR0);
                self.a.ldr_w_imm(1, Host::CONTEXT, Context::TTBR1);
                self.a.eor_w(1, 0, 1);
                self.a.cbz_w(1, kernel);
                self.a.str_w_imm(0, Host::CONTEXT, Context::USER_TTBR0);
                self.a.ldr_w_imm(0, Host::CONTEXT, Context::TTBCR);
                self.a.str_w_imm(0, Host::CONTEXT, Context::USER_TTBCR);
                self.a.bind(kernel);
            }
            if i.crn == 2 || i.opc2 == 1 {
                self.leave_after(next);
            }
        } else {
            crate::vector_translator::emit_register_transfer(i, self);
        }
    }

    pub fn write_cpsr(&mut self, i: &MSRInstruction, pc: u32, next: u32) {
        let mut mask: u32 = 0;
        for bit in 0..4 {
            if i.field_mask & (1 << bit) != 0 {
                mask |= 0xFF << (bit * 8);
            }
        }
        if mask == 0 {
            return;
        }
        match i.source {
            MSRSource::Register(rm) => self.read(0, rm, pc.wrapping_add(8)),
            MSRSource::Immediate(value) => self.constant(0, value),
        }
        self.a.mrs_nzcv(1);
        self.a.ldr_w_imm(2, Host::CONTEXT, Context::CPSR_CONTROL);
        self.a.orr_w(1, 1, 2);
        self.a.and_w_imm(0, 0, mask, 15);
        self.a.and_w_imm(2, 1, !mask, 15);
        self.a.orr_w(0, 0, 2);
        let state_mask: u32 = mask & 0x0600_FC3F;
        if state_mask != 0 {
            let slow = self.slow_path(pc, next, 0);
            self.a.eor_w(2, 0, 1);
            self.a.and_w_imm(2, 2, state_mask, 15);
            self.a.cbnz_w(2, slow);
        }
        if mask & 0x1C0 != 0 {
            let masked = self.a.new_label();
            self.a.bic_w(2, 1, 0);
            self.a.and_w_imm(2, 2, 0x1C0, 15);
            self.a.cbz_w(2, masked);
            self.a.mov_x_reg(Host::LIMIT, 31);
            self.a.str_x_imm(Host::LIMIT, Host::CONTEXT, Context::LIMIT);
            self.a.bind(masked);
        }
        self.a.msr_nzcv(0);
        self.a.and_w_imm(0, 0, 0x0FFF_FFDF, 15);
        self.a.str_w_imm(0, Host::CONTEXT, Context::CPSR_CONTROL);
    }

    pub fn call_snippet(&mut self, index: usize, exit: u32, pc: u32) {
        let fallback = self.a.new_label();
        self.a.mrs_nzcv(9);
        self.a.str_w_imm(9, Host::CONTEXT, Context::NZCV);
        self.a.mov_w_imm(9, pc);
        self.a.str_w_imm(9, Host::REGISTERS, 15 * 4);
        self.a.add_x_imm(9, Host::RETIRED, self.count as u32);
        self.a.str_x_imm(9, Host::CONTEXT, Context::RETIRED);
        self.a.mov_x_reg(0, Host::CONTEXT);
        self.a.mov_w_imm(1, index as u32);
        self.a.ldr_x_imm(16, Host::CONTEXT, Context::SNIPPET_HELPER);
        self.a.blr(16);
        self.a.ldr_w_imm(9, Host::CONTEXT, Context::NZCV);
        self.a.msr_nzcv(9);
        self.a.cbz_w(0, fallback);
        self.exit(exit, self.thumb, self.count + 1);
        self.a.bind(fallback);
    }

    fn emit_refills(&mut self, before: Label) {
        let mine: Vec<(Label, Label, Label, usize)> = self
            .refills
            .iter()
            .filter(|r| r.slow == before)
            .map(|r| (r.miss, r.retry, r.slow, r.thunk))
            .collect();
        let count = mine.len();
        for (index, (miss, retry, slow, thunk)) in mine.into_iter().enumerate() {
            self.a.bind(miss);
            self.relocations.push(Relocation::Branch {
                index: self.a.position(),
                target: thunk,
            });
            self.a.bl_word_delta(0);
            self.a.b(retry);
            if index + 1 < count {
                self.a.b(slow);
            }
        }
    }

    pub fn finish(&mut self) -> Vec<u32> {
        let stubs = std::mem::take(&mut self.stubs);
        for stub in &stubs {
            let label = match stub {
                Stub::StateExit { label, .. }
                | Stub::Deopt { label, .. }
                | Stub::Interpret { label, .. }
                | Stub::Leave { label, .. }
                | Stub::Jump { label, .. } => *label,
            };
            self.emit_refills(label);
            match *stub {
                Stub::StateExit { label, pc, executed } => {
                    self.a.bind(label);
                    self.a.add_x_imm(Host::RETIRED, Host::RETIRED, executed as u32);
                    self.a.mov_w_imm(0, pc);
                    self.a.str_w_imm(0, Host::REGISTERS, 15 * 4);
                    self.a.mov_w_imm(0, if self.thumb { 1 } else { 0 });
                    self.a.str_w_imm(0, Host::CONTEXT, Context::THUMB);
                    self.a.str_w_imm(31, Host::CONTEXT, Context::EXIT_IT_STATE);
                    self.a.str_w_imm(31, Host::CONTEXT, Context::EXIT_DEOPT);
                    self.branch(self.exit_word);
                }
                Stub::Deopt { label, pc, it_state, executed } => {
                    self.a.bind(label);
                    if executed > 0 {
                        self.a.add_x_imm(Host::RETIRED, Host::RETIRED, executed as u32);
                    }
                    self.a.mov_w_imm(0, pc);
                    self.a.str_w_imm(0, Host::REGISTERS, 15 * 4);
                    self.a.mov_w_imm(0, if self.thumb { 1 } else { 0 });
                    self.a.str_w_imm(0, Host::CONTEXT, Context::THUMB);
                    self.a.mov_w_imm(0, u32::from(it_state));
                    self.a.str_w_imm(0, Host::CONTEXT, Context::EXIT_IT_STATE);
                    self.a.mov_w_imm(0, 1);
                    self.a.str_w_imm(0, Host::CONTEXT, Context::EXIT_DEOPT);
                    self.branch(self.exit_word);
                }
                Stub::Interpret { label, pc, next, executed, resume } => {
                    self.a.bind(label);
                    self.emit_interpret_call(pc, next, executed);
                    self.a.b(resume);
                }
                Stub::Leave { label, executed } => {
                    self.a.bind(label);
                    self.a.add_x_imm(Host::RETIRED, Host::RETIRED, executed as u32);
                    self.branch(self.exit_word);
                }
                Stub::Jump { label, pc, thumb: jump_thumb, executed } => {
                    self.a.bind(label);
                    self.exit(pc, jump_thumb, executed);
                }
            }
        }
        self.a.finalized_words()
    }
}

// Silence unused import warnings for types used in signatures in other modules.
#[allow(dead_code)]
fn _unused_guard(
    _: FloatOperation,
    _: VectorOperation,
    _: VectorByElement,
    _: VectorShift,
    _: VectorUnaryOperation,
) {
}

