//! Differential tier (MS-9): the production readers against the
//! forever-oracle over generated kernel-shaped text.

mod support;

use proptest::prelude::*;
use rt_perf::oracle;
use rt_perf::{
    BranchCounters, CgroupThrottle, MemBandwidth, PerfCounters, Psi, Softirqs, TmamClass,
    TopdownSlots,
};

proptest! {
    #[test]
    fn psi_matches_the_oracle(text in support::psi_text()) {
        let parsed = Psi::parse(&text).ok().map(|psi| {
            let some = psi.some();
            let some = (some.avg10(), some.avg60(), some.avg300(), some.total_us());
            let full = psi
                .full()
                .map(|full| (full.avg10(), full.avg60(), full.avg300(), full.total_us()));
            (some, full)
        });
        prop_assert_eq!(parsed, oracle::psi(&text));
    }

    #[test]
    fn cgroup_matches_the_oracle(text in support::cgroup_text()) {
        let parsed = CgroupThrottle::parse_cpu_stat(&text)
            .ok()
            .map(|throttle| (throttle.nr_periods(), throttle.nr_throttled(), throttle.throttled_usec()));
        prop_assert_eq!(parsed, oracle::cgroup(&text));
    }

    #[test]
    fn softirqs_match_the_oracle(text in support::softirqs_text()) {
        let parsed = Softirqs::parse(&text).ok().map(|softirqs| {
            let rows = softirqs
                .rows()
                .iter()
                .map(|row| (row.name().as_str().to_string(), row.counts().to_vec()))
                .collect::<Vec<_>>();
            (softirqs.cpus(), rows)
        });
        prop_assert_eq!(parsed, oracle::softirqs(&text));
    }

    #[test]
    fn tmam_classification_matches_the_oracle(
        retiring in any::<u64>(),
        bad in any::<u64>(),
        frontend in any::<u64>(),
        backend in any::<u64>(),
    ) {
        let parsed = TopdownSlots::new(retiring, bad, frontend, backend)
            .classify()
            .map(TmamClass::name);
        prop_assert_eq!(parsed, oracle::topdown(retiring, bad, frontend, backend));
    }

    #[test]
    fn ipc_and_mpki_match_the_oracle(
        instructions in any::<u64>(),
        cycles in any::<u64>(),
        misses in any::<u64>(),
    ) {
        let counters = PerfCounters::new(instructions, cycles, misses, misses, misses);
        prop_assert_eq!(counters.ipc(), oracle::ipc(instructions, cycles));
        prop_assert_eq!(counters.mpki(misses), oracle::mpki(misses, instructions));
    }

    #[test]
    fn branch_and_memory_metrics_match_the_oracle(
        branches in any::<u64>(),
        misses in any::<u64>(),
        accesses in any::<u64>(),
        llc in any::<u64>(),
        instructions in any::<u64>(),
        slots in any::<u64>(),
        elapsed in any::<u64>(),
        read in any::<u64>(),
        write in any::<u64>(),
    ) {
        let branch = BranchCounters::new(branches, misses);
        prop_assert_eq!(branch.branch_miss_rate(), oracle::ratio(misses, branches));
        prop_assert_eq!(branch.mpki(instructions), oracle::mpki(misses, instructions));

        let memory = MemBandwidth::new(accesses, misses, llc, read, write);
        prop_assert_eq!(
            memory.miss_hierarchy_rates(),
            oracle::miss_hierarchy(accesses, misses, llc)
        );
        prop_assert_eq!(
            memory.bandwidth_per_ns(elapsed),
            oracle::bandwidth_per_ns(read, write, elapsed)
        );

        let topdown = TopdownSlots::new(0, slots, 0, 0);
        prop_assert_eq!(
            topdown.mispredict_share(branch),
            oracle::mispredict_share(misses, slots)
        );
    }
}
