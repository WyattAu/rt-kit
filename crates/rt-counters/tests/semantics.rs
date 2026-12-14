//! Concrete semantics: delta integrity under monotonic, restart, and
//! wrap interpretations, zero-window rates, snapshot reads, and shard
//! merge.

use rt_counters::{
    CounterDelta, CounterKind, CounterReading, CounterSnapshot, DecreasePolicy, DeltaIntegrity,
};

const K: CounterKind = CounterKind::ContextSwitches;

fn reading(value: u64, at_ns: u64) -> CounterReading {
    CounterReading::new(K, value, at_ns)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn monotonic_delta_is_the_difference() {
    let delta = CounterDelta::between(
        reading(100, 1_000),
        reading(450, 2_000),
        DecreasePolicy::Restart,
    );
    assert_eq!(
        delta.map(|d| (d.delta(), d.elapsed_ns(), d.integrity(), d.samples())),
        Some((350, 1_000, DeltaIntegrity::Monotonic, 2))
    );
}

#[test]
fn equal_readings_yield_zero_delta() {
    let delta = CounterDelta::between(reading(7, 10), reading(7, 20), DecreasePolicy::Wrap);
    assert_eq!(
        delta.map(|d| (d.delta(), d.integrity())),
        Some((0, DeltaIntegrity::Monotonic))
    );
}

#[test]
fn restart_policy_flags_a_decrease() {
    let delta = CounterDelta::between(reading(900, 10), reading(100, 20), DecreasePolicy::Restart);
    assert_eq!(
        delta.map(|d| (d.delta(), d.integrity())),
        Some((100, DeltaIntegrity::Restarted))
    );
}

#[test]
fn wrap_policy_computes_the_span() {
    let prev = u64::MAX - 9;
    let curr = 5;
    let delta = CounterDelta::between(reading(prev, 10), reading(curr, 20), DecreasePolicy::Wrap);
    // 2^64 - prev + curr = 10 + 5.
    assert_eq!(
        delta.map(|d| (d.delta(), d.integrity())),
        Some((15, DeltaIntegrity::Wrapped))
    );
}

#[test]
fn kind_mismatch_is_rejected() {
    let prev = CounterReading::new(CounterKind::ContextSwitches, 1, 0);
    let curr = CounterReading::new(CounterKind::SwapIn, 2, 1);
    assert_eq!(
        CounterDelta::between(prev, curr, DecreasePolicy::Restart),
        None
    );
}

#[test]
fn timestamp_regression_is_rejected() {
    let delta = CounterDelta::between(reading(1, 20), reading(2, 10), DecreasePolicy::Restart);
    assert_eq!(delta, None);
}

#[test]
fn zero_window_has_no_rate() {
    let delta = CounterDelta::between(reading(10, 50), reading(90, 50), DecreasePolicy::Restart);
    assert_eq!(delta.map(CounterDelta::rate_per_sec), Some(None));
    assert_eq!(delta.map(CounterDelta::rate_per_ns), Some(None));
}

#[test]
fn rate_per_sec_uses_nanoseconds() {
    // 900 events in 0.5 s = 1800 events/s.
    let delta = CounterDelta::between(
        reading(100, 0),
        reading(1_000, 500_000_000),
        DecreasePolicy::Restart,
    );
    let rate = delta.and_then(CounterDelta::rate_per_sec);
    assert_eq!(rate.map(|r| close(r, 1_800.0)), Some(true));
}

#[test]
fn rate_per_ns_is_the_per_second_rate_over_1e9() {
    let delta = CounterDelta::between(
        reading(3, 7),
        reading(103, 1_000_007),
        DecreasePolicy::Restart,
    );
    let per_ns = delta.and_then(CounterDelta::rate_per_ns);
    let per_sec = delta.and_then(CounterDelta::rate_per_sec);
    assert_eq!(
        per_ns.zip(per_sec).map(|(a, b)| close(a * 1e9, b)),
        Some(true)
    );
}

#[test]
fn merge_sums_deltas_and_samples() {
    let a = CounterDelta::between(reading(10, 0), reading(40, 100), DecreasePolicy::Restart);
    let b = CounterDelta::between(reading(50, 0), reading(80, 200), DecreasePolicy::Restart);
    let merged = a.zip(b).and_then(|(a, b)| a.merge(b));
    assert_eq!(
        merged.map(|d| (d.delta(), d.elapsed_ns(), d.samples(), d.integrity())),
        Some((60, 200, 4, DeltaIntegrity::Monotonic))
    );
}

#[test]
fn merge_rejects_kind_mismatch() {
    let a = CounterDelta::between(
        CounterReading::new(CounterKind::SwapIn, 1, 0),
        CounterReading::new(CounterKind::SwapIn, 2, 1),
        DecreasePolicy::Restart,
    );
    let b = CounterDelta::between(
        CounterReading::new(CounterKind::SwapOut, 1, 0),
        CounterReading::new(CounterKind::SwapOut, 2, 1),
        DecreasePolicy::Restart,
    );
    assert_eq!(a.zip(b).and_then(|(a, b)| a.merge(b)), None);
}

#[test]
fn merge_joins_integrity_conservatively() {
    let monotonic = CounterDelta::between(reading(1, 0), reading(2, 10), DecreasePolicy::Restart);
    let restarted = CounterDelta::between(reading(9, 0), reading(2, 10), DecreasePolicy::Restart);
    let merged = monotonic.zip(restarted).and_then(|(a, b)| a.merge(b));
    assert_eq!(
        merged.map(CounterDelta::integrity),
        Some(DeltaIntegrity::Restarted)
    );
    assert_eq!(
        DeltaIntegrity::Wrapped.join(DeltaIntegrity::Monotonic),
        DeltaIntegrity::Wrapped
    );
    assert_eq!(
        DeltaIntegrity::Restarted.join(DeltaIntegrity::Wrapped),
        DeltaIntegrity::Restarted
    );
}

#[test]
fn snapshot_set_get_and_readings() {
    let mut snapshot = CounterSnapshot::new(42);
    assert_eq!(snapshot.at_ns(), 42);
    assert_eq!(snapshot.readings(), 0);
    assert_eq!(snapshot.set(K, 7), None);
    assert_eq!(snapshot.set(K, 9), Some(7));
    assert_eq!(snapshot.get(K), Some(9));
    assert_eq!(snapshot.get(CounterKind::SwapOut), None);
    assert_eq!(snapshot.readings(), 1);
}

#[test]
fn snapshot_deltas_pair_only_present_counters() {
    let mut earlier = CounterSnapshot::new(100);
    let mut later = CounterSnapshot::new(300);
    assert!(earlier.set(K, 10).is_none());
    assert!(later.set(K, 30).is_none());
    assert!(later.set(CounterKind::SwapIn, 5).is_none());
    let deltas: Vec<CounterDelta> = later
        .deltas_from(earlier, DecreasePolicy::Restart)
        .collect();
    assert_eq!(deltas.len(), 1);
    assert_eq!(
        deltas
            .first()
            .map(|d| (d.kind(), d.delta(), d.elapsed_ns())),
        Some((K, 20, 200))
    );
}

#[test]
fn snapshot_merge_sums_shards() {
    let mut a = CounterSnapshot::new(10);
    let mut b = CounterSnapshot::new(20);
    assert!(a.set(K, 3).is_none());
    assert!(a.set(CounterKind::SwapIn, 5).is_none());
    assert!(b.set(K, 4).is_none());
    assert!(b.set(CounterKind::MinorFaults, 7).is_none());
    let merged = a.merge(b);
    assert_eq!(
        merged.map(|m| (
            m.at_ns(),
            m.get(K),
            m.get(CounterKind::SwapIn),
            m.get(CounterKind::MinorFaults),
            m.readings()
        )),
        Some((20, Some(7), Some(5), Some(7), 3))
    );
}

#[test]
fn kind_table_is_dense_and_unique() {
    let mut names = Vec::new();
    for (position, kind) in CounterKind::ALL.into_iter().enumerate() {
        assert_eq!(kind.index(), position);
        assert!(!names.contains(&kind.name()));
        names.push(kind.name());
    }
    assert_eq!(names.len(), CounterKind::COUNT);
}
