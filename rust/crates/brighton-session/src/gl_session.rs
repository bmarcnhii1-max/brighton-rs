//! Installs the Rust `BrightonIOSGL` driver into the guest hook table.
//!
//! `brighton-display` keeps the GL logic synchronous behind `GLCPU` and
//! `IOSCall`, while the session's guest hooks are native callbacks running on
//! the emulation thread. This module supplies both adapters:
//!
//! * `SessionGlCpu` maps `GLCPU` guest memory/register access to the session
//!   `Cpu`/MMU.
//! * `SessionGlCall` implements `IOSCall` by running the requested iOS routine
//!   on the real CPU until it returns to `RETURN_ADDRESS`, restoring the
//!   hook's saved CPU state around the nested call. This lets the synchronous
//!   Rust driver call `malloc`/`memset`/`free`/`memcmp` and IOSurface lock
//!   routines in the guest without changing the driver's tested API.
//!
//! The hook wrappers also mirror Swift's firmware signature check and copy
//! CPU register writes back into `HookContext` before the session syncs the
//! context to the CPU.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use brighton_boot::block_disk::BrightonBlockDisk;
use brighton_cpu::armv7::{Access as CpuAccess, Cpu};
use brighton_display::device::{BrightonDevice, BrightonFirmware};
use brighton_display::gl::driver::{IO3_DLOPEN, IO3_DLSYM};
use brighton_display::gl::{
    ios3_compositor, Access as GlAccess, BrightonGLBackend, BrightonIOSGL, BrightonIOSGLFirmware,
    Function, GLCPU, IOSCall, CALLBACK_BASE, IO3_STUB_BASE, IOS3_SLOT_BASE, TOKEN_BASE,
};
use brighton_display::gl::slots::EXECUTOR as IOS3_EXECUTOR;
use brighton_hooks::{Access as HookAccess, HookContext, RETURN_ADDRESS};

pub type SessionGl = BrightonIOSGL<SessionGlCpu, Box<dyn BrightonGLBackend>, SessionGlCall>;

/// `GLCPU` view over the session CPU.
pub struct SessionGlCpu {
    cpu: Rc<RefCell<Cpu>>,
}

impl SessionGlCpu {
    pub fn new(cpu: Rc<RefCell<Cpu>>) -> Self {
        Self { cpu }
    }

    /// Runs one guest function synchronously for `IOSCall`.
    ///
    /// The hook that is currently executing already copied its CPU state to
    /// `HookContext`; here we temporarily point the CPU at the callee, keep
    /// only the return-address breakpoint active and restore every CPU field
    /// afterwards. The returned value is `r0` at the return breakpoint.
    fn call_guest(
        &mut self,
        function: u32,
        arguments: &[u32],
        block_disk: Option<&Rc<RefCell<BrightonBlockDisk>>>,
        ram_bytes: usize,
    ) -> Option<u32> {
        if arguments.len() > 4 || (function & 2 != 0 && function & 1 == 0) {
            return None;
        }
        let mut cpu = self.cpu.borrow_mut();
        let saved_registers: [u32; 16] = std::array::from_fn(|index| cpu.registers[index]);
        let saved_cpsr = cpu.cpsr.raw_value;
        let saved_it = cpu.it_state;
        let saved_current_it = cpu.current_instruction_it_state;
        let mut stops = HashSet::from([RETURN_ADDRESS]);
        if let Some(disk) = block_disk {
            stops.extend(disk.borrow().profile.stops());
        }
        let saved_breakpoints = std::mem::replace(&mut cpu.breakpoints, stops);
        let saved_native = std::mem::take(&mut cpu.native_functions);
        let saved_error = cpu.last_error.take();
        let saved_supervisor = cpu.user_supervisor_call_filter.take();
        let saved_undefined = cpu.user_undefined_instruction_handler.take();
        let saved_hit = cpu.hit_breakpoint.take();
        let saved_irq = cpu.irq_asserted;
        let saved_fiq = cpu.fiq_asserted;
        let saved_idle = cpu.idle_blocked;
        cpu.irq_asserted = false;
        cpu.fiq_asserted = false;

        for (index, value) in arguments.iter().enumerate() {
            cpu.registers[index] = *value;
        }
        // Keep the callee's stack below the hooked function's frame, like the
        // hook-side BrightonIOSCall trampoline does.
        cpu.registers[13] = saved_registers[13].wrapping_sub(0x80) & !7;
        cpu.registers[14] = RETURN_ADDRESS | 1;
        cpu.registers[15] = function & !1;
        cpu.cpsr.set_thumb_state(function & 1 != 0);
        cpu.it_state = 0;
        cpu.current_instruction_it_state = 0;

        const LIMIT: usize = 80_000_000;
        let mut ran = 0usize;
        let mut result = None;
        while ran < LIMIT {
            let step = (LIMIT - ran).min(1_000_000);
            let started = cpu.run_for(step, u64::MAX);
            ran = ran.saturating_add(started.max(1));
            if let Some(address) = cpu.hit_breakpoint {
                if address == RETURN_ADDRESS {
                    result = Some(cpu.registers[0]);
                    break;
                }
                let disk_stop = block_disk.is_some_and(|disk| {
                    disk.borrow().profile.stops().contains(&address)
                });
                if disk_stop {
                    if let Some(disk) = block_disk {
                        match crate::session::handle_block_disk_stop(
                            &mut cpu,
                            disk,
                            address,
                            ram_bytes,
                        ) {
                            Ok(()) => {
                                cpu.hit_breakpoint = None;
                                continue;
                            }
                            Err(_) => break,
                        }
                    }
                }
                cpu.hit_breakpoint = None;
                continue;
            }
            if cpu.last_error.is_some() || cpu.idle_blocked || started == 0 {
                break;
            }
        }

        cpu.breakpoints = saved_breakpoints;
        cpu.native_functions = saved_native;
        cpu.last_error = saved_error;
        cpu.user_supervisor_call_filter = saved_supervisor;
        cpu.user_undefined_instruction_handler = saved_undefined;
        cpu.hit_breakpoint = saved_hit;
        cpu.irq_asserted = saved_irq;
        cpu.fiq_asserted = saved_fiq;
        cpu.idle_blocked = saved_idle;
        for (index, value) in saved_registers.into_iter().enumerate() {
            cpu.registers[index] = value;
        }
        cpu.cpsr.raw_value = saved_cpsr;
        cpu.it_state = saved_it;
        cpu.current_instruction_it_state = saved_current_it;
        result
    }
}

fn cpu_access(access: GlAccess) -> CpuAccess {
    match access {
        GlAccess::Read => CpuAccess::Read,
        GlAccess::Write => CpuAccess::Write,
        GlAccess::Execute => CpuAccess::Execute,
    }
}

impl GLCPU for SessionGlCpu {
    fn register(&self, index: usize) -> u32 {
        self.cpu.borrow().registers[index]
    }

    fn set_register(&mut self, index: usize, value: u32) {
        self.cpu.borrow_mut().registers[index] = value;
    }

    fn context_id(&self) -> u32 {
        self.cpu.borrow().cp15.context_id
    }

    fn begin(&mut self) {}

    fn read32(&mut self, address: u32) -> Option<u32> {
        self.cpu.borrow_mut().read_data(address, 4).ok()
    }

    fn span(&mut self, address: u32, count: usize, access: GlAccess) -> bool {
        if count == 0 {
            return true;
        }
        if (address & 0xFFF) as usize + count > 0x1000 {
            return false;
        }
        let mut cpu = self.cpu.borrow_mut();
        cpu.translated_address(address, cpu_access(access)).is_ok()
    }

    fn read(&mut self, address: u32, dst: &mut [u8]) -> bool {
        let mut cpu = self.cpu.borrow_mut();
        let mut done = 0usize;
        let mut cursor = address;
        while done < dst.len() {
            let offset = (cursor & 0xFFF) as usize;
            let run = (dst.len() - done).min(0x1000 - offset);
            let Ok(physical) = cpu.translated_address(cursor, CpuAccess::Read) else {
                return false;
            };
            let Ok(bytes) = cpu.memory.read_bytes(run, physical) else {
                return false;
            };
            if bytes.len() != run {
                return false;
            }
            dst[done..done + run].copy_from_slice(&bytes);
            done += run;
            cursor = cursor.wrapping_add(run as u32);
        }
        true
    }

    fn write(&mut self, address: u32, src: &[u8]) -> bool {
        let mut cpu = self.cpu.borrow_mut();
        let mut done = 0usize;
        let mut cursor = address;
        while done < src.len() {
            let offset = (cursor & 0xFFF) as usize;
            let run = (src.len() - done).min(0x1000 - offset);
            let Ok(physical) = cpu.translated_address(cursor, CpuAccess::Write) else {
                return false;
            };
            if cpu.memory.write_bytes(&src[done..done + run], physical).is_err() {
                return false;
            }
            done += run;
            cursor = cursor.wrapping_add(run as u32);
        }
        true
    }

    fn contiguous_span(
        &mut self,
        address: u32,
        count: usize,
        access: GlAccess,
    ) -> Option<u32> {
        if count == 0 || (address & 0xFFF) as usize + count > 0x1000 {
            return None;
        }
        let mut cpu = self.cpu.borrow_mut();
        cpu.translated_address(address, cpu_access(access)).ok()?;
        Some(address)
    }

    /// Native host GL pointers must be real host addresses, not guest virtual
    /// ones: walk every touched page through the MMU and require the physical
    /// backing to be one contiguous host RAM region.
    fn contiguous_host_span(
        &mut self,
        address: u32,
        count: usize,
        access: GlAccess,
    ) -> Option<u64> {
        if count == 0 || u64::from(address) + count as u64 > (1u64 << 32) {
            return None;
        }
        let mut cpu = self.cpu.borrow_mut();
        let permission = cpu_access(access);
        let mut done = 0usize;
        let mut first: Option<u64> = None;
        while done < count {
            let cursor = address.wrapping_add(done as u32);
            let offset = (cursor & 0xFFF) as usize;
            let run = (count - done).min(0x1000 - offset);
            let physical = cpu.translated_address(cursor, permission).ok()?;
            let region = cpu.memory.fast_path_region(physical)?;
            if physical < region.region_base_address {
                return None;
            }
            let delta = u64::from(physical - region.region_base_address);
            if delta + run as u64 > region.region_length as u64 {
                return None;
            }
            let host = (region.pointer as u64).checked_add(delta)?;
            match first {
                None => first = Some(host),
                Some(base) => {
                    if host != base.checked_add(done as u64)? {
                        return None;
                    }
                }
            }
            done += run;
        }
        first
    }

    fn read_span_u32(&mut self, token: u32, offset: usize) -> Option<u32> {
        let address = token.checked_add(offset as u32)?;
        self.cpu.borrow_mut().read_data(address, 4).ok()
    }
}

/// Synchronous `IOSCall` adapter used by the session GL driver.
pub struct SessionGlCall {
    block_disk: Option<Rc<RefCell<BrightonBlockDisk>>>,
    ram_bytes: usize,
}

impl SessionGlCall {
    pub fn new(
        block_disk: Option<Rc<RefCell<BrightonBlockDisk>>>,
        ram_bytes: usize,
    ) -> Self {
        Self {
            block_disk,
            ram_bytes,
        }
    }
}

impl IOSCall<SessionGlCpu> for SessionGlCall {
    fn call(
        &mut self,
        cpu: &mut SessionGlCpu,
        function: u32,
        arguments: &[u32],
    ) -> Option<u32> {
        let disk = self.block_disk.as_ref();
        cpu.call_guest(function, arguments, disk, self.ram_bytes)
    }
}

fn sync_cpu_to_hook(ctx: &mut HookContext, cpu: &Rc<RefCell<Cpu>>) {
    let cpu = cpu.borrow();
    for index in 0..13 {
        ctx.registers.r[index] = cpu.registers[index];
    }
    ctx.registers.sp = cpu.registers[13];
    ctx.registers.lr = cpu.registers[14];
    ctx.registers.pc = cpu.registers[15];
    ctx.cpsr = brighton_hooks::Cpsr::from_raw(cpu.cpsr.raw_value);
    ctx.context_id = cpu.cp15.context_id;
    ctx.ttbr0 = cpu.cp15.ttbr0;
}

type Report = Rc<RefCell<Box<dyn FnMut(&str)>>>;

fn install_function_hook<F>(
    ctx: &mut HookContext,
    gl: &Rc<RefCell<SessionGl>>,
    cpu: &Rc<RefCell<Cpu>>,
    slide: u32,
    function: Function,
    build: &'static str,
    report: &Report,
    mut body: F,
) where
    F: FnMut(&mut SessionGl) -> bool + 'static,
{
    let address = function.unslid_address.wrapping_add(slide);
    let signature = function.signature;
    let gl = Rc::clone(gl);
    let cpu = Rc::clone(cpu);
    let report = Rc::clone(report);
    // 0 = not checked, 1 = ok, 2 = rejected
    let mut verified = 0u8;
    ctx.install_native(address, move |ctx| {
        if !ctx.cpsr.thumb_state() {
            return false;
        }
        ctx.memory_begin();
        if verified == 0 {
            let Some(found) = ctx.bytes_access(address, signature.len(), HookAccess::Execute)
            else {
                // The page may not be resident yet; check again on a later call.
                return false;
            };
            if found != signature {
                verified = 2;
                ctx.remove_native(address);
                (report.borrow_mut())(&format!(
                    "ios gl: hook at {address:08x} differs from {build}"
                ));
                return false;
            }
            verified = 1;
        }
        if verified != 1 {
            return false;
        }
        let handled = {
            let mut driver = gl.borrow_mut();
            body(&mut driver)
        };
        sync_cpu_to_hook(ctx, &cpu);
        handled
    });
}

fn install_direct_hook<F>(
    ctx: &mut HookContext,
    gl: &Rc<RefCell<SessionGl>>,
    cpu: &Rc<RefCell<Cpu>>,
    address: u32,
    mut body: F,
) where
    F: FnMut(&mut SessionGl) -> bool + 'static,
{
    let gl = Rc::clone(gl);
    let cpu = Rc::clone(cpu);
    ctx.install_native(address, move |ctx| {
        let handled = {
            let mut driver = gl.borrow_mut();
            body(&mut driver)
        };
        sync_cpu_to_hook(ctx, &cpu);
        handled
    });
}

/// Installs every GL hook for this firmware into `ctx`.
///
/// Returns the driver handle and the addresses that need CPU breakpoints.
pub fn install_gl_hooks(
    ctx: &mut HookContext,
    cpu: Rc<RefCell<Cpu>>,
    device: BrightonDevice,
    slide: u32,
    backend: Box<dyn BrightonGLBackend>,
    report: impl FnMut(&str) + 'static,
    presented: Rc<Cell<bool>>,
    block_disk: Option<Rc<RefCell<BrightonBlockDisk>>>,
    ram_bytes: usize,
) -> (Rc<RefCell<SessionGl>>, Vec<u32>) {
    let report: Report = Rc::new(RefCell::new(Box::new(report)));
    let firmware = match device.firmware {
        BrightonFirmware::IOS3 => BrightonIOSGLFirmware::IOS3,
        BrightonFirmware::IOS5 => BrightonIOSGLFirmware::IOS5,
        BrightonFirmware::IOS6 => BrightonIOSGLFirmware::IOS6,
    };
    let build = firmware.build;
    let driver_report = {
        let report = Rc::clone(&report);
        move |message: &str| (report.borrow_mut())(message)
    };
    let adapter = SessionGlCpu::new(Rc::clone(&cpu));
    let mut driver = BrightonIOSGL::new(
        adapter,
        device,
        slide,
        None,
        SessionGlCall::new(block_disk, ram_bytes),
        backend,
        driver_report,
    );
    driver.set_did_present(move || presented.set(true));
    let gl = Rc::new(RefCell::new(driver));
    let mut addresses = Vec::new();

    let install_function = |ctx: &mut HookContext,
                                addresses: &mut Vec<u32>,
                                function: Function,
                                body: Box<dyn FnMut(&mut SessionGl) -> bool>| {
        addresses.push(function.unslid_address.wrapping_add(slide));
        let mut body = body;
        install_function_hook(
            ctx,
            &gl,
            &cpu,
            slide,
            function,
            build,
            &report,
            move |driver| body(driver),
        );
    };

    match firmware.engine {
        Some(engine) => {
            install_function(
                ctx,
                &mut addresses,
                engine.create_context,
                Box::new(|driver| driver.create_context()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.destroy_context,
                Box::new(|driver| driver.destroy_context()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.set_integer,
                Box::new(|driver| driver.set_integer()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.bind_view_es,
                Box::new(|driver| driver.bind_view()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.present_view_es,
                Box::new(|driver| driver.present_view()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.copy_attributes,
                Box::new(|driver| driver.copy_attributes()),
            );
            for function in [
                engine.get_integer,
                engine.attach_drawable,
                engine.attach_drawable_with_options,
            ] {
                let name = format!("gli function {:08x}", function.unslid_address);
                install_function(
                    ctx,
                    &mut addresses,
                    function,
                    Box::new(move |driver| driver.unsupported_hook(&name)),
                );
            }
            install_function(
                ctx,
                &mut addresses,
                engine.tex_image_iosurface,
                Box::new(|driver| driver.note_tex_image_surface()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.swap_set_layer,
                Box::new(|driver| driver.present()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.surface_lock,
                Box::new(|driver| driver.read_back()),
            );
            install_function(
                ctx,
                &mut addresses,
                engine.swap_notification,
                Box::new(|driver| driver.signal_swap()),
            );
            for (index, result) in [1u32, 0, 0].into_iter().enumerate() {
                let address = CALLBACK_BASE + (index as u32) * 4;
                addresses.push(address);
                let result = result;
                ctx.install_native(address, move |ctx| {
                    ctx.registers[0] = result;
                    true
                });
            }
            let slot_base = if firmware.engine.is_none() {
                IOS3_SLOT_BASE
            } else {
                brighton_display::gl::SLOT_BASE
            };
            for slot in 0..firmware.slot_count {
                let address = slot_base + (slot as u32) * 4;
                addresses.push(address);
                let slot = slot as u32;
                install_direct_hook(ctx, &gl, &cpu, address, move |driver| {
                    driver.dispatch_slot(slot)
                });
            }
        }
        None => {
            install_function(
                ctx,
                &mut addresses,
                ios3_compositor::SOFTWARE_RENDERER,
                Box::new(|driver| driver.ios3_software_renderer_hook()),
            );
            install_function(
                ctx,
                &mut addresses,
                ios3_compositor::DESTROY_RENDERER,
                Box::new(|driver| driver.ios3_destroy_renderer_hook()),
            );
            install_function(
                ctx,
                &mut addresses,
                ios3_compositor::SWAP_SET_LAYER,
                Box::new(|driver| driver.present()),
            );
            install_function(
                ctx,
                &mut addresses,
                ios3_compositor::SURFACE_LOCK,
                Box::new(|driver| driver.read_back()),
            );
            install_function(
                ctx,
                &mut addresses,
                IO3_DLOPEN,
                Box::new(|driver| driver.ios3_load_bundle()),
            );
            install_function(
                ctx,
                &mut addresses,
                IO3_DLSYM,
                Box::new(|driver| driver.ios3_symbol()),
            );
            for index in 0..16usize {
                let address = IO3_STUB_BASE + (index as u32) * 4;
                addresses.push(address);
                install_direct_hook(ctx, &gl, &cpu, address, move |driver| {
                    driver.ios3_stub(index)
                });
            }
            for slot in 0..firmware.slot_count {
                let address = IOS3_SLOT_BASE + (slot as u32) * 4;
                addresses.push(address);
                let executor = IOS3_EXECUTOR[slot];
                if executor < 0 {
                    install_direct_hook(ctx, &gl, &cpu, address, move |driver| {
                        driver.dispatch_slot(executor as u32)
                    });
                } else {
                    let executor = executor as u32;
                    install_direct_hook(ctx, &gl, &cpu, address, move |driver| {
                        driver.dispatch_slot(executor)
                    });
                }
            }
        }
    }

    (gl, addresses)
}

/// Constant exported for tests: the GL token base.
pub const GL_TOKEN_BASE: u32 = TOKEN_BASE;
