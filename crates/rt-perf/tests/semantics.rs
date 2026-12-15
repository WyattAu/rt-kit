//! Concrete semantics: exact field mapping, derived values, typed errors,
//! delta composition with `rt-counters`, and a Linux-gated smoke test over
//! the host's own kernel sources.

use rt_counters::{CounterDelta, CounterKind, CounterReading, DecreasePolicy, DeltaIntegrity};
use rt_perf::{
    BranchCounters, CgroupThrottle, MemBandwidth, ParseError, PerfCounters, PerfReadings,
    PressureResource, Psi, PsiStall, SoftirqName, Softirqs, TmamClass, TopdownSlots,
};

const PSI_CPU: &str = "some avg10=12.34 avg60=5.00 avg300=1.20 total=987654\n";

const PSI_MEMORY: &str = "\
some avg10=1.50 avg60=0.25 avg300=0.00 total=1234
full avg10=0.75 avg60=0.10 avg300=0.00 total=567
";

const CPU_STAT: &str = "\
usage_usec 1000
user_usec 600
system_usec 400
nr_periods 100
nr_throttled 5
throttled_usec 2500
";

const SOFTIRQS: &str = "\
                    CPU0       CPU1
          HI:          1          2
       TIMER:       1000       2000
      NET_RX:          5          6
";

/// Compare a floating metric within a tolerance (never exact equality).
fn close(actual: Option<f64>, expected: f64) -> bool {
    actual.is_some_and(|value| (value - expected).abs() < 1e-12)
}

#[test]
fn psi_cpu_maps_the_some_line() {
    let psi = Psi::parse(PSI_CPU);
    assert_eq!(psi.map(|psi| psi.some().avg10()), Ok(1234));
    assert_eq!(psi.map(|psi| psi.some().avg60()), Ok(500));
    assert_eq!(psi.map(|psi| psi.some().avg300()), Ok(120));
    assert_eq!(psi.map(|psi| psi.some().total_us()), Ok(987_654));
    assert_eq!(psi.map(Psi::full), Ok(None));
    assert_eq!(psi.map(Psi::lines), Ok(1));
}

#[test]
fn psi_memory_maps_some_and_full() {
    let psi = Psi::parse(PSI_MEMORY);
    assert_eq!(psi.map(|psi| psi.some().total_us()), Ok(1234));
    assert_eq!(
        psi.map(|psi| psi.full().map(PsiStall::total_us)),
        Ok(Some(567))
    );
    assert_eq!(psi.map(|psi| psi.full().map(PsiStall::avg10)), Ok(Some(75)));
    assert_eq!(psi.map(Psi::lines), Ok(2));
}

#[test]
fn psi_errors_are_typed() {
    assert_eq!(
        Psi::parse("full avg10=0.00 avg60=0.00 avg300=0.00 total=1\n"),
        Err(ParseError::Missing("some"))
    );
    assert_eq!(
        Psi::parse("some avg10=0.00 avg300=0.00 total=1\n"),
        Err(ParseError::Missing("avg60"))
    );
    assert_eq!(
        Psi::parse("some avg10=0.00 avg60=0.00 avg300=0.00 total=-1\n"),
        Err(ParseError::Negative("total"))
    );
    assert_eq!(
        Psi::parse("some avg10=0.00 avg60=0.00 avg300=0.00 total=18446744073709551616\n"),
        Err(ParseError::Overflow("total"))
    );
    assert_eq!(
        Psi::parse("some avg10=0.000 avg60=0.00 avg300=0.00 total=1\n"),
        Err(ParseError::Invalid("avg10"))
    );
    assert_eq!(
        Psi::parse("some avg10=42949672.96 avg60=0.00 avg300=0.00 total=1\n"),
        Err(ParseError::Overflow("avg10"))
    );
}

#[test]
fn cgroup_maps_cpu_stat() {
    let throttle = CgroupThrottle::parse_cpu_stat(CPU_STAT);
    assert_eq!(throttle.map(CgroupThrottle::nr_periods), Ok(100));
    assert_eq!(throttle.map(CgroupThrottle::nr_throttled), Ok(5));
    assert_eq!(throttle.map(CgroupThrottle::throttled_usec), Ok(2500));
    assert_eq!(throttle.map(CgroupThrottle::lines), Ok(6));
    assert!(close(
        throttle.ok().and_then(CgroupThrottle::throttled_ratio),
        0.05
    ));
}

#[test]
fn cgroup_errors_are_typed() {
    assert_eq!(
        CgroupThrottle::parse_cpu_stat("nr_periods 1\n"),
        Err(ParseError::Missing("nr_throttled"))
    );
    assert_eq!(
        CgroupThrottle::parse_cpu_stat("nr_periods -1\nnr_throttled 0\nthrottled_usec 0\n"),
        Err(ParseError::Negative("nr_periods"))
    );
    assert_eq!(
        CgroupThrottle::parse_cpu_stat("nr_periods 1\nnr_throttled x\nthrottled_usec 0\n"),
        Err(ParseError::Invalid("nr_throttled"))
    );
    assert_eq!(
        CgroupThrottle::parse_cpu_stat("nr_periods 0\nnr_throttled 0\nthrottled_usec 0\n")
            .ok()
            .and_then(CgroupThrottle::throttled_ratio),
        None
    );
}

#[test]
fn softirqs_map_header_and_rows() {
    let softirqs = Softirqs::parse(SOFTIRQS);
    assert_eq!(softirqs.as_ref().map(Softirqs::cpus), Ok(2));
    assert_eq!(softirqs.as_ref().map(Softirqs::lines), Ok(4));
    assert_eq!(
        softirqs.as_ref().map(|softirqs| softirqs.rows().len()),
        Ok(3)
    );
    let timer = softirqs
        .ok()
        .and_then(|softirqs| softirqs.row("TIMER").map(|row| (row.count(1), row.total())));
    assert_eq!(timer, Some((Some(2000), 3000)));
}

#[test]
fn softirq_names_are_typed() {
    assert_eq!(SoftirqName::from_name("TIMER"), SoftirqName::Timer);
    assert_eq!(SoftirqName::from_name("TIMER").as_str(), "TIMER");
    assert_eq!(SoftirqName::from_name("FUTURE").as_str(), "FUTURE");
    assert_eq!(
        SoftirqName::from_name("FUTURE"),
        SoftirqName::Other("FUTURE".to_string())
    );
}

#[test]
fn softirqs_errors_are_typed() {
    assert_eq!(
        Softirqs::parse("TIMER: 1 2\n"),
        Err(ParseError::Missing("header"))
    );
    assert_eq!(
        Softirqs::parse("CPU0 CPU1\nTIMER: 1\n"),
        Err(ParseError::Invalid("softirq"))
    );
    assert_eq!(
        Softirqs::parse("CPU0 nope\nTIMER: 1\n"),
        Err(ParseError::Invalid("header"))
    );
    assert_eq!(
        Softirqs::parse("CPU0\nTIMER: -1\n"),
        Err(ParseError::Negative("softirq"))
    );
}

#[test]
fn perf_metrics_are_the_derived_ratios() {
    let counters = PerfCounters::new(2_000, 1_000, 500, 50, 10);
    assert!(close(counters.ipc(), 2.0));
    assert!(close(counters.mpki(50), 25.0));
    assert!(close(counters.llc_mpki(), 25.0));
    assert!(close(counters.dtlb_mpki(), 5.0));
    assert!(close(counters.cache_miss_rate(), 0.1));

    let empty = PerfCounters::new(0, 0, 0, 0, 0);
    assert!(empty.ipc().is_none());
    assert!(empty.mpki(0).is_none());
    assert!(empty.cache_miss_rate().is_none());
}

#[test]
fn perf_deltas_refuse_a_reset() {
    let earlier = PerfCounters::new(100, 200, 300, 40, 5);
    let later = PerfCounters::new(150, 260, 350, 50, 9);
    assert_eq!(
        later.since(earlier),
        Some(PerfCounters::new(50, 60, 50, 10, 4))
    );
    assert_eq!(earlier.since(later), None);
}

#[test]
fn branch_metrics_are_the_derived_ratios() {
    let branches = BranchCounters::new(1_000, 50);
    assert!(close(branches.branch_miss_rate(), 0.05));
    assert!(close(branches.mpki(5_000), 10.0));

    let empty = BranchCounters::new(0, 0);
    assert!(empty.branch_miss_rate().is_none());
    assert!(empty.mpki(0).is_none());
}

#[test]
fn branch_deltas_refuse_a_reset() {
    let earlier = BranchCounters::new(100, 10);
    let later = BranchCounters::new(150, 15);
    assert_eq!(later.since(earlier), Some(BranchCounters::new(50, 5)));
    assert_eq!(earlier.since(later), None);
}

#[test]
fn memory_bandwidth_cascades_the_miss_hierarchy() {
    let memory = MemBandwidth::new(1_000, 100, 10, 4_000, 2_000);
    let (l1_rate, llc_rate) = memory.miss_hierarchy_rates();
    assert!(close(l1_rate, 0.1));
    assert!(close(llc_rate, 0.1));
    assert!(close(memory.bandwidth_per_ns(1_000), 6.0));
    assert_eq!(memory.dram_bytes(), 6_000);

    let empty = MemBandwidth::new(0, 0, 0, 0, 0);
    let (l1_rate, llc_rate) = empty.miss_hierarchy_rates();
    assert!(l1_rate.is_none());
    assert!(llc_rate.is_none());
    assert!(empty.bandwidth_per_ns(0).is_none());

    // A zero L1 miss count leaves the LLC-among-L1 ratio undefined even
    // when L1 accesses exist.
    let no_l1_misses = MemBandwidth::new(10, 0, 3, 0, 0);
    let (l1_rate, llc_rate) = no_l1_misses.miss_hierarchy_rates();
    assert!(close(l1_rate, 0.0));
    assert!(llc_rate.is_none());

    // The byte total stays exact above u64::MAX.
    let saturated = MemBandwidth::new(0, 0, 0, u64::MAX, u64::MAX);
    assert_eq!(saturated.dram_bytes(), u128::from(u64::MAX) * 2);
    assert!(saturated.bandwidth_per_ns(2).is_some());
}

#[test]
fn memory_deltas_refuse_a_reset() {
    let earlier = MemBandwidth::new(100, 10, 1, 40, 20);
    let later = MemBandwidth::new(150, 15, 2, 60, 30);
    assert_eq!(
        later.since(earlier),
        Some(MemBandwidth::new(50, 5, 1, 20, 10))
    );
    assert_eq!(earlier.since(later), None);
}

#[test]
fn tmam_truth_table() {
    let cases = [
        ((70, 10, 10, 10), TmamClass::Retiring, 0.7),
        ((10, 70, 10, 10), TmamClass::BadSpeculation, 0.7),
        ((10, 10, 70, 10), TmamClass::FrontendBound, 0.7),
        ((10, 10, 10, 70), TmamClass::BackendBound, 0.7),
        // A four-way tie resolves to the first class in ALL order.
        ((25, 25, 25, 25), TmamClass::Retiring, 0.25),
    ];
    for ((retiring, bad, frontend, backend), expected, fraction) in cases {
        let slots = TopdownSlots::new(retiring, bad, frontend, backend);
        assert_eq!(slots.classify(), Some(expected));
        assert!(close(slots.fraction(expected), fraction));
    }
    let empty = TopdownSlots::new(0, 0, 0, 0);
    assert_eq!(empty.classify(), None);
    assert_eq!(empty.fraction(TmamClass::Retiring), None);
}

#[test]
fn mispredict_share_attributes_bad_speculation() {
    let slots = TopdownSlots::new(10, 100, 10, 10);
    assert!(close(
        slots.mispredict_share(BranchCounters::new(1_000, 60)),
        0.6
    ));
    // A mispredict that costs more than one slot is not clamped.
    assert!(close(
        slots.mispredict_share(BranchCounters::new(1_000, 150)),
        1.5
    ));
    let no_bad_speculation = TopdownSlots::new(10, 0, 10, 10);
    assert!(
        no_bad_speculation
            .mispredict_share(BranchCounters::new(1_000, 60))
            .is_none()
    );
}

#[test]
fn snapshots_carry_the_catalog_kinds() {
    let psi = Psi::parse(PSI_MEMORY).ok().map(|psi| psi.snapshot(7));
    assert_eq!(
        psi.and_then(|snapshot| snapshot.get(CounterKind::PressureStall)),
        Some(1234)
    );

    let throttle = CgroupThrottle::parse_cpu_stat(CPU_STAT)
        .ok()
        .map(|throttle| throttle.snapshot(8));
    assert_eq!(
        throttle.and_then(|snapshot| snapshot.get(CounterKind::CpuThrottled)),
        Some(5)
    );
    assert_eq!(throttle.map(rt_counters::CounterSnapshot::at_ns), Some(8));
}

#[test]
fn deltas_compose_with_rt_counters() {
    let prev = Psi::parse("some avg10=0.00 avg60=0.00 avg300=0.00 total=1000\n")
        .ok()
        .map(|psi| psi.some().total_us());
    let curr = Psi::parse("some avg10=0.00 avg60=0.00 avg300=0.00 total=1500\n")
        .ok()
        .map(|psi| psi.some().total_us());
    let delta = prev.zip(curr).and_then(|(prev, curr)| {
        CounterDelta::between(
            CounterReading::new(CounterKind::PressureStall, prev, 1_000),
            CounterReading::new(CounterKind::PressureStall, curr, 2_000),
            DecreasePolicy::Restart,
        )
    });
    assert_eq!(delta.map(CounterDelta::delta), Some(500));
    assert_eq!(
        delta.map(CounterDelta::integrity).map(DeltaIntegrity::name),
        Some("monotonic")
    );

    let restarted = CounterDelta::between(
        CounterReading::new(CounterKind::PressureStall, 1500, 2_000),
        CounterReading::new(CounterKind::PressureStall, 200, 3_000),
        DecreasePolicy::Restart,
    );
    assert_eq!(restarted.map(CounterDelta::delta), Some(200));
    assert_eq!(
        restarted
            .map(CounterDelta::integrity)
            .map(DeltaIntegrity::name),
        Some("restarted")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn live_kernel_sources_parse_when_readable() {
    for resource in PressureResource::ALL {
        if let Ok(psi) = Psi::read(resource) {
            assert!(psi.lines() >= 1);
            // Averages are percentages: hundredths of a percent, at most 100%.
            assert!(psi.some().avg10() <= 10_000);
            assert!(psi.some().avg60() <= 10_000);
            assert!(psi.some().avg300() <= 10_000);
        }
    }
    if let Ok(throttle) = CgroupThrottle::read() {
        assert!(throttle.lines() >= 3);
        assert!(throttle.nr_throttled() <= throttle.nr_periods());
    }
    if let Ok(softirqs) = Softirqs::read() {
        assert!(softirqs.cpus() >= 1);
        for row in softirqs.rows() {
            assert_eq!(row.counts().len(), softirqs.cpus());
        }
    }
}
