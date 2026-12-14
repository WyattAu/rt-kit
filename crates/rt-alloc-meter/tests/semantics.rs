//! Concrete semantics: exact rate math, live-set deltas, churn accounting,
//! size-class classification, and a scripted cohort lifetime.

use alloc_kit::Snapshot;
use rt_alloc_meter::{
    AGE_COUNT, AllocRate, CLASS_COUNT, Churn, LiveSet, RatePerUnit, SizeClass, SizeClassCohort,
    WorkUnit,
};
use rt_counters::DeltaIntegrity;

fn snapshot(total_allocs: usize, live_allocs: usize, live_bytes: usize) -> Snapshot {
    Snapshot {
        total_allocs,
        live_allocs,
        live_bytes,
    }
}

#[test]
fn allocation_rate_is_exact() {
    let rate = AllocRate::between(
        snapshot(10, 4, 100),
        snapshot(20, 6, 160),
        WorkUnit::new("request", 5),
    );
    assert_eq!(rate.allocs(), 10);
    assert_eq!(rate.bytes(), 60);
    assert_eq!(rate.units(), 5);
    assert_eq!(rate.unit(), "request");
    assert_eq!(rate.samples(), 2);
    assert_eq!(rate.integrity(), DeltaIntegrity::Monotonic);
    let per_unit = rate.rate_per_unit();
    assert_eq!(per_unit.map(RatePerUnit::allocs), Some(2.0));
    assert_eq!(per_unit.map(RatePerUnit::bytes), Some(12.0));
}

#[test]
fn zero_work_unit_has_no_rate() {
    let rate = AllocRate::between(
        snapshot(0, 0, 0),
        snapshot(9, 9, 90),
        WorkUnit::new("op", 0),
    );
    assert_eq!(rate.allocs(), 9);
    assert_eq!(rate.rate_per_unit(), None);
    let churn = Churn::between(
        snapshot(0, 0, 0),
        snapshot(9, 9, 90),
        WorkUnit::new("op", 0),
    );
    assert_eq!(churn.allocs_per_unit(), None);
    assert_eq!(churn.frees_per_unit(), None);
    assert_eq!(churn.churn_per_unit(), None);
}

#[test]
fn counter_restart_is_disclosed() {
    let rate = AllocRate::between(
        snapshot(100, 4, 100),
        snapshot(5, 2, 40),
        WorkUnit::one("op"),
    );
    assert_eq!(rate.allocs(), 5);
    assert_eq!(rate.bytes(), 40);
    assert_eq!(rate.integrity(), DeltaIntegrity::Restarted);
}

#[test]
fn live_set_delta_is_signed() {
    let earlier = LiveSet::new(5, 500);
    let later = LiveSet::new(3, 300);
    let delta = later.delta_from(earlier);
    assert_eq!(delta.allocs(), -2);
    assert_eq!(delta.bytes(), -200);
}

#[test]
fn live_set_reads_a_snapshot() {
    let live = LiveSet::from(snapshot(50, 7, 700));
    assert_eq!(live.live_allocs(), 7);
    assert_eq!(live.live_bytes(), 700);
}

#[test]
fn churn_counts_allocs_and_frees() {
    let churn = Churn::between(
        snapshot(10, 4, 100),
        snapshot(15, 6, 160),
        WorkUnit::new("op", 5),
    );
    assert_eq!(churn.allocs(), 5);
    // allocs delta 5, live delta +2, so 3 frees.
    assert_eq!(churn.frees(), 3);
    assert_eq!(churn.allocs_per_unit(), Some(1.0));
    assert_eq!(churn.frees_per_unit(), Some(0.6));
    assert_eq!(churn.churn_per_unit(), Some(1.6));
    assert_eq!(churn.integrity(), DeltaIntegrity::Monotonic);
}

#[test]
fn churn_restart_reports_the_new_epoch() {
    let churn = Churn::between(
        snapshot(100, 4, 100),
        snapshot(5, 2, 40),
        WorkUnit::one("op"),
    );
    assert_eq!(churn.allocs(), 5);
    assert_eq!(churn.frees(), 3);
    assert_eq!(churn.integrity(), DeltaIntegrity::Restarted);
}

#[test]
fn size_class_classification() {
    assert_eq!(SizeClass::for_bytes(0).index(), 0);
    assert_eq!(SizeClass::for_bytes(1).index(), 0);
    assert_eq!(SizeClass::for_bytes(2).index(), 1);
    assert_eq!(SizeClass::for_bytes(3).index(), 1);
    assert_eq!(SizeClass::for_bytes(4).index(), 2);
    assert_eq!(SizeClass::for_bytes(8).index(), 3);
    assert_eq!(SizeClass::for_bytes(32).index(), 5);
    assert_eq!(SizeClass::for_bytes(65_535).index(), CLASS_COUNT - 1);
    assert_eq!(SizeClass::for_bytes(1 << 40).index(), CLASS_COUNT - 1);
}

#[test]
fn size_class_bounds() {
    let class = SizeClass::from_index(3);
    assert_eq!(class.map(SizeClass::lower_bytes), Some(8));
    assert_eq!(class.map(SizeClass::upper_bytes), Some(16));
    assert!(SizeClass::from_index(0).is_some());
    assert!(SizeClass::from_index(CLASS_COUNT).is_none());
}

#[test]
fn empty_cohort_reads_zero() {
    let cohort = SizeClassCohort::new();
    let class = SizeClass::for_bytes(16);
    assert_eq!(cohort.units(), 0);
    assert_eq!(cohort.tracked(), 0);
    assert_eq!(cohort.promotions(class), 0);
    assert_eq!(cohort.infant_mortality(class), 0);
    assert_eq!(cohort.promotion_rate(class), None);
    assert_eq!(cohort.infant_mortality_rate(class), None);
}

#[test]
fn cohort_records_infant_mortality() {
    let class = SizeClass::for_bytes(16);
    let mut cohort = SizeClassCohort::new();
    assert!(cohort.allocated(class));
    assert_eq!(cohort.tracked(), 1);
    assert!(cohort.freed(class, 0));
    assert_eq!(cohort.infant_mortality(class), 1);
    assert_eq!(cohort.deaths(class, 0), 1);
    assert_eq!(cohort.tracked(), 0);
}

#[test]
fn cohort_ages_survivors() {
    let class = SizeClass::for_bytes(16);
    let mut cohort = SizeClassCohort::new();
    assert!(cohort.allocated(class));
    assert_eq!(cohort.advance_unit(), 0);
    assert_eq!(cohort.advance_unit(), 0);
    assert_eq!(cohort.survivors(class, 0), 0);
    assert_eq!(cohort.survivors(class, 2), 1);
    assert_eq!(cohort.units(), 2);
}

#[test]
fn cohort_promotes_after_all_ages() {
    let class = SizeClass::for_bytes(16);
    let mut cohort = SizeClassCohort::new();
    assert!(cohort.allocated(class));
    let mut promoted = 0;
    for _ in 0..AGE_COUNT {
        promoted += cohort.advance_unit();
    }
    assert_eq!(promoted, 1);
    assert_eq!(cohort.promotions(class), 1);
    assert_eq!(cohort.tracked(), 0);
    assert_eq!(cohort.units(), AGE_COUNT as u64);
    assert_eq!(cohort.promotion_rate(class), Some(1.0 / AGE_COUNT as f64));
}

#[test]
fn cohort_rejects_untracked_free() {
    let class = SizeClass::for_bytes(16);
    let mut cohort = SizeClassCohort::new();
    assert!(!cohort.freed(class, 0));
    assert!(cohort.allocated(class));
    assert!(!cohort.freed(class, 1));
    assert!(cohort.freed(class, 0));
}

#[test]
fn cohort_merge_identity_and_sum() {
    let class = SizeClass::for_bytes(64);
    let mut a = SizeClassCohort::new();
    let mut b = SizeClassCohort::new();
    assert!(a.allocated(class));
    assert_eq!(a.advance_unit(), 0);
    assert!(b.allocated(class));
    assert_eq!(b.advance_unit(), 0);
    assert_eq!(b.advance_unit(), 0);

    let mut merged = a.clone();
    assert!(merged.merge(&b));
    assert_eq!(merged.units(), 3);
    assert_eq!(merged.survivors(class, 1), 1);
    assert_eq!(merged.survivors(class, 2), 1);

    let mut unchanged = merged.clone();
    assert!(unchanged.merge(&SizeClassCohort::new()));
    assert_eq!(unchanged, merged);
}

#[test]
fn cohort_scripted_lifetime_conserves() {
    let class = SizeClass::for_bytes(16);
    let mut cohort = SizeClassCohort::new();
    // Three objects: one dies as an infant, one dies at age 2, one is
    // promoted.
    assert!(cohort.allocated(class));
    assert!(cohort.allocated(class));
    assert!(cohort.allocated(class));
    assert!(cohort.freed(class, 0));
    assert_eq!(cohort.advance_unit(), 0);
    assert_eq!(cohort.advance_unit(), 0);
    assert!(cohort.freed(class, 2));
    for _ in 2..AGE_COUNT {
        cohort.advance_unit();
    }
    assert_eq!(cohort.infant_mortality(class), 1);
    assert_eq!(cohort.deaths(class, 2), 1);
    assert_eq!(cohort.promotions(class), 1);
    assert_eq!(cohort.tracked(), 0);
    let deaths = cohort.deaths(class, 0) + cohort.deaths(class, 2);
    assert_eq!(3, cohort.tracked() + deaths + cohort.promotions(class));
}
