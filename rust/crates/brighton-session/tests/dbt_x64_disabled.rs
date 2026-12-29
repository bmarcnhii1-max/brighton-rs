//! The DBT switch falls back to the interpreter cleanly.
#![cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "linux")))]

use std::cell::RefCell;
use std::rc::Rc;

use brighton_cpu::armv7::Cpu;
use brighton_memory::{FlatPhysicalMemory, SharedSegmentedMemoryBus};
use brighton_session::dbt_session::{CodeWatchBus, DbtSession, DbtShared};

const RAM_BASE: u32 = 0x4000_0000;
const RAM_LENGTH: usize = 1 << 20;

#[test]
fn disabled_request_returns_no_engine() {
    std::env::set_var("BRIGHTON_NO_DBT", "1");
    let ram = FlatPhysicalMemory::try_new(RAM_LENGTH, RAM_BASE).unwrap();
    let bus = SharedSegmentedMemoryBus::new(vec![Box::new(ram)]);
    let region = bus.fast_path_region_shared(RAM_BASE).unwrap();
    let shared = Rc::new(RefCell::new(DbtShared::new(
        RAM_BASE,
        RAM_LENGTH as u32,
        region.pointer as u64,
    )));
    let cpu = Rc::new(RefCell::new(Cpu::new(Box::new(CodeWatchBus::new(
        bus,
        shared.clone(),
    )))));
    let dbt = DbtSession::new(cpu, shared, None);
    std::env::remove_var("BRIGHTON_NO_DBT");
    assert!(dbt.is_none());
}
