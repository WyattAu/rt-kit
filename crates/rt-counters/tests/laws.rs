//! Law harness (MS-8): the L-1..L-19 sections claimed in
//! REQUIREMENTS.md, each as a property where one is provable now.

#![cfg(not(target_family = "wasm"))]

use proptest::prelude::*;
use rt_counters::{
    CounterDelta, CounterKind, CounterReading, CounterSnapshot, DecreasePolicy, oracle,
};

fn kind_strategy() -> impl Strategy<Value = CounterKind> {
    prop::sample::select(CounterKind::ALL.to_vec())
}

fn policy_strategy() -> impl Strategy<Value = DecreasePolicy> {
    prop_oneof![Just(DecreasePolicy::Restart), Just(DecreasePolicy::Wrap)]
}

fn close(a: f64, b: f64) -> bool {
    let scale = a.abs().max(b.abs()).max(1.0);
    (a - b).abs() <= 1e-9 * scale
}

proptest! {
    // L-1: a zero-length window never divides.
    #[test]
    fn l1_zero_window_has_no_rate(
        kind in kind_strategy(),
        value in any::<u64>(),
        next in any::<u64>(),
        at in any::<u64>(),
    ) {
        let delta = CounterDelta::between(
            CounterReading::new(kind, value, at),
            CounterReading::new(kind, next, at),
            DecreasePolicy::Restart,
        );
        prop_assert_eq!(delta.map(CounterDelta::rate_per_sec), Some(None));
        prop_assert_eq!(delta.map(CounterDelta::rate_per_ns), Some(None));
    }

    // L-2: delta merge is commutative, associative, and additive.
    #[test]
    fn l2_delta_merge_is_additive(
        kind in kind_strategy(),
        prev_a in 0u64..1_000_000,
        curr_a in 0u64..1_000_000,
        prev_b in 0u64..1_000_000,
        curr_b in 0u64..1_000_000,
        prev_c in 0u64..1_000_000,
        curr_c in 0u64..1_000_000,
        elapsed in 1u64..1_000_000,
    ) {
        let mk = |prev: u64, curr: u64| {
            CounterDelta::between(
                CounterReading::new(kind, prev, 0),
                CounterReading::new(kind, curr, elapsed),
                DecreasePolicy::Restart,
            )
        };
        let (a, b, c) = (mk(prev_a, curr_a), mk(prev_b, curr_b), mk(prev_c, curr_c));
        let ab = a.zip(b).and_then(|(a, b)| a.merge(b));
        let ba = b.zip(a).and_then(|(b, a)| b.merge(a));
        prop_assert_eq!(ab, ba);
        let left = ab.and_then(|ab| c.and_then(|c| ab.merge(c)));
        let right = b
            .zip(c)
            .and_then(|(b, c)| b.merge(c))
            .and_then(|bc| a.and_then(|a| a.merge(bc)));
        prop_assert_eq!(left, right);
        if let (Some(merged), Some(x), Some(y)) = (ab, a, b) {
            prop_assert_eq!(merged.delta(), x.delta() + y.delta());
            prop_assert_eq!(merged.samples(), x.samples() + y.samples());
            prop_assert_eq!(merged.elapsed_ns(), x.elapsed_ns().max(y.elapsed_ns()));
        }
    }

    // L-2: the merged snapshot's delta equals the merge of the shard
    // deltas (shard counters partition one whole).
    #[test]
    fn l2_snapshot_merge_is_monolithic(
        inc_a in prop::collection::vec(0u64..1_000, CounterKind::COUNT),
        inc_b in prop::collection::vec(0u64..1_000, CounterKind::COUNT),
    ) {
        let mut base = CounterSnapshot::new(100);
        let mut a = CounterSnapshot::new(200);
        let mut b = CounterSnapshot::new(300);
        for (position, kind) in CounterKind::ALL.into_iter().enumerate() {
            let base_value = 1_000 + u64::try_from(position).unwrap_or(0);
            let x = inc_a.get(position).copied().unwrap_or(0);
            let y = inc_b.get(position).copied().unwrap_or(0);
            prop_assert!(base.set(kind, base_value).is_none());
            prop_assert!(a.set(kind, base_value + x).is_none());
            prop_assert!(b.set(kind, base_value + y).is_none());
        }
        if let (Some(merged), Some(merged_base)) = (a.merge(b), base.merge(base)) {
            let monolithic: Vec<CounterDelta> =
                merged.deltas_from(merged_base, DecreasePolicy::Restart).collect();
            let shard_a: Vec<CounterDelta> =
                a.deltas_from(base, DecreasePolicy::Restart).collect();
            let shard_b: Vec<CounterDelta> =
                b.deltas_from(base, DecreasePolicy::Restart).collect();
            prop_assert_eq!(monolithic.len(), shard_a.len());
            prop_assert_eq!(monolithic.len(), shard_b.len());
            for ((whole, da), db) in monolithic.iter().zip(&shard_a).zip(&shard_b) {
                let summed = da.merge(*db);
                prop_assert_eq!(whole.kind(), da.kind());
                prop_assert_eq!(Some(whole.delta()), summed.map(CounterDelta::delta));
            }
        }
    }

    // L-3: scaling counter values scales the delta and the rate.
    #[test]
    fn l3_scaling_commutes_with_delta_and_rate(
        prev in 0u64..1_000_000,
        increment in 0u64..1_000_000,
        scale in 1u64..100,
        elapsed in 1u64..1_000_000,
    ) {
        let curr = prev + increment;
        let mk = |lo: u64, hi: u64| {
            CounterDelta::between(
                CounterReading::new(CounterKind::SlabBytes, lo, 0),
                CounterReading::new(CounterKind::SlabBytes, hi, elapsed),
                DecreasePolicy::Restart,
            )
        };
        if let (Some(base), Some(scaled)) = (mk(prev, curr), mk(prev * scale, curr * scale)) {
            prop_assert_eq!(scaled.delta(), base.delta() * scale);
            if let (Some(plain), Some(wide)) = (base.rate_per_sec(), scaled.rate_per_sec()) {
                prop_assert!(close(wide, plain * scale as f64));
            }
        }
    }

    // L-4: every read carries its sample count, and merge sums them.
    #[test]
    fn l4_reads_carry_sample_counts(
        kind in kind_strategy(),
        a in 0u64..(1u64 << 62),
        b in 0u64..(1u64 << 62),
        at in any::<u64>(),
        elapsed in 1u64..1_000_000,
    ) {
        let delta = CounterDelta::between(
            CounterReading::new(kind, a, at),
            CounterReading::new(kind, b, at.saturating_add(elapsed)),
            DecreasePolicy::Restart,
        );
        prop_assert_eq!(delta.map(CounterDelta::samples), Some(2));
        let merged = delta.zip(delta).and_then(|(x, y)| x.merge(y));
        prop_assert_eq!(merged.map(CounterDelta::samples), Some(4));
    }

    // L-9: the delta matches the naive oracle under every policy.
    #[test]
    fn l9_delta_matches_the_oracle(
        prev in any::<u64>(),
        curr in any::<u64>(),
        policy in policy_strategy(),
    ) {
        let delta = CounterDelta::between(
            CounterReading::new(CounterKind::StwPauses, prev, 0),
            CounterReading::new(CounterKind::StwPauses, curr, 1),
            policy,
        );
        prop_assert_eq!(
            delta.map(|d| (d.delta(), d.integrity())),
            Some(oracle::delta(prev, curr, policy))
        );
    }

    // L-9: deltas telescope over an ordered chain.
    #[test]
    fn l9_deltas_telescope(
        prev in 0u64..1_000_000,
        mid_inc in 0u64..1_000_000,
        curr_inc in 0u64..1_000_000,
    ) {
        let mid = prev + mid_inc;
        let curr = mid + curr_inc;
        let mk = |a: u64, b: u64| {
            CounterDelta::between(
                CounterReading::new(CounterKind::ReclaimScanned, a, 0),
                CounterReading::new(CounterKind::ReclaimScanned, b, 1),
                DecreasePolicy::Restart,
            )
        };
        if let (Some(first), Some(second), Some(whole)) = (mk(prev, mid), mk(mid, curr), mk(prev, curr)) {
            prop_assert_eq!(first.delta() + second.delta(), whole.delta());
        }
    }
}
