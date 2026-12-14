//! Law harness (MS-8): property tests for L-1, L-2, L-3, L-4, and L-9.

mod support;

use proptest::prelude::*;
use rt_counters::{CounterDelta, CounterKind, CounterReading, DecreasePolicy, DeltaIntegrity};
use rt_perf::{
    CgroupThrottle, PerfCounters, PerfReadings, Psi, PsiStall, Softirqs, TmamClass, TopdownSlots,
};

/// L-2: snapshots from disjoint readers merge commutatively and
/// associatively, keeping every reading.
fn merge_is_a_union(some1: u64, some2: u64, periods: u64, throttled: u64, usec: u64) -> bool {
    let (Ok(first), Ok(throttle), Ok(second)) = (
        Psi::parse(&support::psi_values(0, 0, 0, some1, None)),
        CgroupThrottle::parse_cpu_stat(&support::cgroup_values(periods, throttled, usec)),
        Psi::parse(&support::psi_values(0, 0, 0, some2, None)),
    ) else {
        return false;
    };
    let a = first.snapshot(10);
    let b = throttle.snapshot(20);
    let c = second.snapshot(30);
    let left = a.merge(b).and_then(|ab| ab.merge(c));
    let right = b.merge(c).and_then(|bc| a.merge(bc));
    if left != right {
        return false;
    }
    left.is_none_or(|merged| {
        merged.at_ns() == 30
            && merged.get(CounterKind::CpuThrottled) == Some(throttled)
            && merged.get(CounterKind::PressureStall) == some1.checked_add(some2)
    })
}

/// L-9: a parsed counter deltas through `rt-counters` (monotonic or
/// restart), never reimplemented here.
fn delta_goes_through_rt_counters(prev: u64, curr: u64) -> bool {
    let (Ok(prev_psi), Ok(curr_psi)) = (
        Psi::parse(&support::psi_values(0, 0, 0, prev, None)),
        Psi::parse(&support::psi_values(0, 0, 0, curr, None)),
    ) else {
        return false;
    };
    let Some(prev_value) = prev_psi.snapshot(1_000).get(CounterKind::PressureStall) else {
        return false;
    };
    let Some(curr_value) = curr_psi.snapshot(2_000).get(CounterKind::PressureStall) else {
        return false;
    };
    let Some(delta) = CounterDelta::between(
        CounterReading::new(CounterKind::PressureStall, prev_value, 1_000),
        CounterReading::new(CounterKind::PressureStall, curr_value, 2_000),
        DecreasePolicy::Restart,
    ) else {
        return false;
    };
    let expected = curr_value.checked_sub(prev_value).unwrap_or(curr_value);
    let integrity = if curr_value >= prev_value {
        DeltaIntegrity::Monotonic
    } else {
        DeltaIntegrity::Restarted
    };
    delta.delta() == expected && delta.integrity() == integrity
}

proptest! {
    /// L-1: arbitrary text never panics; empty input is a typed error.
    #[test]
    fn l1_arbitrary_text_never_panics(text in any::<String>()) {
        let _ = Psi::parse(&text);
        let _ = CgroupThrottle::parse_cpu_stat(&text);
        let _ = Softirqs::parse(&text);
        prop_assert!(Psi::parse("").is_err());
        prop_assert!(CgroupThrottle::parse_cpu_stat("").is_err());
        prop_assert!(Softirqs::parse("").is_err());
    }

    /// L-1: zero denominators yield `None`, never a division by zero.
    #[test]
    fn l1_zero_denominators_have_no_value(
        instructions in any::<u64>(),
        cycles in any::<u64>(),
        misses in any::<u64>(),
    ) {
        let counters = PerfCounters::new(instructions, cycles, 0, misses, misses);
        prop_assert_eq!(counters.ipc().is_some(), cycles != 0);
        prop_assert_eq!(counters.mpki(misses).is_some(), instructions != 0);
        prop_assert_eq!(counters.cache_miss_rate(), None);
    }

    /// L-1: a zero slot total has no dominant class and no fraction.
    #[test]
    fn l1_tmam_zero_total_has_no_class(
        retiring in any::<u64>(),
        bad in any::<u64>(),
        frontend in any::<u64>(),
        backend in any::<u64>(),
    ) {
        let slots = TopdownSlots::new(retiring, bad, frontend, backend);
        let empty = slots.total() == 0;
        prop_assert_eq!(slots.classify().is_none(), empty);
        for class in TmamClass::ALL {
            prop_assert_eq!(slots.fraction(class).is_none(), empty);
        }
    }

    /// L-2: disjoint-reader snapshots merge as a commutative and
    /// associative union.
    #[test]
    fn l2_snapshot_merge_is_a_union(
        some1 in any::<u64>(),
        some2 in any::<u64>(),
        periods in any::<u64>(),
        throttled in any::<u64>(),
        usec in any::<u64>(),
    ) {
        prop_assert!(merge_is_a_union(some1, some2, periods, throttled, usec));
    }

    /// L-3: scaling every numeric field scales the parsed pressure value.
    #[test]
    fn l3_psi_scaling_commutes(
        avg10 in 0u32..=10_000,
        avg60 in 0u32..=10_000,
        avg300 in 0u32..=10_000,
        total in 0..u64::MAX / 1_000,
        full in 0..u64::MAX / 1_000,
        scale in 1u32..=1_000,
    ) {
        let base = Psi::parse(&support::psi_values(avg10, avg60, avg300, total, Some(full)));
        let scaled = Psi::parse(&support::psi_values(
            avg10 * scale,
            avg60 * scale,
            avg300 * scale,
            total * u64::from(scale),
            Some(full * u64::from(scale)),
        ));
        prop_assert_eq!(scaled.map(|psi| psi.some().avg10()), Ok(avg10 * scale));
        prop_assert_eq!(scaled.map(|psi| psi.some().total_us()), Ok(total * u64::from(scale)));
        prop_assert_eq!(
            scaled.map(|psi| psi.full().map(PsiStall::total_us)),
            Ok(Some(full * u64::from(scale)))
        );
        prop_assert_eq!(base.is_ok(), scaled.is_ok());
    }

    /// L-3: scaling every cgroup counter scales the parsed value.
    #[test]
    fn l3_cgroup_scaling_commutes(
        periods in 0..u64::MAX / 1_000,
        throttled in 0..u64::MAX / 1_000,
        usec in 0..u64::MAX / 1_000,
        scale in 1u64..=1_000,
    ) {
        let base = CgroupThrottle::parse_cpu_stat(&support::cgroup_values(periods, throttled, usec));
        let scaled = CgroupThrottle::parse_cpu_stat(&support::cgroup_values(
            periods * scale,
            throttled * scale,
            usec * scale,
        ));
        prop_assert_eq!(base.map(CgroupThrottle::nr_periods), Ok(periods));
        prop_assert_eq!(scaled.map(CgroupThrottle::nr_periods), Ok(periods * scale));
        prop_assert_eq!(scaled.map(CgroupThrottle::nr_throttled), Ok(throttled * scale));
        prop_assert_eq!(scaled.map(CgroupThrottle::throttled_usec), Ok(usec * scale));
    }

    /// L-3: scaling every softirq count scales each row.
    #[test]
    fn l3_softirqs_scaling_commutes(
        counts in prop::collection::vec(0..u64::MAX / 1_000, 1..=4),
        scale in 1u64..=1_000,
    ) {
        let scaled_counts: Vec<u64> = counts.iter().map(|count| count * scale).collect();
        let base = Softirqs::parse(&support::softirqs_values(counts.len(), &counts));
        let scaled = Softirqs::parse(&support::softirqs_values(counts.len(), &scaled_counts));
        prop_assert_eq!(base.map(|soft| soft.row("TIMER").map(|row| row.counts().to_vec())), Ok(Some(counts)));
        prop_assert_eq!(scaled.map(|soft| soft.row("TIMER").map(|row| row.counts().to_vec())), Ok(Some(scaled_counts)));
    }

    /// L-4: every read carries its source line count.
    #[test]
    fn l4_reads_carry_line_counts(
        psi in support::psi_text(),
        cgroup in support::cgroup_text(),
        softirqs in support::softirqs_text(),
    ) {
        if let Ok(parsed) = Psi::parse(&psi) {
            prop_assert_eq!(parsed.lines(), u32::try_from(psi.lines().count()).unwrap_or(u32::MAX));
        }
        if let Ok(parsed) = CgroupThrottle::parse_cpu_stat(&cgroup) {
            prop_assert_eq!(parsed.lines(), u32::try_from(cgroup.lines().count()).unwrap_or(u32::MAX));
        }
        if let Ok(parsed) = Softirqs::parse(&softirqs) {
            prop_assert_eq!(parsed.lines(), u32::try_from(softirqs.lines().count()).unwrap_or(u32::MAX));
        }
    }

    /// L-9: parsed counters delta through `rt-counters`.
    #[test]
    fn l9_deltas_go_through_rt_counters(prev in any::<u64>(), curr in any::<u64>()) {
        prop_assert!(delta_goes_through_rt_counters(prev, curr));
    }

    /// The TMAM fractions partition the observed slots.
    #[test]
    fn tmam_fractions_partition_the_slots(
        retiring in any::<u64>(),
        bad in any::<u64>(),
        frontend in any::<u64>(),
        backend in any::<u64>(),
    ) {
        let slots = TopdownSlots::new(retiring, bad, frontend, backend);
        if slots.total() == 0 {
            return Ok(());
        }
        let sum: f64 = TmamClass::ALL
            .iter()
            .filter_map(|class| slots.fraction(*class))
            .sum();
        prop_assert!((sum - 1.0).abs() < 1e-9, "fractions sum to {sum}");
    }
}
