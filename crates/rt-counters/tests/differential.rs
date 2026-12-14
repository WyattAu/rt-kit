//! Differential tier (MS-9): the reader types against the forever-oracle
//! in `src/oracle.rs`.

#![cfg(not(target_family = "wasm"))]

use proptest::prelude::*;
use rt_counters::{
    CounterDelta, CounterKind, CounterReading, CounterSnapshot, DecreasePolicy, oracle,
};

fn close(a: f64, b: f64) -> bool {
    let scale = a.abs().max(b.abs()).max(1.0);
    (a - b).abs() <= 1e-9 * scale
}

proptest! {
    #[test]
    fn delta_and_rate_match_the_naive_reference(
        prev in any::<u64>(),
        curr in any::<u64>(),
        policy in prop_oneof![Just(DecreasePolicy::Restart), Just(DecreasePolicy::Wrap)],
        elapsed in 0u64..1_000_000_000,
    ) {
        let delta = CounterDelta::between(
            CounterReading::new(CounterKind::PressureStall, prev, 7),
            CounterReading::new(CounterKind::PressureStall, curr, 7 + elapsed),
            policy,
        );
        let (expected_delta, expected_integrity) = oracle::delta(prev, curr, policy);
        prop_assert_eq!(
            delta.map(|d| (d.delta(), d.integrity())),
            Some((expected_delta, expected_integrity))
        );
        if let Some(delta) = delta {
            let expected_rate = oracle::rate_per_sec(expected_delta, elapsed);
            prop_assert_eq!(delta.rate_per_sec().is_some(), expected_rate.is_some());
            if let (Some(actual), Some(expected)) = (delta.rate_per_sec(), expected_rate) {
                prop_assert!(close(actual, expected));
            }
        }
    }

    #[test]
    fn snapshot_deltas_match_pairwise_readings(
        values_a in prop::collection::vec(any::<u64>(), CounterKind::COUNT),
        values_b in prop::collection::vec(any::<u64>(), CounterKind::COUNT),
        elapsed in 1u64..1_000_000,
    ) {
        let mut earlier = CounterSnapshot::new(10);
        let mut later = CounterSnapshot::new(10 + elapsed);
        for (position, kind) in CounterKind::ALL.into_iter().enumerate() {
            if let (Some(a), Some(b)) = (values_a.get(position), values_b.get(position)) {
                prop_assert!(earlier.set(kind, *a).is_none());
                prop_assert!(later.set(kind, *b).is_none());
            }
        }
        let collected: Vec<CounterDelta> =
            later.deltas_from(earlier, DecreasePolicy::Wrap).collect();
        prop_assert_eq!(collected.len(), CounterKind::COUNT);
        for delta in collected {
            let expected = CounterDelta::between(
                CounterReading::new(delta.kind(), earlier.get(delta.kind()).unwrap_or(0), 10),
                CounterReading::new(delta.kind(), later.get(delta.kind()).unwrap_or(0), 10 + elapsed),
                DecreasePolicy::Wrap,
            );
            prop_assert_eq!(Some(delta), expected);
        }
    }
}
