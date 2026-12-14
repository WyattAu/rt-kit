//! Law harness (MS-8): the L-1, L-2, L-3, L-4, and L-9 sections claimed in
//! REQUIREMENTS.md, each as a property where one is provable now.

#![cfg(not(target_family = "wasm"))]

use alloc_kit::Snapshot;
use proptest::prelude::*;
use rt_alloc_meter::{
    AGE_COUNT, AllocRate, CLASS_COUNT, Churn, LiveSet, SizeClass, SizeClassCohort, WorkUnit,
};
use rt_counters::DeltaIntegrity;

fn snapshot_strategy() -> impl Strategy<Value = Snapshot> {
    (0usize..1_000_000, 0usize..1_000_000, 0usize..1_000_000).prop_map(
        |(total_allocs, live_allocs, live_bytes)| Snapshot {
            total_allocs,
            live_allocs,
            live_bytes,
        },
    )
}

fn work_strategy() -> impl Strategy<Value = WorkUnit> {
    (0u64..1_000_000).prop_map(|count| WorkUnit::new("unit", count))
}

fn live_strategy() -> impl Strategy<Value = LiveSet> {
    (0u64..1_000_000, 0u64..1_000_000).prop_map(|(allocs, bytes)| LiveSet::new(allocs, bytes))
}

/// A scripted cohort event: (class index, age, kind), kind 0 alloc, 1 free,
/// 2 advance.
fn event_strategy() -> impl Strategy<Value = Vec<(usize, usize, u8)>> {
    prop::collection::vec((0usize..CLASS_COUNT, 0usize..AGE_COUNT, 0u8..3), 0..24)
}

fn cohort_from(events: &[(usize, usize, u8)]) -> SizeClassCohort {
    let mut cohort = SizeClassCohort::new();
    for &(class, age, kind) in events {
        let Some(class) = SizeClass::from_index(class) else {
            continue;
        };
        match kind {
            0 => {
                cohort.allocated(class);
            }
            1 => {
                cohort.freed(class, age);
            }
            _ => {
                cohort.advance_unit();
            }
        }
    }
    cohort
}

fn close(a: f64, b: f64) -> bool {
    let scale = a.abs().max(b.abs()).max(1.0);
    (a - b).abs() <= 1e-9 * scale
}

proptest! {
    // L-1: a zero-sized work unit never divides, for every rate site.
    #[test]
    fn l1_zero_units_has_no_rate(prev in snapshot_strategy(), curr in snapshot_strategy()) {
        let zero = WorkUnit::new("unit", 0);
        let rate = AllocRate::between(prev, curr, zero);
        prop_assert_eq!(rate.rate_per_unit(), None);
        prop_assert_eq!(rate.allocs_per_unit(), None);
        prop_assert_eq!(rate.bytes_per_unit(), None);
        let churn = Churn::between(prev, curr, zero);
        prop_assert_eq!(churn.allocs_per_unit(), None);
        prop_assert_eq!(churn.frees_per_unit(), None);
        prop_assert_eq!(churn.churn_per_unit(), None);
        let cohort = SizeClassCohort::new();
        let class = SizeClass::for_bytes(8);
        prop_assert_eq!(cohort.promotion_rate(class), None);
        prop_assert_eq!(cohort.infant_mortality_rate(class), None);
    }

    // L-2: cohort merge is commutative.
    #[test]
    fn l2_cohort_merge_is_commutative(a in event_strategy(), b in event_strategy()) {
        let (ca, cb) = (cohort_from(&a), cohort_from(&b));
        let mut ab = ca.clone();
        let mut ba = cb.clone();
        prop_assert!(ab.merge(&cb));
        prop_assert!(ba.merge(&ca));
        prop_assert_eq!(ab, ba);
    }

    // L-2: cohort merge is associative (order-independent aggregation).
    #[test]
    fn l2_cohort_merge_is_associative(
        a in event_strategy(),
        b in event_strategy(),
        c in event_strategy(),
    ) {
        let (ca, cb, cc) = (cohort_from(&a), cohort_from(&b), cohort_from(&c));
        let mut ab = ca.clone();
        prop_assert!(ab.merge(&cb));
        let mut left = ab.clone();
        prop_assert!(left.merge(&cc));

        let mut bc = cb.clone();
        prop_assert!(bc.merge(&cc));
        let mut right = ca.clone();
        prop_assert!(right.merge(&bc));

        prop_assert_eq!(left, right);
    }

    // L-2: the merged histogram is the elementwise sum of the shards.
    #[test]
    fn l2_cohort_merge_is_elementwise_sum(a in event_strategy(), b in event_strategy()) {
        let (ca, cb) = (cohort_from(&a), cohort_from(&b));
        let mut merged = ca.clone();
        prop_assert!(merged.merge(&cb));
        for index in 0..CLASS_COUNT {
            let Some(class) = SizeClass::from_index(index) else {
                continue;
            };
            for age in 0..AGE_COUNT {
                prop_assert_eq!(
                    merged.survivors(class, age),
                    ca.survivors(class, age) + cb.survivors(class, age)
                );
                prop_assert_eq!(
                    merged.deaths(class, age),
                    ca.deaths(class, age) + cb.deaths(class, age)
                );
            }
            prop_assert_eq!(
                merged.promotions(class),
                ca.promotions(class) + cb.promotions(class)
            );
        }
        prop_assert_eq!(merged.units(), ca.units() + cb.units());
    }

    // L-2: gauge deltas are additive over a chain of snapshots.
    #[test]
    fn l2_live_delta_is_additive(
        a in live_strategy(),
        b in live_strategy(),
        c in live_strategy(),
    ) {
        prop_assert_eq!(
            c.delta_from(a).allocs(),
            b.delta_from(a).allocs() + c.delta_from(b).allocs()
        );
        prop_assert_eq!(
            c.delta_from(a).bytes(),
            b.delta_from(a).bytes() + c.delta_from(b).bytes()
        );
    }

    // L-3: scaling the work-unit count scales every rate inversely.
    #[test]
    fn l3_scaling_units_scales_rate(
        prev in snapshot_strategy(),
        curr in snapshot_strategy(),
        units in 1u64..1_000,
        scale in 2u64..10,
    ) {
        let base = AllocRate::between(prev, curr, WorkUnit::new("unit", units));
        let scaled = AllocRate::between(prev, curr, WorkUnit::new("unit", units * scale));
        if let (Some(base), Some(scaled)) = (base.rate_per_unit(), scaled.rate_per_unit()) {
            prop_assert!(close(scaled.allocs(), base.allocs() / scale as f64));
            prop_assert!(close(scaled.bytes(), base.bytes() / scale as f64));
        }
    }

    // L-3: scaling the counter deltas scales the rate by the same factor.
    #[test]
    fn l3_scaling_counts_scales_rate(
        prev in snapshot_strategy(),
        curr in snapshot_strategy(),
        units in 1u64..1_000,
        scale in 2usize..8,
    ) {
        let scaled_prev = Snapshot {
            total_allocs: prev.total_allocs * scale,
            live_allocs: prev.live_allocs * scale,
            live_bytes: prev.live_bytes * scale,
        };
        let scaled_curr = Snapshot {
            total_allocs: curr.total_allocs * scale,
            live_allocs: curr.live_allocs * scale,
            live_bytes: curr.live_bytes * scale,
        };
        let base = AllocRate::between(prev, curr, WorkUnit::new("unit", units));
        let scaled = AllocRate::between(scaled_prev, scaled_curr, WorkUnit::new("unit", units));
        if let (Some(base), Some(scaled)) = (base.rate_per_unit(), scaled.rate_per_unit()) {
            prop_assert!(close(scaled.allocs(), base.allocs() * scale as f64));
            prop_assert!(close(scaled.bytes(), base.bytes() * scale as f64));
        }
    }

    // L-4: every rate read carries its sample count.
    #[test]
    fn l4_reads_carry_sample_counts(
        prev in snapshot_strategy(),
        curr in snapshot_strategy(),
        work in work_strategy(),
    ) {
        prop_assert_eq!(AllocRate::between(prev, curr, work).samples(), 2);
        prop_assert_eq!(Churn::between(prev, curr, work).samples(), 2);
    }

    // L-4: cohort counts conserve allocated = tracked + deaths + promotions.
    #[test]
    fn l4_cohort_counts_conserve(events in event_strategy()) {
        let mut cohort = SizeClassCohort::new();
        let mut allocated = 0u64;
        let mut freed = 0u64;
        let mut advances = 0u64;
        for &(class, age, kind) in &events {
            let Some(class) = SizeClass::from_index(class) else {
                continue;
            };
            match kind {
                0 => {
                    if cohort.allocated(class) {
                        allocated += 1;
                    }
                }
                1 => {
                    if cohort.freed(class, age) {
                        freed += 1;
                    }
                }
                _ => {
                    cohort.advance_unit();
                    advances += 1;
                }
            }
        }
        let mut deaths = 0u64;
        let mut promotions = 0u64;
        for index in 0..CLASS_COUNT {
            let Some(class) = SizeClass::from_index(index) else {
                continue;
            };
            for age in 0..AGE_COUNT {
                deaths += cohort.deaths(class, age);
            }
            promotions += cohort.promotions(class);
        }
        prop_assert!(freed <= allocated);
        prop_assert_eq!(cohort.units(), advances);
        prop_assert_eq!(allocated, cohort.tracked() + deaths + promotions);
    }

    // L-9: the allocation delta is the monotonic difference or the restarted
    // epoch value, and the integrity says which.
    #[test]
    fn l9_alloc_delta_matches_the_documented_policy(
        prev in snapshot_strategy(),
        curr in snapshot_strategy(),
        work in work_strategy(),
    ) {
        let rate = AllocRate::between(prev, curr, work);
        if let Some(delta) = curr.total_allocs.checked_sub(prev.total_allocs) {
            prop_assert_eq!(rate.allocs(), delta as u64);
            prop_assert_eq!(rate.integrity(), DeltaIntegrity::Monotonic);
            prop_assert_eq!(
                rate.bytes(),
                i128::from(curr.live_bytes as u64) - i128::from(prev.live_bytes as u64)
            );
        } else {
            prop_assert_eq!(rate.allocs(), curr.total_allocs as u64);
            prop_assert_eq!(rate.integrity(), DeltaIntegrity::Restarted);
            prop_assert_eq!(rate.bytes(), curr.live_bytes as i128);
        }
    }

    // L-9: deltas telescope over an ordered chain of snapshots.
    #[test]
    fn l9_deltas_telescope(
        first in 0usize..1_000_000,
        second_inc in 0usize..1_000_000,
        third_inc in 0usize..1_000_000,
    ) {
        let second = first + second_inc;
        let third = second + third_inc;
        let mk = |lo: usize, hi: usize| {
            AllocRate::between(
                Snapshot { total_allocs: lo, live_allocs: 0, live_bytes: 0 },
                Snapshot { total_allocs: hi, live_allocs: 0, live_bytes: 0 },
                WorkUnit::one("unit"),
            )
        };
        let (a, b, whole) = (mk(first, second), mk(second, third), mk(first, third));
        prop_assert_eq!(a.allocs() + b.allocs(), whole.allocs());
    }
}
