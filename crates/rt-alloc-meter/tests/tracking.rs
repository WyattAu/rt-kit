//! End-to-end: install `alloc-kit`'s `Tracking` allocator and feed the
//! cohort from a scripted allocation sequence.
//!
//! ONE test, deliberately: the allocator counters are process-wide, and the
//! libtest harness allocates when it spawns a sibling test's thread
//! (`alloc-kit`'s tracking test documents the same constraint). Snapshots are
//! taken around each step, so every assertion is on deltas, never on absolute
//! totals.

#![forbid(unsafe_code)]

use alloc_kit::{Snapshot, Tracking, snapshot};
use rt_alloc_meter::{AGE_COUNT, AllocRate, Churn, LiveSet, SizeClass, SizeClassCohort, WorkUnit};
use rt_counters::DeltaIntegrity;

#[global_allocator]
static TRACKING: Tracking = Tracking;

fn snap() -> Snapshot {
    snapshot()
}

#[test]
fn tracking_allocator_feeds_rate_churn_and_cohorts() {
    let class = SizeClass::for_bytes(32);
    let base = snap();

    // One object allocated and freed within its first work unit: infant
    // mortality.
    let mut cohort = SizeClassCohort::new();
    let short = Vec::<u64>::with_capacity(4);
    assert!(cohort.allocated(class));
    let mid = snap();
    drop(short);
    assert!(cohort.freed(class, 0));

    // One object that survives every tracked age: promotion.
    let long = Vec::<u64>::with_capacity(4);
    assert!(cohort.allocated(class));
    for _ in 0..AGE_COUNT {
        cohort.advance_unit();
    }
    drop(long);
    let after = snap();

    // Allocation rate over the first window: exactly the short Vec.
    let rate = AllocRate::between(base, mid, WorkUnit::one("vec"));
    assert_eq!(rate.allocs(), 1);
    assert_eq!(rate.bytes(), 32);
    assert_eq!(rate.integrity(), DeltaIntegrity::Monotonic);
    assert_eq!(rate.allocs_per_unit(), Some(1.0));
    assert_eq!(rate.bytes_per_unit(), Some(32.0));

    // Live set at mid: the short Vec was outstanding.
    let live = LiveSet::from(mid).delta_from(LiveSet::from(base));
    assert_eq!(live.allocs(), 1);
    assert_eq!(live.bytes(), 32);

    // Churn over the second window: one allocation (long), two frees
    // (short and long).
    let churn = Churn::between(mid, after, WorkUnit::one("vec"));
    assert_eq!(churn.allocs(), 1);
    assert_eq!(churn.frees(), 2);

    // Cohort counters: one infant death, one promotion, no survivors.
    assert_eq!(cohort.infant_mortality(class), 1);
    assert_eq!(cohort.promotions(class), 1);
    assert_eq!(cohort.tracked(), 0);
    assert_eq!(cohort.units(), AGE_COUNT as u64);
}
