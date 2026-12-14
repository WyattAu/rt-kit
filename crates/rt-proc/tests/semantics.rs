//! Concrete semantics: exact field mapping, derived values, typed errors,
//! delta composition with `rt-counters`, and a Linux-gated smoke test over
//! the host's own `/proc`.

use rt_counters::{CounterDelta, CounterKind, CounterReading, CounterSnapshot, DecreasePolicy};
use rt_proc::{ContextSwitches, CpuTimes, PageFaults, ParseError, ProcReadings, Pss, Rss, Swap};

const STATUS: &str = "\
Name:\tbash
VmHWM:\t  2860 kB
VmRSS:\t  2860 kB
VmSwap:\t     4 kB
voluntary_ctxt_switches:\t12
nonvoluntary_ctxt_switches:\t3
";

const SMAPS: &str = "\
Rss:                2452 kB
Pss:                 191 kB
Shared_Clean:       2280 kB
Private_Clean:        60 kB
Private_Dirty:       112 kB
Swap:                  0 kB
";

const STAT: &str = "42 (evil) name) S 0 0 0 0 0 0 100 0 7 0 33 44 0 0 0";

const VMSTAT: &str = "pgfault 100\npswpin 10\npswpout 20\n";

#[test]
fn rss_maps_status_fields() {
    let rss = Rss::parse_status(STATUS);
    assert_eq!(rss.map(Rss::vm_rss_kb), Ok(2860));
    assert_eq!(rss.map(Rss::vm_hwm_kb), Ok(2860));
    assert_eq!(rss.map(Rss::lines), Ok(6));
}

#[test]
fn pss_reads_the_rollup_and_derives_uss() {
    let pss = Pss::parse_smaps_rollup(SMAPS);
    assert_eq!(pss.map(Pss::pss_kb), Ok(191));
    assert_eq!(pss.map(Pss::uss_kb), Ok(172));
    assert_eq!(pss.map(Pss::lines), Ok(6));
}

#[test]
fn page_faults_map_stat_fields() {
    let faults = PageFaults::parse_stat(STAT);
    assert_eq!(faults.map(PageFaults::minor), Ok(100));
    assert_eq!(faults.map(PageFaults::major), Ok(7));
}

#[test]
fn cpu_times_map_stat_fields() {
    let times = CpuTimes::parse_stat(STAT);
    assert_eq!(times.map(CpuTimes::user_ticks), Ok(33));
    assert_eq!(times.map(CpuTimes::system_ticks), Ok(44));
    assert_eq!(times.map(CpuTimes::total_ticks), Ok(77));
}

#[test]
fn context_switches_map_status_fields() {
    let switches = ContextSwitches::parse_status(STATUS);
    assert_eq!(switches.map(ContextSwitches::voluntary), Ok(12));
    assert_eq!(switches.map(ContextSwitches::nonvoluntary), Ok(3));
    assert_eq!(switches.map(ContextSwitches::total), Ok(15));
}

#[test]
fn swap_joins_status_and_vmstat() {
    let swap = Swap::parse(STATUS, VMSTAT);
    assert_eq!(swap.map(Swap::vm_swap_kb), Ok(4));
    assert_eq!(swap.map(Swap::in_pages), Ok(10));
    assert_eq!(swap.map(Swap::out_pages), Ok(20));
    assert_eq!(swap.map(Swap::lines), Ok(9));
}

#[test]
fn snapshots_carry_the_catalog_kinds() {
    let rss = Rss::parse_status(STATUS).ok().map(|rss| rss.snapshot(7));
    assert_eq!(
        rss.and_then(|snapshot| snapshot.get(CounterKind::ResidentSet)),
        Some(2860)
    );
    assert_eq!(rss.map(CounterSnapshot::at_ns), Some(7));

    let pss = Pss::parse_smaps_rollup(SMAPS)
        .ok()
        .map(|pss| pss.snapshot(8));
    assert_eq!(
        pss.and_then(|snapshot| snapshot.get(CounterKind::ProportionalSet)),
        Some(191)
    );

    let faults = PageFaults::parse_stat(STAT)
        .ok()
        .map(|faults| faults.snapshot(9));
    assert_eq!(
        faults.and_then(|snapshot| snapshot.get(CounterKind::MinorFaults)),
        Some(100)
    );
    assert_eq!(
        faults.and_then(|snapshot| snapshot.get(CounterKind::MajorFaults)),
        Some(7)
    );

    let switches = ContextSwitches::parse_status(STATUS)
        .ok()
        .map(|s| s.snapshot(10));
    assert_eq!(
        switches.and_then(|snapshot| snapshot.get(CounterKind::ContextSwitches)),
        Some(15)
    );

    let swap = Swap::parse(STATUS, VMSTAT)
        .ok()
        .map(|swap| swap.snapshot(11));
    assert_eq!(
        swap.and_then(|snapshot| snapshot.get(CounterKind::SwapIn)),
        Some(10)
    );
    assert_eq!(
        swap.and_then(|snapshot| snapshot.get(CounterKind::SwapOut)),
        Some(20)
    );
}

#[test]
fn unaccounted_is_rss_minus_pss() {
    let rss = Rss::parse_status(STATUS);
    let pss = Pss::parse_smaps_rollup(SMAPS);
    let unaccounted = rss
        .ok()
        .zip(pss.ok())
        .map(|(rss, pss)| rss.unaccounted(pss, 12));
    assert_eq!(
        unaccounted.map(|reading| reading.kind),
        Some(CounterKind::UnaccountedBytes)
    );
    assert_eq!(unaccounted.map(|reading| reading.value), Some(2669));
    assert_eq!(unaccounted.map(|reading| reading.at_ns), Some(12));
}

#[test]
fn deltas_compose_with_rt_counters() {
    let earlier = Rss::parse_status("VmRSS:\t1000 kB\nVmHWM:\t1000 kB\n");
    let later = Rss::parse_status("VmRSS:\t1042 kB\nVmHWM:\t1042 kB\n");
    let delta = earlier.ok().zip(later.ok()).and_then(|(earlier, later)| {
        let prev = earlier.snapshot(1_000).get(CounterKind::ResidentSet)?;
        let curr = later.snapshot(2_000).get(CounterKind::ResidentSet)?;
        CounterDelta::between(
            CounterReading::new(CounterKind::ResidentSet, prev, 1_000),
            CounterReading::new(CounterKind::ResidentSet, curr, 2_000),
            DecreasePolicy::Restart,
        )
    });
    assert_eq!(delta.map(CounterDelta::delta), Some(42));
}

#[test]
fn missing_fields_are_typed() {
    assert_eq!(
        Rss::parse_status("VmRSS:\t1 kB\n"),
        Err(ParseError::Missing("VmHWM"))
    );
    assert_eq!(
        Swap::parse(STATUS, "pswpin 1\n"),
        Err(ParseError::Missing("pswpout"))
    );
}

#[test]
fn truncated_values_are_invalid() {
    assert_eq!(
        Rss::parse_status("VmRSS:\t\nVmHWM:\t1 kB\n"),
        Err(ParseError::Invalid("VmRSS"))
    );
    assert_eq!(
        Pss::parse_smaps_rollup("Pss: kB\nPrivate_Clean: 1 kB\nPrivate_Dirty: 1 kB\n"),
        Err(ParseError::Invalid("Pss"))
    );
}

#[test]
fn negative_values_are_typed() {
    assert_eq!(
        Rss::parse_status("VmRSS:\t-5 kB\nVmHWM:\t10 kB\n"),
        Err(ParseError::Negative("VmRSS"))
    );
}

#[test]
fn huge_values_overflow() {
    assert_eq!(
        Rss::parse_status("VmRSS:\t99999999999999999999999 kB\nVmHWM:\t10 kB\n"),
        Err(ParseError::Overflow("VmRSS"))
    );
    assert_eq!(
        ContextSwitches::parse_status(
            "voluntary_ctxt_switches: 18446744073709551616\nnonvoluntary_ctxt_switches: 1\n"
        ),
        Err(ParseError::Overflow("voluntary_ctxt_switches"))
    );
}

#[test]
fn stat_truncation_is_typed() {
    assert_eq!(
        PageFaults::parse_stat("42 R 0 0"),
        Err(ParseError::Missing("comm"))
    );
    assert_eq!(
        PageFaults::parse_stat("42 (comm) S 0 0"),
        Err(ParseError::Missing("min_flt"))
    );
    assert_eq!(
        PageFaults::parse_stat("x (comm) S 0 0 0 0 0 0 7 0 8 0 0 0"),
        Err(ParseError::Invalid("pid"))
    );
    assert_eq!(
        CpuTimes::parse_stat("42 (comm) S 0 0 0 0 0 0 7 0 8 0"),
        Err(ParseError::Missing("utime"))
    );
}

#[test]
fn first_match_wins() {
    let rss = Rss::parse_status("VmRSS:\t10 kB\nVmRSS:\t20 kB\nVmHWM:\t5 kB\n");
    assert_eq!(rss.map(Rss::vm_rss_kb), Ok(10));
}

#[test]
fn lines_without_a_colon_are_ignored() {
    let rss = Rss::parse_status("garbage line\nVmRSS: 10 kB\nVmHWM: 5 kB\n");
    assert_eq!(rss.map(Rss::lines), Ok(3));
    assert_eq!(rss.map(Rss::vm_rss_kb), Ok(10));
}

#[test]
fn parse_error_exposes_its_field() {
    let error = ParseError::Overflow("VmRSS");
    assert_eq!(error.field(), "VmRSS");
    assert_eq!(error.to_string(), "overflow procfs field: VmRSS");
}

#[cfg(target_os = "linux")]
#[test]
fn reads_the_host_procfs() -> Result<(), rt_proc::ProcError> {
    let rss = Rss::read()?;
    assert!(rss.vm_rss_kb() > 0);
    assert!(rss.vm_hwm_kb() >= rss.vm_rss_kb());
    assert!(rss.lines() > 0);

    let pss = Pss::read()?;
    assert!(pss.pss_kb() > 0);
    assert!(pss.uss_kb() > 0);
    assert!(pss.lines() > 0);

    let faults = PageFaults::read()?;
    assert!(faults.lines() > 0);

    let times = CpuTimes::read()?;
    assert!(times.total_ticks() >= times.user_ticks());

    let switches = ContextSwitches::read()?;
    assert_eq!(
        switches.total(),
        switches.voluntary().saturating_add(switches.nonvoluntary())
    );

    let swap = Swap::read()?;
    assert!(swap.lines() > 0);

    Ok(())
}
