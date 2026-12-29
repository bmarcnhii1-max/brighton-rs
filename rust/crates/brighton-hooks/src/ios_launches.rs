//! Process launch reporting hook, ported from `BrightonIOSLaunches.swift`.
//!
//! Every process the iOS starts gets its program in the kernel's `execve` or
//! `posix_spawn` (syscalls 59 and 244 in the kernel's sysent, found by
//! `KernelEntries`). For the developer option "collect data" this reads the
//! path at the entry of each and lets the kernel go on. The path is a user
//! pointer in the arguments r1 points at: the first word for `execve`, the
//! second for `posix_spawn`, which has the `pid` pointer before it.

use std::cell::RefCell;
use std::rc::Rc;

use crate::context::{Access, HookContext};

const PATH_LIMIT: usize = 256;

/// One kernel sysent entry to observe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub address: u32,
    pub kind: String,
    pub path_offset: u32,
}

pub struct BrightonIOSLaunches;

impl BrightonIOSLaunches {
    pub const PATH_LIMIT: usize = PATH_LIMIT;

    /// `report(kind, path)` runs on the emulation thread, the path part is
    /// `"?"` when the iOS could not read it.
    pub fn install<F>(ctx: &mut HookContext, launches: &[Launch], report: F)
    where
        F: FnMut(&str, &str) + 'static,
    {
        let report: Rc<RefCell<Box<dyn FnMut(&str, &str)>>> =
            Rc::new(RefCell::new(Box::new(report)));
        // The offset of `p_comm` in the kernel's `proc`, which r0 points at;
        // found in the first process, launchd.
        let comm_offset: Rc<RefCell<Option<u32>>> = Rc::new(RefCell::new(None));
        for launch in launches {
            let function = launch.clone();
            let report = report.clone();
            let comm_offset = comm_offset.clone();
            ctx.install_native(launch.address, move |ctx| {
                ctx.memory_begin();
                let arguments = ctx.registers[1];
                let pointer = ctx.read32(arguments.wrapping_add(function.path_offset));
                if comm_offset.borrow().is_none() {
                    let process = ctx.registers[0];
                    let mut found = None;
                    let mut offset = 0u32;
                    while offset < 0x300 {
                        if ctx.read32(process.wrapping_add(offset)) == Some(0x6E75_616C)
                            && ctx
                                .read32(process.wrapping_add(offset).wrapping_add(4))
                                == Some(0x0064_6863)
                        {
                            found = Some(offset);
                            break;
                        }
                        offset += 4;
                    }
                    *comm_offset.borrow_mut() = found;
                }
                let process = ctx.registers[0];
                let name = comm_offset
                    .borrow()
                    .and_then(|offset| {
                        ctx.bytes_access(process.wrapping_add(offset), 17, Access::Read)
                    })
                    .map(|bytes| {
                        let end = bytes
                            .iter()
                            .position(|&byte| byte == 0)
                            .unwrap_or(bytes.len());
                        String::from_utf8_lossy(&bytes[..end]).into_owned()
                    })
                    .unwrap_or_else(|| "?".to_string());
                // `p_pid` follows the two list pointers, `p_ppid` is the fifth word.
                let parent = ctx
                    .read32(process.wrapping_add(8))
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string());
                let ppid = ctx
                    .read32(process.wrapping_add(20))
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string());
                let ids = format!("{parent}/{ppid}");
                let path = pointer
                    .and_then(|address| Self::path(ctx, address))
                    .unwrap_or_else(|| "?".to_string());
                let line = format!("{name}[{ids}] {path}");
                (report.borrow_mut())(&function.kind, &line);
                false
            });
        }
    }

    /// The NUL terminated string at an address of the process that made the
    /// system call, at most `PATH_LIMIT` bytes, `None` if the iOS would fault
    /// on the first page. XNU has loaded the kernel's own address space by the
    /// time a system call runs, so the walk goes through the user one the CPU
    /// last held.
    pub fn path(ctx: &mut HookContext, address: u32) -> Option<String> {
        if address == 0 {
            return None;
        }
        let mut bytes: Vec<u8> = Vec::new();
        let mut cursor = address;
        while bytes.len() < PATH_LIMIT {
            let chunk = (PATH_LIMIT - bytes.len()).min(0x1000 - (cursor & 0xFFF) as usize);
            let Some(physical) = ctx.translate_user(cursor, Access::Read) else {
                return if bytes.is_empty() {
                    None
                } else {
                    Some(String::from_utf8_lossy(&bytes).into_owned())
                };
            };
            let mut found = vec![0u8; chunk];
            if !ctx.read_physical(physical, &mut found) {
                return if bytes.is_empty() {
                    None
                } else {
                    Some(String::from_utf8_lossy(&bytes).into_owned())
                };
            }
            if let Some(end) = found.iter().position(|&byte| byte == 0) {
                bytes.extend_from_slice(&found[..end]);
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            bytes.extend_from_slice(&found);
            cursor = cursor.wrapping_add(chunk as u32);
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}
