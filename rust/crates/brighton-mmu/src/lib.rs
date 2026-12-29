//! Translates virtual addresses to physical addresses, ported from
//! `engine/mmu/MMU.swift`. The concrete ARMv7 short-descriptor walk lives in
//! the CPU crate (from `engine/cpu/armv7/ARMv7MMU.swift`).

/// Translates virtual addresses to physical addresses.
pub trait MMU {
    fn translate(&mut self, virtual_address: u32) -> Result<u32, MMUError>;
    fn invalidate_tlb(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MMUError {
    TranslationFault(u32),
    PermissionFault(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_compare_by_value() {
        assert_eq!(MMUError::TranslationFault(0x1000), MMUError::TranslationFault(0x1000));
        assert_ne!(MMUError::TranslationFault(0x1000), MMUError::PermissionFault(0x1000));
    }
}
