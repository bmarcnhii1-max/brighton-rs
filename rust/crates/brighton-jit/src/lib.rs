//! Port of core/jit C helpers (`core/jit/brighton_jit.c`,
//! `core/jit/brighton_thread.c` and the thread helpers from
//! `core/host/brighton_host_threads.h`).
//!
//! The crate provides safe wrappers ([`JitRegion`], [`select_cpus`],
//! [`spawn`], ...) alongside the raw C-compatible entry points
//! (`brighton_jit_allocate`, `brighton_thread_begin`, ...).

pub mod jit;
pub mod thread;

pub use jit::{
    brighton_flag_load, brighton_flag_store, brighton_jit_allocate, brighton_jit_debugger_attached,
    brighton_jit_invalidate, brighton_jit_release, debugger_attached, flag_load, flag_store,
    last_error, JitMode, JitRegion, EINVAL, EIO,
};
pub use thread::{
    brighton_thread_begin, brighton_thread_end, brighton_thread_pause, brighton_thread_select_cpus,
    brighton_thread_set_hooks, brighton_thread_work, begin_thread, current_thread_id, end_thread,
    hooks, join, pause_thread, select_cpus, set_hooks, spawn, spawn_detached, threads_equal,
    work_thread, JoinHandle, ThreadBegin, ThreadEnd, ThreadHandle, ThreadHooks, ThreadWork,
};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_exports_are_reachable() {
        assert_eq!(crate::JitMode::None as i32, 0);
        assert_eq!(crate::JitMode::Rwx as i32, 1);
        assert_eq!(crate::JitMode::DualMapped as i32, 2);
    }
}
