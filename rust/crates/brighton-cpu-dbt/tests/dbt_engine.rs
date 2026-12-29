use std::collections::HashSet;

use brighton_cpu_dbt::dbt_engine::{
    DBTEngine, EngineOptions, HostBackend, HostExecutionState, RunResult,
};
use brighton_cpu_dbt::jit_memory::MemoryJit;

mod common;
use common::FakeCpu;

fn fake(engine: &mut DBTEngine) -> &mut FakeCpu {
    engine
        .cpu_mut()
        .as_any_mut()
        .unwrap()
        .downcast_mut::<FakeCpu>()
        .unwrap()
}

fn options_async() -> EngineOptions {
    EngineOptions {
        async_translation: true,
        measure_translation: true,
        ..EngineOptions::default()
    }
}

fn options_sync() -> EngineOptions {
    EngineOptions {
        async_translation: false,
        ..EngineOptions::default()
    }
}

fn new_engine(
    ram_length: usize,
    cache_bytes: Option<usize>,
    options: EngineOptions,
    set_up: impl FnOnce(&mut FakeCpu),
) -> DBTEngine {
    let mut cpu = FakeCpu::new(ram_length);
    set_up(&mut cpu);
    let region_size = cache_bytes.unwrap_or(2 << 20).max(2 << 20);
    DBTEngine::new(
        Box::new(cpu),
        Box::new(MemoryJit::new(region_size)),
        Box::new(brighton_cpu_dbt::dbt_engine::NullHost),
        cache_bytes,
        options,
    )
    .expect("engine")
}

fn engine_with_branch() -> DBTEngine {
    new_engine(65536, None, options_async(), |cpu| {
        cpu.write_word32(0, 0xEA00_0000); // b to 8
        cpu.write_word32(8, 0xE3A0_0001); // mov r0, #1
        cpu.write_word32(12, 0xEAFF_FFFE); // b .
    })
}

#[test]
fn finished_speculation_uses_executable_memory_only_on_demand() {
    let mut engine = engine_with_branch();
    assert!(engine.code_at(0, false).is_some());
    assert_eq!(engine.statistics.blocks_translated, 1);
    assert_eq!(engine.statistics.async_requests, 1);
    let translated = engine.statistics.blocks_translated;
    let native_bytes = engine.statistics.code_bytes;
    engine.finish_translations();
    assert_eq!(engine.statistics.async_installed, 0);
    assert_eq!(engine.statistics.async_dropped, 0);
    assert_eq!(engine.statistics.blocks_translated, translated);
    assert_eq!(engine.statistics.code_bytes, native_bytes);
    assert!(engine.code_at(8, false).is_some());
    assert_eq!(engine.statistics.blocks_translated, translated + 1);
    assert!(engine.statistics.code_bytes > native_bytes);
    assert_eq!(engine.statistics.async_installed, 1);
}

#[test]
fn prepared_snapshot_is_checked_again_on_demand() {
    let mut engine = engine_with_branch();
    assert!(engine.code_at(0, false).is_some());
    engine.finish_translations();
    assert_eq!(engine.statistics.async_dropped, 0);
    fake(&mut engine).write_word32(8, 0xE3A0_0002); // mov r0, #2
    assert!(engine.code_at(8, false).is_some());
    assert_eq!(engine.statistics.async_installed, 0);
    assert_eq!(engine.statistics.async_dropped, 1);
    assert_eq!(engine.statistics.blocks_translated, 2);
}

#[test]
fn prepared_results_are_discarded_after_invalidation_settings_change_or_flush() {
    for invalidate in 0..3 {
        let mut engine = engine_with_branch();
        assert!(engine.code_at(0, false).is_some());
        engine.finish_translations();
        match invalidate {
            0 => engine.code_was_written(0),
            1 => engine.set_stop_addresses(HashSet::from([8])),
            _ => engine.flush(),
        }
        assert_eq!(engine.statistics.async_dropped, 1, "case {invalidate}");
        assert_eq!(engine.statistics.async_installed, 0);
        assert_eq!(engine.statistics.blocks_translated, 1);
    }
}

#[test]
fn page_invalidation_drops_finished_or_in_flight_speculation() {
    let mut engine = engine_with_branch();
    assert!(engine.code_at(0, false).is_some());
    engine.code_was_written(0);
    assert_eq!(engine.statistics.invalidated_blocks, 1);
    engine.code_was_written(0);
    assert_eq!(engine.statistics.invalidated_blocks, 1);
    engine.finish_translations();
    assert_eq!(engine.statistics.async_dropped, 1);
    assert_eq!(engine.statistics.blocks_translated, 1);
}

#[test]
fn guest_bytes_changed_outside_the_cpu_reject_the_snapshot() {
    let mut engine = engine_with_branch();
    assert!(engine.code_at(0, false).is_some());
    fake(&mut engine).write_word32(8, 0xE3A0_0002);
    engine.finish_translations();
    assert_eq!(engine.statistics.async_dropped, 1);
    assert_eq!(engine.statistics.blocks_translated, 1);
}

#[test]
fn changed_stop_addresses_reject_old_settings() {
    let mut engine = engine_with_branch();
    assert!(engine.code_at(0, false).is_some());
    engine.set_stop_addresses(HashSet::from([8]));
    engine.finish_translations();
    assert_eq!(engine.statistics.async_dropped, 1);
    assert_eq!(engine.statistics.blocks_translated, 1);
}

#[test]
fn flush_rejects_previous_generation() {
    let mut engine = engine_with_branch();
    assert!(engine.code_at(0, false).is_some());
    engine.flush();
    engine.finish_translations();
    assert_eq!(engine.statistics.async_dropped, 1);
    assert_eq!(engine.statistics.blocks_translated, 1);
}

#[test]
fn unused_prepared_blocks_stay_bounded_and_do_not_enter_the_executable_cache() {
    let mut engine = new_engine(65536, None, options_async(), |cpu| {
        for index in 0..80u32 {
            let source = index * 16;
            cpu.write_word32(source, 0xEA00_0000); // b to source + 8
            cpu.write_word32(source + 8, 0xEAFF_FFFE);
        }
    });
    for index in 0..80u32 {
        let source = index * 16;
        assert!(engine.code_at(source, false).is_some());
        engine.finish_translations();
    }
    assert_eq!(engine.statistics.blocks_translated, 80);
    assert_eq!(engine.statistics.async_requests, 80);
    assert_eq!(engine.statistics.async_installed, 0);
    assert!(engine.statistics.async_dropped >= 16);
}

#[test]
fn eviction_keeps_other_chunks_and_never_resets_the_tlb() {
    let mut engine = new_engine(1 << 20, Some(1 << 20), options_sync(), |cpu| {
        for index in 0..24000u32 {
            let address = index * 16;
            cpu.write_word32(address, 0xE3A0_0000 | (index & 255));
            cpu.write_word32(address + 4, 0xEAFF_FFFE);
        }
    });
    let tlb_flushes = fake(&mut engine).tlb_flushes;
    let mut last = 0u32;
    for index in 0..24000u32 {
        let address = index * 16;
        assert!(engine.code_at(address, false).is_some());
        last = address;
    }
    assert!(engine.statistics.cache_evictions > 0);
    assert_eq!(engine.statistics.flushes, 0);
    assert_eq!(fake(&mut engine).tlb_flushes, tlb_flushes);
    let count = engine.statistics.blocks_translated;
    assert!(engine.code_at(last, false).is_some());
    assert_eq!(engine.statistics.blocks_translated, count, "the newest chunk remains cached");
    assert!(engine.code_at(0, false).is_some());
    assert_eq!(engine.statistics.blocks_translated, count + 1, "the reclaimed oldest block is compiled again");
}

#[test]
fn self_modifying_page_invalidation_and_replacement() {
    let mut engine = new_engine(65536, None, options_sync(), |cpu| {
        cpu.write_word32(0, 0xE3A0_2007); // mov r2, #7
        cpu.write_word32(4, 0xEAFF_FFFE); // b .
    });
    assert!(engine.code_at(0, false).is_some());
    assert_eq!(fake(&mut engine).withhold_calls, vec![0]);
    assert_eq!(engine.statistics.blocks_translated, 1);
    fake(&mut engine).write_word32(0, 0xE3A0_2009); // mov r2, #9 replaces it
    engine.code_was_written(0);
    assert_eq!(engine.statistics.pages_invalidated, 1);
    assert_eq!(engine.statistics.blocks_translated, 1);
    assert_eq!(fake(&mut engine).restore_calls, vec![0]);
    assert!(engine.code_at(0, false).is_some());
    assert_eq!(engine.statistics.blocks_translated, 2);
}

#[test]
fn repeated_code_writes_keep_page_indexes_bounded_across_wraps() {
    let mut engine = new_engine(65536, Some(1 << 20), options_sync(), |_| {});
    let count = 24000u32;
    for index in 0..count {
        fake(&mut engine).write_word32(0, 0xE3A0_0000 | (index & 255));
        fake(&mut engine).write_word32(4, 0xEAFF_FFFE);
        assert!(engine.code_at(0, false).is_some());
        engine.code_was_written(0);
    }
    assert!(engine.statistics.cache_evictions > 0);
    assert_eq!(engine.statistics.flushes, 0);
    assert!(engine.keys_by_virtual_page_entry_count() < 2000);
}

#[test]
fn untranslated_code_writes_do_not_accumulate_page_indexes() {
    let mut engine = new_engine(65536, None, options_sync(), |cpu| {
        cpu.write_word16(4, 0x0F10);
    });
    for index in 0..2000 {
        fake(&mut engine).write_word32(0, 0xEE02_BF08); // IT eq; MCR p15
        if index != 0 {
            engine.code_was_written(0);
        }
        assert_eq!(engine.code_at(0, true), None);
    }
    assert_eq!(engine.statistics.blocks_translated, 0);
    assert_eq!(engine.statistics.pages_invalidated, 1999);
    assert_eq!(engine.keys_by_virtual_page_entry_count(), 1);
    fake(&mut engine).write_word32(0, 0xE7FE_2107); // movs r1, #7; b .
    engine.code_was_written(0);
    assert!(engine.code_at(0, true).is_some());
    assert_eq!(engine.statistics.blocks_translated, 1);
}

#[test]
fn linking_patches_a_slot_and_unlink_restores_the_unlinked_path() {
    let mut engine = new_engine(65536, None, options_sync(), |cpu| {
        cpu.write_word32(0, 0xEAFF_FFFF); // b to 4
        cpu.write_word32(4, 0xEAFF_FFFE); // b .
    });
    let code0 = engine.code_at(0, false).expect("block 0");
    let code4 = engine.code_at(4, false).expect("block 4");
    let key0 = DBTEngine::translation_key(0, false, 0);
    let key4 = DBTEngine::translation_key(4, false, 0);
    let slots0 = engine.block_link_slots(key0);
    assert_eq!(slots0.len(), 1);
    let slots4 = engine.block_link_slots(key4);
    assert_eq!(slots4.len(), 1);
    let slot = slots0[0];
    engine.link_slot(slot, code4, key4);
    assert_eq!(engine.statistics.links, 1);
    assert_eq!(engine.link_slot_target(slot), Some(key4));
    let word = engine.region().read_u32(slot * 4);
    let delta = ((word & 0x03FF_FFFF) << 6) as i32 >> 6;
    assert_eq!((word >> 26) & 0x3F, 0b000101);
    assert_eq!(slot as i64 + delta as i64, (code4 / 4) as i64);
    let _ = code0;
    engine.code_was_written(0);
    assert_eq!(engine.link_slot_target(slot), None);
    assert_eq!(engine.statistics.invalidated_blocks, 2);
}

#[test]
fn run_reports_not_translated_and_deopt_through_the_host_boundary() {
    let mut engine = new_engine(65536, None, options_sync(), |cpu| {
        cpu.write_word32(0, 0xE3A0_0001);
        cpu.write_word32(4, 0xEAFF_FFFE);
    });
    assert_eq!(engine.run(1), RunResult::Ran);
    assert_eq!(engine.statistics.entries, 1);
    assert_eq!(engine.statistics.blocks_translated, 1);

    let mut stopped = new_engine(65536, None, options_sync(), |cpu| {
        cpu.write_word32(0, 0xE3A0_0001);
        cpu.write_word32(4, 0xEAFF_FFFE);
    });
    stopped.set_stop_addresses(HashSet::from([0]));
    assert_eq!(stopped.run(1), RunResult::NotTranslated);
    assert_eq!(stopped.statistics.not_translated_arm, 1);

    struct DeoptHost;
    impl HostBackend for DeoptHost {
        fn enter(&mut self, state: HostExecutionState<'_>) {
            state.context.store_u32(brighton_cpu_dbt::constants::Context::EXIT_DEOPT, 1);
            state.context.store_u32(brighton_cpu_dbt::constants::Context::THUMB, 0);
        }
    }
    let cpu = FakeCpu::new(65536);
    let mut deopt_engine = DBTEngine::new(
        Box::new(cpu),
        Box::new(MemoryJit::new(2 << 20)),
        Box::new(DeoptHost),
        None,
        options_sync(),
    )
    .unwrap();
    // guest pc 0 has no code, so provide it through a fresh page snapshot
    let engine_cpu = deopt_engine
        .cpu_mut()
        .as_any_mut()
        .unwrap()
        .downcast_mut::<FakeCpu>()
        .unwrap();
    engine_cpu.write_word32(0, 0xEAFF_FFFE);
    assert_eq!(deopt_engine.run(1), RunResult::Deopted);
    assert_eq!(deopt_engine.statistics.deopts, 1);
}

#[test]
fn inspect_translation_and_snippets() {
    let mut engine = new_engine(65536, None, options_sync(), |cpu| {
        cpu.write_word32(0, 0xE3A0_0001);
        cpu.write_word32(4, 0xEAFF_FFFE);
    });
    let (words, instructions) = engine.inspect_translation(0, false).expect("inspection");
    assert!(instructions >= 1);
    assert!(!words.is_empty());

    let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran_clone = ran.clone();
    engine.register_snippet(
        0x100,
        false,
        0x104,
        Box::new(move |_cpu| {
            ran_clone.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        }),
    );
    assert_eq!(engine.run_snippet(0), 1);
    assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(engine.statistics.snippets_run, 1);
}


