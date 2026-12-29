use brighton_session::BrightonWorkTiming;

#[test]
fn work_reports_exclude_pacing_and_awaiting() {
    let mut timing = BrightonWorkTiming::new(0);
    timing.waited(6, true);
    assert_eq!(timing.finish(10, 6, 10, 10, false), Some(4));
    timing.waited(8, false);
    assert_eq!(timing.finish(10, 8, 20, 10, true), None);
    assert_eq!(timing.busy_nanoseconds(), 6);
    assert_eq!(timing.pacing_nanoseconds(), 6);
    assert_eq!(timing.awaiting_nanoseconds(), 8);
    assert_eq!(timing.idle_nanoseconds(), 14);
    assert_eq!(timing.finish(10, 0, 30, 10, false), Some(10));
}

#[test]
fn short_chunks_accumulate_one_report_per_host_period() {
    let mut timing = BrightonWorkTiming::new(100);
    assert_eq!(timing.finish(3, 0, 103, 10, false), None);
    assert_eq!(timing.finish(4, 2, 107, 10, false), None);
    assert_eq!(timing.finish(3, 0, 110, 10, false), Some(8));
    assert_eq!(timing.finish(1, 0, 111, 20, false), None);
    assert_eq!(timing.finish(19, 0, 130, 20, false), Some(20));
}

#[test]
fn zero_work_and_oversized_wait_never_create_negative_report() {
    let mut timing = BrightonWorkTiming::new(0);
    assert_eq!(timing.finish(10, 11, 10, 10, false), None);
    assert_eq!(timing.busy_nanoseconds(), 0);
    assert_eq!(timing.finish(0, 0, 20, 10, false), None);
}

#[test]
fn forgiven_lags_are_counted_with_their_total() {
    let mut timing = BrightonWorkTiming::new(0);
    timing.forgave(1_300_000_000);
    timing.forgave(200_000_000);
    assert_eq!(timing.forgiven_lags(), 2);
    assert_eq!(timing.forgiven_lag_nanoseconds(), 1_500_000_000);
}
