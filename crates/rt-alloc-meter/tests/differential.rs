//! Differential tier (MS-9): the real reader types against the
//! forever-oracle in `rt_alloc_meter::oracle`.

#![cfg(not(target_family = "wasm"))]

use alloc_kit::Snapshot;
use proptest::prelude::*;
use rt_alloc_meter::{
    AGE_COUNT, AllocRate, CLASS_COUNT, Churn, LiveSet, SizeClass, SizeClassCohort, WorkUnit, oracle,
};

fn snapshot_strategy() -> impl Strategy<Value = Snapshot> {
    (0usize..1_000_000, 0usize..1_000_000, 0usize..1_000_000).prop_map(
        |(total_allocs, live_allocs, live_bytes)| Snapshot {
            total_allocs,
            live_allocs,
            live_bytes,
        },
    )
}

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

proptest! {
    // Rate math against the naive reference, including zero units.
    #[test]
    fn rate_matches_the_naive_reference(
        prev in snapshot_strategy(),
        curr in snapshot_strategy(),
        units in 0u64..1_000_000,
    ) {
        let rate = AllocRate::between(prev, curr, WorkUnit::new("unit", units));
        prop_assert_eq!(
            rate.allocs_per_unit(),
            oracle::rate_per_unit(rate.allocs(), units)
        );
        prop_assert_eq!(
            rate.bytes_per_unit(),
            oracle::signed_rate_per_unit(rate.bytes(), units)
        );
    }

    // Live-set deltas against the widened naive difference.
    #[test]
    fn live_delta_matches_the_naive_reference(
        later_allocs in 0u64..1_000_000,
        later_bytes in 0u64..1_000_000,
        earlier_allocs in 0u64..1_000_000,
        earlier_bytes in 0u64..1_000_000,
    ) {
        let delta = LiveSet::new(later_allocs, later_bytes)
            .delta_from(LiveSet::new(earlier_allocs, earlier_bytes));
        prop_assert_eq!(delta.allocs(), oracle::live_delta(later_allocs, earlier_allocs));
        prop_assert_eq!(delta.bytes(), oracle::live_delta(later_bytes, earlier_bytes));
    }

    // Free counts against the naive epoch identity.
    #[test]
    fn frees_match_the_naive_reference(prev in snapshot_strategy(), curr in snapshot_strategy()) {
        let churn = Churn::between(prev, curr, WorkUnit::one("unit"));
        prop_assert_eq!(
            churn.frees(),
            oracle::frees(
                prev.total_allocs as u64,
                curr.total_allocs as u64,
                prev.live_allocs as u64,
                curr.live_allocs as u64,
            )
        );
    }

    // Cohort histogram merge against the naive checked cell sums.
    #[test]
    fn cohort_merge_matches_the_naive_reference(
        a in event_strategy(),
        b in event_strategy(),
    ) {
        let (ca, cb) = (cohort_from(&a), cohort_from(&b));
        let mut merged = ca.clone();
        prop_assert!(merged.merge(&cb));
        for index in 0..CLASS_COUNT {
            let Some(class) = SizeClass::from_index(index) else {
                continue;
            };
            for age in 0..AGE_COUNT {
                prop_assert_eq!(
                    Some(merged.survivors(class, age)),
                    oracle::merge_count(ca.survivors(class, age), cb.survivors(class, age))
                );
                prop_assert_eq!(
                    Some(merged.deaths(class, age)),
                    oracle::merge_count(ca.deaths(class, age), cb.deaths(class, age))
                );
            }
            prop_assert_eq!(
                Some(merged.promotions(class)),
                oracle::merge_count(ca.promotions(class), cb.promotions(class))
            );
        }
        prop_assert_eq!(Some(merged.units()), oracle::merge_count(ca.units(), cb.units()));
    }
}
