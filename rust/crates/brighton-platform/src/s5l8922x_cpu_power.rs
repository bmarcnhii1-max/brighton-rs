//! Ported from `engine/platform/S5L8922XCPUPower.swift`.

use std::collections::HashMap;

use brighton_memory::MemoryBus;

use crate::device::{BrightonDevice, SoC, RAM_PHYSICAL_BASE};

/// Minimal reset interface to the ARMv7 CPU used by the sleep/wake path.
pub trait ArmV7CpuPower {
    fn reset(&mut self);
    fn reset_cp15(&mut self);
    fn set_cpsr_raw(&mut self, raw: u32);
    fn set_pc(&mut self, pc: u32);
}

fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// `LC_SYMTAB` entries of a 32-bit Mach-O, by name; a symbol the table lacks
/// is absent. Ported from `KernelEntries.symbols`.
fn kernel_symbols(macho: &[u8], names: &[&str]) -> HashMap<String, u32> {
    let mut found = HashMap::new();
    if macho.len() < 28 || read_u32_le(macho, 0) != Some(0xFEED_FACE) {
        return found;
    }
    let commands = read_u32_le(macho, 16).unwrap_or(0) as usize;
    if commands > 128 {
        return found;
    }
    let mut cursor = 28usize;
    for _ in 0..commands {
        let Some(command) = read_u32_le(macho, cursor) else {
            return HashMap::new();
        };
        let Some(length) = read_u32_le(macho, cursor + 4) else {
            return HashMap::new();
        };
        let length = length as usize;
        if length < 8 || cursor + length > macho.len() {
            return HashMap::new();
        }
        if command == 2 && length >= 24 {
            let (Some(table), Some(count), Some(strings), Some(strings_size)) = (
                read_u32_le(macho, cursor + 8),
                read_u32_le(macho, cursor + 12),
                read_u32_le(macho, cursor + 16),
                read_u32_le(macho, cursor + 20),
            ) else {
                return HashMap::new();
            };
            let table = table as usize;
            let count = count as usize;
            let strings = strings as usize;
            let strings_size = strings_size as usize;
            if count > (1 << 20)
                || table > macho.len()
                || count
                    .checked_mul(12)
                    .map_or(true, |bytes| bytes > macho.len() - table)
                || strings > macho.len()
                || strings_size > macho.len() - strings
            {
                return HashMap::new();
            }
            for index in 0..count {
                let entry = table + index * 12;
                let Some(name_offset) = read_u32_le(macho, entry) else {
                    continue;
                };
                let name_offset = name_offset as usize;
                if name_offset >= strings_size {
                    continue;
                }
                let start = strings + name_offset;
                let end = strings + strings_size;
                let slice = &macho[start..end];
                let nul = slice.iter().position(|b| *b == 0).unwrap_or(slice.len());
                let name = String::from_utf8_lossy(&slice[..nul]).into_owned();
                if names.contains(&name.as_str()) && !found.contains_key(&name) {
                    if let Some(value) = read_u32_le(macho, entry + 8) {
                        found.insert(name, value);
                    }
                }
            }
            return found;
        }
        cursor += length;
    }
    found
}

pub struct S5L8922XCPUPower {
    sleep_loop: u32,
    reset_vector: u32,
    sleeping: bool,
}

impl S5L8922XCPUPower {
    pub fn new(
        kernel: &[u8],
        device: BrightonDevice,
        memory: &mut dyn MemoryBus,
    ) -> Option<Self> {
        if device.soc() != SoC::S5L8922 {
            return None;
        }
        let symbols = kernel_symbols(kernel, &["_ml_arm_sleep", "_ExceptionLowVectorsBase"]);
        let sleep = *symbols.get("_ml_arm_sleep")?;
        let vector = *symbols.get("_ExceptionLowVectorsBase")?;
        let base = device.kernel_virtual_base();
        if sleep < base
            || sleep > u32::MAX - 0x24
            || sleep & 3 != 0
            || vector < base
            || vector & 3 != 0
        {
            return None;
        }
        if memory
            .read_word32(device.physical_from_kernel_virtual(sleep + 0x20))
            .ok()
            != Some(0xEE07_3F9A)
        {
            return None;
        }
        if memory
            .read_word32(device.physical_from_kernel_virtual(sleep + 0x24))
            .ok()
            != Some(0xEAFF_FFFE)
        {
            return None;
        }
        if memory
            .read_word32(device.physical_from_kernel_virtual(vector))
            .ok()
            != Some(0xE28F_F040)
        {
            return None;
        }
        Some(Self {
            sleep_loop: sleep + 0x24,
            reset_vector: RAM_PHYSICAL_BASE,
            sleeping: false,
        })
    }

    pub fn sleep_loop(&self) -> u32 {
        self.sleep_loop
    }

    pub fn sleeping(&self) -> bool {
        self.sleeping
    }

    pub fn enter_sleep(&mut self) {
        self.sleeping = true;
    }

    pub fn wake(&mut self, cpu: &mut impl ArmV7CpuPower) {
        if !self.sleeping {
            return;
        }
        self.sleeping = false;
        cpu.reset();
        cpu.reset_cp15();
        cpu.set_cpsr_raw(0xD3);
        cpu.set_pc(self.reset_vector);
    }
}
