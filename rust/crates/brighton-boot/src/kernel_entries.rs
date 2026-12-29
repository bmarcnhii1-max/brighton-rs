//! The kernel addresses a session watches. `_panic` and `_boot` come from the
//! kernel's symbol table, `panic_context` from its first instructions, which
//! are the same in the 9B206 and 10B500 kernelcaches. The shared region entry
//! comes from sysent in 9B206 and the known entry in 10B500. Ported from
//! `engine/boot/KernelEntries.swift`.

use std::collections::{HashMap, HashSet};

use crate::block_disk::BrightonBlockDisk;

/// Where a process starts running its program: `execve` and `posix_spawn`,
/// found through the sysent table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub kind: String,
    pub address: u32,
    /// Where the path pointer sits in the munged argument structure that r1
    /// points at.
    pub path_offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelEntries {
    /// `_panic`, and the unexported `panic_context` (reached from exception
    /// handlers, jumping into `_panic`'s tail): address -> the register that
    /// holds the format string.
    pub panic: HashMap<u32, usize>,
    /// `boot(paniced, howto, command)`, where every shutdown and restart
    /// begins once launchd asks for one.
    pub shutdown: Option<u32>,
    /// `shared_region_map_and_slide_np` (syscall 438 of 10B500), which
    /// launchd's dyld calls once to map the dyld shared cache: the slide it
    /// picked is the fourth word of the arguments (`r1 + 0xc`), and the iOS
    /// hooks need it.
    pub shared_region: Option<u32>,
    /// `mdevadd`, which roots the kernel on the RAM disk; a kernel
    /// `BrightonBlockDisk` has no profile for has the disk pointed at the
    /// host file window through it.
    pub memory_device_add: Option<u32>,
    pub launches: Vec<Launch>,
}

impl KernelEntries {
    const EXECVE_PROLOGUE: [u8; 8] = [0x80, 0xB5, 0x6F, 0x46, 0x84, 0xB0, 0x0B, 0x68];
    const POSIX_SPAWN_PROLOGUE: [u8; 8] = [0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D];
    const SYSENT_STRIDE: usize = 24;
    const EXECVE_NUMBER: usize = 59;
    const POSIX_SPAWN_NUMBER: usize = 244;

    /// The first instructions of `panic_context`, the same Thumb code in the
    /// 9B206 and 10B500 kernels.
    const PANIC_CONTEXT_PROLOGUE: [u8; 12] = [
        0x81, 0xB0, 0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x05, 0x81, 0xB0,
    ];
    /// The first instructions of 9B206's `mdevadd`: push r4-r7 and lr, then
    /// r8, r10 and r11, 36 bytes of locals, the stack arguments spilled.
    const MEMORY_DEVICE_ADD_PROLOGUE: [u8; 16] = [
        0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0x89, 0xB0, 0x83, 0x46, 0x05, 0x93, 0x08,
        0x92,
    ];
    const SHARED_REGION_10B500: u32 = 0x8021_DC94;

    pub fn new(kernel: &[u8]) -> Self {
        let symbols = Self::symbols(kernel, &["_panic", "_boot"]);
        let mut panic: HashMap<u32, usize> = HashMap::new();
        if let Some(&address) = symbols.get("_panic") {
            panic.insert(address, 0);
            // The entry sits within a few kilobytes of _panic.
            if let Some(context) = Self::find(
                &Self::PANIC_CONTEXT_PROLOGUE,
                kernel,
                address,
                0x1000,
            ) {
                panic.insert(context, 2);
            }
        }
        let shutdown = symbols.get("_boot").copied();
        let block_disk = BrightonBlockDisk::profile_for(kernel);
        let shared_region = if block_disk
            .is_some_and(|profile| profile.name == crate::block_disk::Profile::IOS6.name)
        {
            Some(Self::SHARED_REGION_10B500)
        } else {
            Self::find_shared_region(kernel)
        };
        let memory_device_add = if block_disk.is_some() {
            None
        } else {
            Self::find(
                &Self::MEMORY_DEVICE_ADD_PROLOGUE,
                kernel,
                0x8000_1000,
                0x40_0000,
            )
        };
        let launches = Self::find_launches(kernel);
        Self {
            panic,
            shutdown,
            shared_region,
            memory_device_add,
            launches,
        }
    }

    pub fn breakpoints(&self) -> HashSet<u32> {
        let mut breakpoints: HashSet<u32> = self.panic.keys().copied().collect();
        for address in [self.shutdown, self.shared_region, self.memory_device_add] {
            if let Some(address) = address {
                breakpoints.insert(address);
            }
        }
        breakpoints
    }

    /// The function with `execve`'s prologue that the sysent entry 59 points
    /// at, which puts the entry of `posix_spawn` at 244.
    fn find_launches(kernel: &[u8]) -> Vec<Launch> {
        let Some(table) = Self::find_sysent(kernel) else {
            // 7C145 exports both entries and uses a different prologue and
            // kernel base.
            let entries = Self::symbols(kernel, &["_execve", "_posix_spawn"]);
            let mut launches = Vec::new();
            if let Some(&address) = entries.get("_execve") {
                launches.push(Launch {
                    kind: "exec".to_owned(),
                    address: address & !1,
                    path_offset: 0,
                });
            }
            if let Some(&address) = entries.get("_posix_spawn") {
                launches.push(Launch {
                    kind: "spawn".to_owned(),
                    address: address & !1,
                    path_offset: 4,
                });
            }
            return launches;
        };
        let exec_entry = table + Self::EXECVE_NUMBER * Self::SYSENT_STRIDE + 4;
        let spawn_entry = table + Self::POSIX_SPAWN_NUMBER * Self::SYSENT_STRIDE + 4;
        if spawn_entry + 4 > kernel.len() || exec_entry + 4 > kernel.len() {
            return Vec::new();
        }
        vec![
            Launch {
                kind: "exec".to_owned(),
                address: read_u32_le(kernel, exec_entry) & !1,
                path_offset: 0,
            },
            Launch {
                kind: "spawn".to_owned(),
                address: read_u32_le(kernel, spawn_entry) & !1,
                path_offset: 4,
            },
        ]
    }

    fn find_shared_region(kernel: &[u8]) -> Option<u32> {
        let table = Self::find_sysent(kernel)?;
        let entry = table + 438 * Self::SYSENT_STRIDE;
        if entry + 8 > kernel.len() {
            return None;
        }
        if read_u32_le(kernel, entry) != 6 {
            return None;
        }
        let address = read_u32_le(kernel, entry + 4) & !1;
        let signature: [u8; 16] = [
            0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xD0, 0xB0, 0x8B, 0x46, 0x06, 0x46,
            0xDB, 0xF8,
        ];
        if Self::find(&signature, kernel, address, signature.len()) == Some(address) {
            Some(address)
        } else {
            None
        }
    }

    fn find_sysent(kernel: &[u8]) -> Option<usize> {
        for execve in Self::find_all(
            &Self::EXECVE_PROLOGUE,
            kernel,
            0x8000_1000,
            0x2B9000,
        ) {
            let word = (execve | 1).to_le_bytes();
            let mut search = 0usize;
            while let Some(match_position) = find_from(kernel, &word, search) {
                search = match_position + 1;
                let table = match_position as isize
                    - 4
                    - (Self::EXECVE_NUMBER * Self::SYSENT_STRIDE) as isize;
                let spawn_entry = table
                    + (Self::POSIX_SPAWN_NUMBER * Self::SYSENT_STRIDE + 4) as isize;
                if table < 0
                    || spawn_entry < 0
                    || spawn_entry as usize + 4 > kernel.len()
                {
                    continue;
                }
                let spawn = read_u32_le(kernel, spawn_entry as usize) & !1;
                if Self::find(
                    &Self::POSIX_SPAWN_PROLOGUE,
                    kernel,
                    spawn,
                    Self::POSIX_SPAWN_PROLOGUE.len() + 2,
                ) == Some(spawn)
                {
                    return Some(table as usize);
                }
            }
        }
        None
    }

    /// The virtual address of the first match of `pattern` in the kernel's
    /// `__TEXT`, searched in `length` bytes from the virtual address `start`.
    fn find(pattern: &[u8], macho: &[u8], start: u32, length: usize) -> Option<u32> {
        Self::find_all(pattern, macho, start, length).into_iter().next()
    }

    /// Every virtual address in the `__TEXT`-like segment holding `start`
    /// where `pattern` begins on a halfword, searched in `length` bytes from
    /// `start`.
    fn find_all(pattern: &[u8], macho: &[u8], start: u32, length: usize) -> Vec<u32> {
        if pattern.is_empty()
            || macho.len() < 28
            || read_u32_le(macho, 0) != 0xFEED_FACE
        {
            return Vec::new();
        }
        let commands = read_u32_le(macho, 16) as usize;
        if commands > 128 {
            return Vec::new();
        }
        let mut cursor = 28usize;
        for _ in 0..commands {
            if cursor + 8 > macho.len() {
                return Vec::new();
            }
            let command = read_u32_le(macho, cursor);
            let size = read_u32_le(macho, cursor + 4) as usize;
            if size < 8 || cursor + size > macho.len() {
                return Vec::new();
            }
            if command == 1 && size >= 56 {
                let base = read_u32_le(macho, cursor + 24);
                let span = read_u32_le(macho, cursor + 28);
                let offset = read_u32_le(macho, cursor + 32) as usize;
                let filesize = read_u32_le(macho, cursor + 36) as usize;
                if start >= base
                    && start - base < span
                    && offset <= macho.len()
                    && filesize <= macho.len() - offset
                {
                    let first = match offset.checked_add((start - base) as usize) {
                        Some(first) => first,
                        None => return Vec::new(),
                    };
                    let boundary = offset + filesize;
                    let end = first.saturating_add(length).min(boundary);
                    let last = end as isize - pattern.len() as isize;
                    if (first as isize) > last {
                        return Vec::new();
                    }
                    let last_delta = (last - first as isize) as usize;
                    let mut results = Vec::new();
                    let mut delta = 0usize;
                    while delta <= last_delta {
                        let position = first + delta;
                        if macho[position..position + pattern.len()] == *pattern {
                            results.push(start.wrapping_add(delta as u32));
                        }
                        delta += 2;
                    }
                    return results;
                }
            }
            cursor += size;
        }
        Vec::new()
    }

    /// `LC_SYMTAB` entries of a 32-bit Mach-O, by name; a symbol the table
    /// lacks is absent.
    pub fn symbols<S: AsRef<str>>(macho: &[u8], names: &[S]) -> HashMap<String, u32> {
        let mut found = HashMap::new();
        if macho.len() < 28 || read_u32_le(macho, 0) != 0xFEED_FACE {
            return found;
        }
        let wanted: HashSet<&str> = names.iter().map(AsRef::as_ref).collect();
        let commands = read_u32_le(macho, 16) as usize;
        if commands > 128 {
            return found;
        }
        let mut cursor = 28usize;
        for _ in 0..commands {
            if cursor + 8 > macho.len() {
                return found;
            }
            let command = read_u32_le(macho, cursor);
            let length = read_u32_le(macho, cursor + 4) as usize;
            if length < 8 || cursor + length > macho.len() {
                return found;
            }
            if command == 2 && length >= 24 {
                let table = read_u32_le(macho, cursor + 8) as usize;
                let count = read_u32_le(macho, cursor + 12) as usize;
                let strings = read_u32_le(macho, cursor + 16) as usize;
                let strings_size = read_u32_le(macho, cursor + 20) as usize;
                if count > 1 << 20
                    || table > macho.len()
                    || count.saturating_mul(12) > macho.len() - table
                    || strings > macho.len()
                    || strings_size > macho.len() - strings
                {
                    return HashMap::new();
                }
                for index in 0..count {
                    let entry = table + index * 12;
                    let name_offset = read_u32_le(macho, entry) as usize;
                    if name_offset >= strings_size {
                        continue;
                    }
                    let start = strings + name_offset;
                    let end = strings + strings_size;
                    let name_bytes = &macho[start..end];
                    let terminator = name_bytes
                        .iter()
                        .position(|&byte| byte == 0)
                        .unwrap_or(name_bytes.len());
                    let name =
                        String::from_utf8_lossy(&name_bytes[..terminator]).into_owned();
                    if wanted.contains(name.as_str()) && !found.contains_key(&name) {
                        found.insert(name, read_u32_le(macho, entry + 8));
                    }
                }
                return found;
            }
            cursor += length;
        }
        found
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn find_from(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start > haystack.len() || needle.len() > haystack.len() - start {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| start + position)
}
