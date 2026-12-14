//! Differential tier (MS-9): the production parsers against the
//! forever-oracle over generated procfs-shaped text.

mod support;

use proptest::prelude::*;
use rt_proc::oracle;
use rt_proc::{ContextSwitches, CpuTimes, PageFaults, Pss, Rss, Swap};

proptest! {
    #[test]
    fn rss_matches_the_oracle(text in support::status_text()) {
        let parsed = Rss::parse_status(&text)
            .ok()
            .map(|rss| (rss.vm_rss_kb(), rss.vm_hwm_kb()));
        prop_assert_eq!(parsed, oracle::rss(&text));
    }

    #[test]
    fn pss_matches_the_oracle(text in support::smaps_text()) {
        let parsed = Pss::parse_smaps_rollup(&text)
            .ok()
            .map(|pss| (pss.pss_kb(), pss.uss_kb()));
        prop_assert_eq!(parsed, oracle::pss(&text));
    }

    #[test]
    fn page_faults_match_the_oracle(text in support::stat_text()) {
        let parsed = PageFaults::parse_stat(&text)
            .ok()
            .map(|faults| (faults.minor(), faults.major()));
        prop_assert_eq!(parsed, oracle::page_faults(&text));
    }

    #[test]
    fn cpu_times_match_the_oracle(text in support::stat_text()) {
        let parsed = CpuTimes::parse_stat(&text)
            .ok()
            .map(|times| (times.user_ticks(), times.system_ticks()));
        prop_assert_eq!(parsed, oracle::cpu_times(&text));
    }

    #[test]
    fn context_switches_match_the_oracle(text in support::status_text()) {
        let parsed = ContextSwitches::parse_status(&text)
            .ok()
            .map(|switches| (switches.voluntary(), switches.nonvoluntary()));
        prop_assert_eq!(parsed, oracle::context_switches(&text));
    }

    #[test]
    fn swap_matches_the_oracle(
        status in support::status_text(),
        vmstat in support::vmstat_text(),
    ) {
        let parsed = Swap::parse(&status, &vmstat)
            .ok()
            .map(|swap| (swap.vm_swap_kb(), swap.in_pages(), swap.out_pages()));
        prop_assert_eq!(parsed, oracle::swap(&status, &vmstat));
    }
}
