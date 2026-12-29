//! Layout constants shared by the DBT engine and emitters, mirrored from
//! `Registers`, `ARMv7CPU` and `DBTEngine`.

pub mod registers {
    pub const PC_INDEX: usize = 15;
    pub const LR_INDEX: usize = 14;
    pub const SP_INDEX: usize = 13;
    pub const EXTENSION_OFFSET: usize = 64;
    pub const FPSCR_OFFSET: usize = 320;
    pub const FPEXC_OFFSET: usize = 324;
}

pub mod cpu {
    pub const TLB_ENTRIES: usize = 8192;
    pub const FPEXC_ENABLE_BIT: u32 = 1 << 30;
    pub const MODE_BITS_MASK: u32 = 0x1F;
    pub const USER_MODE_BITS: u32 = 0b10000;
    pub const STANDARD_FPCR: u64 = 0x0300_0000;
    pub const FPSCR_MODE_MASK: u32 = 0x03C0_0000;
    pub const REFILL_REGISTERS: usize = 8;
}

/// Byte offsets into the engine context block.
pub struct Context;

impl Context {
    pub const REGISTERS: usize = 0x00;
    pub const NZCV: usize = 0x08;
    pub const THUMB: usize = 0x0C;
    pub const RETIRED: usize = 0x10;
    pub const LIMIT: usize = 0x18;
    pub const READ_TAGS: usize = 0x20;
    pub const READ_HOSTS: usize = 0x28;
    pub const WRITE_TAGS: usize = 0x30;
    pub const WRITE_HOSTS: usize = 0x38;
    pub const EXECUTE_TAGS: usize = 0x40;
    pub const EXECUTE_PAGES: usize = 0x48;
    pub const ASID_MIX: usize = 0x50;
    pub const ASID_TAG: usize = 0x54;
    pub const TABLE: usize = 0x58;
    pub const EXIT_IT_STATE: usize = 0x60;
    pub const EXIT_DEOPT: usize = 0x64;
    pub const ENGINE: usize = 0x68;
    pub const INTERPRET_HELPER: usize = 0x70;
    pub const EXIT_REASON: usize = 0x78;
    pub const MONITOR_VALID: usize = 0x80;
    pub const MONITOR_ADDRESS: usize = 0x84;
    pub const THREAD_ID: usize = 0x88;
    pub const VECTOR_READY: usize = 0x98;
    pub const LINK_SLOT: usize = 0x9C;
    pub const LINK_TARGET: usize = 0xA0;
    pub const LINK_KEY: usize = 0xA8;
    pub const SNIPPET_HELPER: usize = 0xB0;
    pub const CPSR_CONTROL: usize = 0xB8;
    pub const TLB: usize = 0xC0;
    pub const REFILL_HELPER: usize = 0xC8;
    pub const TTBR0: usize = 0xD0;
    pub const TTBR1: usize = 0xD4;
    pub const TTBCR: usize = 0xD8;
    pub const CONTEXT_ID: usize = 0xDC;
    pub const USER_TTBR0: usize = 0xE0;
    pub const USER_TTBCR: usize = 0xE4;
    pub const CP15_DIRTY: usize = 0xE8;
    pub const RUST_INTERPRETED: usize = 0xEC;
    pub const SWIFT_INTERPRET_HELPER: usize = 0xF0;
    pub const SYSTEM_FLAGS: usize = 0xFC;
    pub const SIZE: usize = 0x100;
}

/// Host registers generated code relies on (x18 is the platform's).
pub struct Host;

impl Host {
    pub const REGISTERS: usize = 19;
    pub const CONTEXT: usize = 20;
    pub const READ_TAGS: usize = 21;
    pub const READ_HOSTS: usize = 22;
    pub const WRITE_TAGS: usize = 23;
    pub const WRITE_HOSTS: usize = 24;
    pub const RETIRED: usize = 25;
    pub const LIMIT: usize = 26;
    pub const ASID_MIX: usize = 27;
    pub const ASID_TAG: usize = 28;
}
