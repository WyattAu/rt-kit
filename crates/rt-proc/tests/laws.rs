//! Law harness (MS-8): property tests for L-1, L-2, L-3, L-4, and L-9.

mod support;

use proptest::prelude::*;
use rt_counters::{CounterDelta, CounterKind, CounterReading, DecreasePolicy, DeltaIntegrity};
use rt_proc::{ContextSwitches, CpuTimes, PageFaults, ProcReadings, Pss, Rss, Swap};

/// L-2: snapshots from disjoint readers merge commutatively and
/// associatively, keeping every reading.
fn merge_is_a_union(
    vm_rss: u64,
    vm_hwm: u64,
    min_flt: u64,
    maj_flt: u64,
    voluntary: u64,
    nonvoluntary: u64,
) -> bool {
    let Ok(rss) = Rss::parse_status(&support::rss_status(vm_rss, vm_hwm)) else {
        return false;
    };
    let Ok(faults) = PageFaults::parse_stat(&support::stat_fields_text(min_flt, maj_flt, 0, 0))
    else {
        return false;
    };
    let Ok(switches) =
        ContextSwitches::parse_status(&support::switches_status(voluntary, nonvoluntary))
    else {
        return false;
    };
    let a = rss.snapshot(10);
    let b = faults.snapshot(20);
    let c = switches.snapshot(30);
    let left = a.merge(b).and_then(|ab| ab.merge(c));
    let right = b.merge(c).and_then(|bc| a.merge(bc));
    let (Some(merged), Some(merged_right)) = (left, right) else {
        return false;
    };
    merged == merged_right
        && merged.get(CounterKind::ResidentSet) == Some(vm_rss)
        && merged.get(CounterKind::MinorFaults) == Some(min_flt)
        && merged.get(CounterKind::MajorFaults) == Some(maj_flt)
        && merged.get(CounterKind::ContextSwitches) == Some(voluntary.saturating_add(nonvoluntary))
        && merged.at_ns() == 30
}

/// L-9: parsed values are counter readings, and their delta is
/// `rt-counters`' delta (monotonic or restart), never reimplemented here.
fn delta_goes_through_rt_counters(prev: u64, curr: u64) -> bool {
    let (Ok(prev_rss), Ok(curr_rss)) = (
        Rss::parse_status(&support::rss_status(prev, 0)),
        Rss::parse_status(&support::rss_status(curr, 0)),
    ) else {
        return false;
    };
    let (Some(prev_value), Some(curr_value)) = (
        prev_rss.snapshot(1_000).get(CounterKind::ResidentSet),
        curr_rss.snapshot(2_000).get(CounterKind::ResidentSet),
    ) else {
        return false;
    };
    let Some(delta) = CounterDelta::between(
        CounterReading::new(CounterKind::ResidentSet, prev_value, 1_000),
        CounterReading::new(CounterKind::ResidentSet, curr_value, 2_000),
        DecreasePolicy::Restart,
    ) else {
        return false;
    };
    let expected = if curr_value >= prev_value {
        curr_value - prev_value
    } else {
        curr_value
    };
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
        let _ = Rss::parse_status(&text);
        let _ = Pss::parse_smaps_rollup(&text);
        let _ = PageFaults::parse_stat(&text);
        let _ = CpuTimes::parse_stat(&text);
        let _ = ContextSwitches::parse_status(&text);
        let _ = Swap::parse(&text, &text);
        prop_assert!(Rss::parse_status("").is_err());
        prop_assert!(Pss::parse_smaps_rollup("").is_err());
        prop_assert!(PageFaults::parse_stat("").is_err());
        prop_assert!(CpuTimes::parse_stat("").is_err());
        prop_assert!(ContextSwitches::parse_status("").is_err());
        prop_assert!(Swap::parse("", "").is_err());
    }

    /// L-1: a decimal value round-trips through the parser.
    #[test]
    fn l1_decimal_roundtrip(vm_rss in any::<u64>(), vm_hwm in any::<u64>()) {
        let text = support::rss_status(vm_rss, vm_hwm);
        prop_assert_eq!(Rss::parse_status(&text).map(Rss::vm_rss_kb), Ok(vm_rss));
        prop_assert_eq!(Rss::parse_status(&text).map(Rss::vm_hwm_kb), Ok(vm_hwm));
    }

    /// L-2: disjoint-reader snapshots merge as a commutative and
    /// associative union.
    #[test]
    fn l2_snapshot_merge_is_a_union(
        vm_rss in any::<u64>(),
        vm_hwm in any::<u64>(),
        min_flt in any::<u64>(),
        maj_flt in any::<u64>(),
        voluntary in any::<u64>(),
        nonvoluntary in any::<u64>(),
    ) {
        prop_assert!(merge_is_a_union(
            vm_rss,
            vm_hwm,
            min_flt,
            maj_flt,
            voluntary,
            nonvoluntary
        ));
    }

    /// L-3: scaling every numeric field scales the parsed value.
    #[test]
    fn l3_scaling_commutes_with_parsing(
        vm_rss in 0..u64::MAX / 1_000,
        vm_hwm in 0..u64::MAX / 1_000,
        scale in 1u64..=1_000,
    ) {
        let base = Rss::parse_status(&support::rss_status(vm_rss, vm_hwm));
        let scaled = Rss::parse_status(&support::rss_status(vm_rss * scale, vm_hwm * scale));
        prop_assert_eq!(base.map(Rss::vm_rss_kb), Ok(vm_rss));
        prop_assert_eq!(scaled.map(Rss::vm_rss_kb), Ok(vm_rss * scale));
        prop_assert_eq!(scaled.map(Rss::vm_hwm_kb), Ok(vm_hwm * scale));
    }

    /// L-4: a parsed status carries its source line count.
    #[test]
    fn l4_status_reads_carry_line_counts(text in support::status_text()) {
        if let Ok(rss) = Rss::parse_status(&text) {
            let expected = u32::try_from(text.lines().count()).unwrap_or(u32::MAX);
            prop_assert_eq!(rss.lines(), expected);
        }
    }

    /// L-4: a swap read carries the line count of both sources.
    #[test]
    fn l4_swap_reads_carry_line_counts(
        status in support::status_text(),
        vmstat in support::vmstat_text(),
    ) {
        if let Ok(swap) = Swap::parse(&status, &vmstat) {
            let status_lines = u32::try_from(status.lines().count()).unwrap_or(u32::MAX);
            let vmstat_lines = u32::try_from(vmstat.lines().count()).unwrap_or(u32::MAX);
            prop_assert_eq!(swap.lines(), status_lines.saturating_add(vmstat_lines));
        }
    }

    /// L-9: parsed counters delta through `rt-counters`.
    #[test]
    fn l9_deltas_go_through_rt_counters(prev in any::<u64>(), curr in any::<u64>()) {
        prop_assert!(delta_goes_through_rt_counters(prev, curr));
    }
}
