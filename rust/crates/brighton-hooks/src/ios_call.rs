//! Runs one iOS function on behalf of a native hook, ported from
//! `BrightonIOSCall.swift`.
//!
//! A native hook cannot allocate iOS memory itself, and the iOS allocator has
//! to run in the iOS address space. `call` saves the hooked function's
//! registers, points the CPU at the callee with a return address that is
//! itself a native function, and lets translated code run. When the callee
//! returns, the registers come back and `completion` finishes the hooked
//! function: `true` returns to its caller, `false` hands the call to the iOS
//! own code at the hooked entry point.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::context::HookContext;

/// Unmapped, so only the native function table ever sees it.
pub const RETURN_ADDRESS: u32 = 0x0000_2000;
/// iOS code runs below the hooked function's stack pointer, a hook keeps
/// nothing there.
const STACK_GAP: u32 = 0x80;
const DEPTH_LIMIT: usize = 16;

/// Completion invoked when the called iOS function returns.
pub type Completion = Box<dyn FnMut(&mut HookContext, u32) -> bool>;

struct Frame {
    registers: [u32; 13],
    stack_pointer: u32,
    link_register: u32,
    entry: u32,
    thumb: bool,
    completion: Completion,
}

struct State {
    frames: HashMap<u64, Frame>,
}

/// Shared handle to the per-CPU iOS call trampoline.
#[derive(Clone)]
pub struct BrightonIOSCall {
    state: Rc<RefCell<State>>,
}

impl Default for BrightonIOSCall {
    fn default() -> Self {
        Self::new()
    }
}

impl BrightonIOSCall {
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                frames: HashMap::new(),
            })),
        }
    }

    /// Creates the trampoline and installs its return hook in `ctx`, matching
    /// the Swift `init(cpu:)`.
    pub fn install(ctx: &mut HookContext) -> Self {
        let call = Self::new();
        let finish = call.clone();
        ctx.install_native(RETURN_ADDRESS, move |ctx| finish.finish(ctx));
        call
    }

    /// The caller returns false so translated code goes on into `function`,
    /// Thumb code when its bit 0 is set, ARM code otherwise. A failed setup
    /// also returns false: the hooked function then runs in the iOS unchanged.
    pub fn call(
        &self,
        ctx: &mut HookContext,
        function: u32,
        arguments: &[u32],
        completion: Completion,
    ) -> bool {
        {
            let mut state = self.state.borrow_mut();
            if arguments.len() > 4
                || state.frames.len() >= DEPTH_LIMIT
                || !(function & 2 == 0 || function & 1 == 1)
            {
                return false;
            }
            let stack = ctx.registers.sp.wrapping_sub(STACK_GAP) & !7;
            let key = Self::key(ctx.context_id, stack);
            if state.frames.contains_key(&key) {
                return false;
            }
            let mut registers = [0u32; 13];
            registers.copy_from_slice(&ctx.registers.r[..13]);
            state.frames.insert(
                key,
                Frame {
                    registers,
                    stack_pointer: ctx.registers.sp,
                    link_register: ctx.registers.lr,
                    entry: ctx.registers.pc,
                    thumb: ctx.cpsr.thumb_state(),
                    completion,
                },
            );
        }
        for (index, &value) in arguments.iter().enumerate() {
            ctx.registers[index] = value;
        }
        let stack = ctx.registers.sp.wrapping_sub(STACK_GAP) & !7;
        ctx.registers.sp = stack;
        ctx.registers.lr = RETURN_ADDRESS | 1;
        ctx.registers.pc = function & !1;
        ctx.cpsr.set_thumb_state(function & 1 != 0);
        false
    }

    fn finish(&self, ctx: &mut HookContext) -> bool {
        let (mut completion, result) = {
            let mut state = self.state.borrow_mut();
            let key = Self::key(ctx.context_id, ctx.registers.sp);
            let Some(frame) = state.frames.remove(&key) else {
                return false;
            };
            let result = ctx.registers[0];
            ctx.registers.r[..13].copy_from_slice(&frame.registers[..13]);
            ctx.registers.sp = frame.stack_pointer;
            ctx.registers.lr = frame.link_register;
            ctx.registers.pc = frame.entry;
            ctx.cpsr.set_thumb_state(frame.thumb);
            (frame.completion, result)
        };
        completion(ctx, result)
    }

    fn key(context_id: u32, stack: u32) -> u64 {
        (u64::from(stack) << 8) | u64::from(context_id & 0xFF)
    }
}
