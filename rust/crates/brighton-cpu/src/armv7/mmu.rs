//! A real ARMv7 short-descriptor MMU translation walk, ported from
//! `ARMv7MMU.swift`.

use brighton_memory::{MemoryAccessError, MemoryBus, TranslationFaultReason};

use super::bits::{bit, bit_field};
use super::cp15::Cp15State;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Execute,
}

pub struct ArmV7Mmu;

impl ArmV7Mmu {
    pub fn translate(
        virtual_address: u32,
        access: Access,
        cp15: &Cp15State,
        memory: &mut dyn MemoryBus,
        privileged: bool,
    ) -> Result<u32, MemoryAccessError> {
        Self::translate_with_registers(
            virtual_address,
            access,
            cp15.ttbcr,
            cp15.ttbr0,
            cp15.ttbr1,
            cp15.dacr,
            memory,
            privileged,
        )
    }

    pub fn translate_privileged(
        virtual_address: u32,
        access: Access,
        cp15: &Cp15State,
        memory: &mut dyn MemoryBus,
    ) -> Result<u32, MemoryAccessError> {
        Self::translate(virtual_address, access, cp15, memory, true)
    }

    /// The walk itself, taking just the registers it reads.
    pub fn translate_with_registers(
        virtual_address: u32,
        access: Access,
        ttbcr: u32,
        ttbr0: u32,
        ttbr1: u32,
        dacr: u32,
        memory: &mut dyn MemoryBus,
        privileged: bool,
    ) -> Result<u32, MemoryAccessError> {
        let n = bit_field(ttbcr, 2, 0) as i32;

        // With N==0, TTBR0 covers the whole 4GB space. With N>0, TTBR0 covers
        // VA[31:32-N] == 0 and TTBR1 covers everything else.
        let use_ttbr1 = n > 0 && (virtual_address >> (32 - n)) != 0;
        let ttbr = if use_ttbr1 { ttbr1 } else { ttbr0 };

        let effective_n = if use_ttbr1 { 0 } else { n };
        let index_bits = (12 - effective_n) as u32;
        let table_base_mask = !((1u32 << (14 - effective_n)) - 1);
        let table_base = ttbr & table_base_mask;
        let first_level_index = (virtual_address >> 20) & ((1u32 << index_bits) - 1);
        let first_level_address = table_base.wrapping_add(first_level_index << 2);

        let first_level_descriptor = memory.read_word32(first_level_address)?;
        let is_write = access == Access::Write;
        match bit_field(first_level_descriptor, 1, 0) {
            0b00 | 0b11 => {
                return Err(MemoryAccessError::TranslationFault {
                    virtual_address,
                    reason: TranslationFaultReason::SectionTranslation,
                    is_write,
                });
            }
            0b01 => {
                // The second-level entry is fetched and checked before the
                // domain: a translation fault takes priority over a domain fault.
                let second_level_table_base = first_level_descriptor & 0xFFFF_FC00;
                let second_level_index = bit_field(virtual_address, 19, 12);
                let second_level_address =
                    second_level_table_base.wrapping_add(second_level_index << 2);
                let second_level_descriptor = memory.read_word32(second_level_address)?;

                if bit_field(second_level_descriptor, 1, 0) == 0b00 {
                    return Err(MemoryAccessError::TranslationFault {
                        virtual_address,
                        reason: TranslationFaultReason::PageTranslation,
                        is_write,
                    });
                }

                let domain = bit_field(first_level_descriptor, 8, 5) as i32;
                let requires_permission_check = Self::check_domain(
                    domain,
                    true,
                    dacr,
                    virtual_address,
                    is_write,
                )?;

                let is_large_page = bit_field(second_level_descriptor, 1, 0) == 0b01;
                if requires_permission_check {
                    let ap = Self::page_access_permission(second_level_descriptor);
                    let execute_never = if is_large_page {
                        bit(second_level_descriptor, 15)
                    } else {
                        bit(second_level_descriptor, 0)
                    };
                    Self::check_permission(
                        ap,
                        access,
                        execute_never,
                        true,
                        privileged,
                        virtual_address,
                    )?;
                }

                Ok(if is_large_page {
                    (second_level_descriptor & 0xFFFF_0000) | (virtual_address & 0x0000_FFFF)
                } else {
                    (second_level_descriptor & 0xFFFF_F000) | (virtual_address & 0x0000_0FFF)
                })
            }
            _ => {
                // 0b10: section or supersection.
                let domain = bit_field(first_level_descriptor, 8, 5) as i32;
                let requires_permission_check = Self::check_domain(
                    domain,
                    false,
                    dacr,
                    virtual_address,
                    is_write,
                )?;

                if requires_permission_check {
                    let ap = Self::section_access_permission(first_level_descriptor);
                    let execute_never = bit(first_level_descriptor, 4);
                    Self::check_permission(
                        ap,
                        access,
                        execute_never,
                        false,
                        privileged,
                        virtual_address,
                    )?;
                }

                Ok(if bit(first_level_descriptor, 18) {
                    // Supersection (16MB).
                    (first_level_descriptor & 0xFF00_0000) | (virtual_address & 0x00FF_FFFF)
                } else {
                    (first_level_descriptor & 0xFFF0_0000) | (virtual_address & 0x000F_FFFF)
                })
            }
        }
    }

    fn section_access_permission(descriptor: u32) -> u8 {
        ((bit_field(descriptor, 15, 15) << 2) | bit_field(descriptor, 11, 10)) as u8
    }

    fn page_access_permission(descriptor: u32) -> u8 {
        ((bit_field(descriptor, 9, 9) << 2) | bit_field(descriptor, 5, 4)) as u8
    }

    fn check_domain(
        domain: i32,
        is_page: bool,
        dacr: u32,
        virtual_address: u32,
        is_write: bool,
    ) -> Result<bool, MemoryAccessError> {
        let mode = (dacr >> (domain * 2)) & 0b11;
        match mode {
            0b11 => Ok(false), // Manager
            0b01 => Ok(true),  // Client
            _ => Err(MemoryAccessError::TranslationFault {
                virtual_address,
                reason: TranslationFaultReason::DomainFault { is_page },
                is_write,
            }),
        }
    }

    fn check_permission(
        ap: u8,
        access: Access,
        execute_never: bool,
        is_page: bool,
        privileged: bool,
        virtual_address: u32,
    ) -> Result<(), MemoryAccessError> {
        let fault = MemoryAccessError::TranslationFault {
            virtual_address,
            reason: TranslationFaultReason::PermissionFault { is_page },
            is_write: access == Access::Write,
        };
        if ap == 0b000 || ap == 0b100 {
            return Err(fault);
        }
        if !privileged && (ap == 0b001 || ap == 0b101) {
            return Err(fault);
        }
        if access == Access::Execute && execute_never {
            return Err(fault);
        }
        let read_only = if privileged {
            ap == 0b101 || ap == 0b110 || ap == 0b111
        } else {
            ap != 0b011
        };
        if access == Access::Write && read_only {
            return Err(fault);
        }
        Ok(())
    }
}
