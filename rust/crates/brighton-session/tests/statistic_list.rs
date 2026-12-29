use std::collections::{HashMap, HashSet};

use brighton_cpu_dbt::dbt_engine::Statistics as DbtStatistics;
use brighton_session::{EmulationSession, Statistic};

fn list(dbt: Option<&DbtStatistics>, hook: &[Statistic]) -> Vec<Statistic> {
    EmulationSession::statistic_list(
        100,
        200,
        300,
        0,
        0,
        0,
        0,
        0,
        dbt,
        true,
        hook,
    )
}

#[test]
fn names_are_distinct_dotted_and_stable_without_the_translator() {
    let stats = DbtStatistics::default();
    let with = list(Some(&stats), &[]);
    let without = list(None, &[]);
    let with_names: Vec<&str> = with.iter().map(|statistic| statistic.name.as_str()).collect();
    let without_names: Vec<&str> = without
        .iter()
        .map(|statistic| statistic.name.as_str())
        .collect();
    assert_eq!(with_names, without_names);
    let unique: HashSet<&str> = with_names.iter().copied().collect();
    assert_eq!(unique.len(), with.len());
    for statistic in &with {
        assert!(statistic.name.contains('.'), "{}", statistic.name);
        assert!(!statistic.name.contains([' ', '\t', '\n']));
    }
    assert!(without
        .iter()
        .skip(3)
        .filter(|statistic| !statistic.level)
        .all(|statistic| statistic.value == 0));
}

#[test]
fn values_come_from_their_sources() {
    let mut stats = DbtStatistics::default();
    stats.blocks_translated = 7;
    stats.flushes = 2;
    stats.translate_nanoseconds = 9;
    stats.exit_reasons = [1, 2, 3, 4, 5];
    let values = list(Some(&stats), &[]);
    let found: HashMap<&str, &Statistic> = values
        .iter()
        .map(|statistic| (statistic.name.as_str(), statistic))
        .collect();
    assert_eq!(found["engine.retired"].value, 100);
    assert_eq!(found["engine.virtual_time"].value, 200);
    assert_eq!(found["engine.idle_ns"].value, 300);
    assert_eq!(found["engine.blocks"].value, 7);
    assert_eq!(found["engine.flushes"].value, 2);
    assert_eq!(found["engine.translate_ns"].value, 9);
    assert_eq!(
        [
            found["engine.exit.interpreted"].value,
            found["engine.exit.limit"].value,
            found["engine.exit.tlb"].value,
            found["engine.exit.table"].value,
            found["engine.exit.link"].value,
        ],
        [1, 2, 3, 4, 5]
    );
    assert_eq!(found["engine.panel_lit"].value, 1);
    assert!(found["engine.panel_lit"].level);
    assert!(!found["engine.retired"].level);
}

#[test]
fn hook_counters_follow_the_engine_ones() {
    let engine_only = list(None, &[]);
    let combined = list(
        None,
        &[
            Statistic {
                name: "hook.game_presents".to_owned(),
                level: false,
                value: 5,
            },
            Statistic {
                name: "hook.depth".to_owned(),
                level: true,
                value: 2,
            },
        ],
    );
    assert_eq!(&combined[..engine_only.len()], engine_only.as_slice());
    let tail = &combined[combined.len() - 2..];
    assert_eq!(tail[0].name, "hook.game_presents");
    assert_eq!(tail[1].name, "hook.depth");
    assert_eq!(tail[0].value, 5);
    assert_eq!(tail[1].value, 2);
    assert!(!tail[0].level);
    assert!(tail[1].level);
}

#[test]
fn wait_and_work_counters_have_separate_sources() {
    let list = EmulationSession::statistic_list(
        0,
        0,
        300,
        100,
        200,
        700,
        0,
        0,
        None,
        false,
        &[],
    );
    let found: HashMap<&str, u64> = list
        .iter()
        .map(|statistic| (statistic.name.as_str(), statistic.value))
        .collect();
    assert_eq!(found["engine.pacing_ns"], 100);
    assert_eq!(found["engine.wfi_wait_ns"], 200);
    assert_eq!(found["engine.busy_ns"], 700);
    assert_eq!(found["engine.idle_ns"], 300);
}

#[test]
fn lag_forgiveness_counters_come_from_their_source() {
    let list = EmulationSession::statistic_list(
        0,
        0,
        0,
        0,
        0,
        0,
        4,
        1_300_000_000,
        None,
        false,
        &[],
    );
    let found: HashMap<&str, &Statistic> = list
        .iter()
        .map(|statistic| (statistic.name.as_str(), statistic))
        .collect();
    assert_eq!(found["engine.lag_forgiven"].value, 4);
    assert_eq!(found["engine.lag_forgiven_ns"].value, 1_300_000_000);
    assert!(!found["engine.lag_forgiven"].level);
}
