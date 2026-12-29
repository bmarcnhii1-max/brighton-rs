//! Storage accommodations ported from `IOSAccommodations.swift`.
//!
//! Where the emulated iPod can't be what iOS expects of its storage, the few
//! system calls that would fail because of it are answered here.

use crate::context::HookContext;

const FCNTL_SYSCALL: u32 = 92;
const SET_PROTECTION_CLASS: u32 = 64; // F_SETPROTECTIONCLASS

/// Where the emulated iPod can't be what iOS expects of its storage, the few
/// system calls that would fail because of it are answered here.
pub struct IOSAccommodations;

impl IOSAccommodations {
    pub const FCNTL_SYSCALL: u32 = FCNTL_SYSCALL;
    pub const SET_PROTECTION_CLASS: u32 = SET_PROTECTION_CLASS;

    /// iOS gives every file it creates a data-protection class,
    /// `fcntl(fd, F_SETPROTECTIONCLASS, class)`, starting with the system
    /// keybag at first boot and every app container installd sets up. A
    /// device's data volume is mounted with HFS content protection; the RAM
    /// disk here isn't (mounting it with `protect` stalls launchd right after
    /// the remount), so each such call would fail, and the keybag is never
    /// created, keybagd, securityd and lockdownd stall behind it, and so does
    /// everything that waits on the device's lock state, SpringBoard's first
    /// frame included. Nothing on the RAM disk is encrypted either way, so
    /// the calls succeed as no-ops.
    pub fn install(ctx: &mut HookContext) {
        ctx.install_supervisor_call_filter(|ctx| {
            if ctx.registers[12] == FCNTL_SYSCALL && ctx.registers[1] == SET_PROTECTION_CLASS {
                Some(0)
            } else {
                None
            }
        });
    }

    /// Pure decision function matching the installed filter.
    pub fn filter(registers: &crate::context::Registers) -> Option<u32> {
        if registers[12] == FCNTL_SYSCALL && registers[1] == SET_PROTECTION_CLASS {
            Some(0)
        } else {
            None
        }
    }
}
