# Requirements: rt-perf

## IO lane

Declared per the io-lanes contract. Lanes: `native-only`, `io_uring`,
`both` (IO behind a trait), `wasm` (pure logic, stdio, clock, fs).

| Crate | Lane | Reason |
|-------|------|--------|
| rt-perf | native-only | Reads `/proc/pressure`, cgroupfs, and `/proc/softirqs`, and would open perf events through `perf_event_open`: privileged kernel interfaces (io-lanes rule 1), so no wasm leg is added. The parsers are pure `&str` functions and hold no IO themselves. |

## Measurement tier (MS-1)

| Crate | Tier | Why | MS items N/A |
|-------|------|-----|--------------|
| rt-perf | T2 | Measurement infrastructure: produces the P-1..P-3, P-5, P-7, P-8 counter readings and derived metrics that runtime dashboards and estimators consume | MS-2 (no bench target: parsing fixed text and fixed-size arithmetic; the kernel is the measured system, not this crate), MS-5 (no iai target), MS-6 (no service or hot path), MS-7 (library, no distributed binary) |

All items not listed N/A apply at the T2 column of the measurement
standard. MS-3: the evidence class is `recorded`. MS-4: allocation is
bounded and disclosed: `Softirqs` allocates one `Vec` per row and per-CPU
count vector (bounded by the fixed softirq set times the CPU count);
`Psi`, `CgroupThrottle`, `PerfCounters`, `BranchCounters`, `MemBandwidth`,
and `TopdownSlots` allocate nothing. MS-8: the law table below. MS-9: `src/oracle.rs` plus
`tests/differential.rs`. MS-10: no hand-transcribed host numbers (the live
smoke test asserts shape, never a host value). MS-12: every read carries
its source line count (L-4); L-18 and L-19 are N/A (no sampling rate claim,
no sampling-based estimator).

## Layer

`rt-perf` is L2: it depends on `rt-counters` (L0) for the counter kinds,
readings, and snapshot vocabulary. It reads the OS directly; no other kit
is involved.

## perf_event_open: out of scope in this version

Opening a performance event is a raw syscall, and a syscall wrapper needs
`unsafe`. The workspace lint posture forbids unsafe code
(`unsafe_code = "forbid"`), so this crate ships the typed counter values a
permitted provider fills (`PerfCounters`, `BranchCounters`,
`MemBandwidth`, `TopdownSlots`) and every derived metric (IPC, MPKI,
branch miss rate and MPKI, cache/TLB miss rates, memory bandwidth and the
cascading miss-hierarchy rates, TMAM level-1 classification), but not the
`perf_event_open` reader itself. A future
crate or feature that can carry a justified `unsafe` block owns the
syscall; the value types here are designed to receive its output
unchanged.

## Non-goals

- `perf_event_open` itself (above).
- P-4 (NUMA remote access ratio): needs node hit/miss counters from
  `numastat` or perf node events; not built in this version.
- P-16 (effective clock frequency ratio, Allan deviation, Welch PSD): the
  `CounterKind::ClockSamples` input count exists in `rt-counters`; the
  estimator is not built in this version.
- Process and vm counters (P-6, P-9..P-13): those are `rt-proc`'s scope.

## Law harness (ADR-0028 L-1..L-19)

| Law | Disposition | Evidence |
|-----|-------------|----------|
| L-1 zero denominator resilience | APPLIES twice: malformed, empty, truncated, negative, and overflowing text returns a typed [`ParseError`], and every ratio (IPC, MPKI, branch miss rate, branch MPKI, bandwidth per ns, the L1/LLC cascade rates, mispredict share, TMAM fraction, throttled ratio) returns `None` at a zero denominator, never a division by zero | property: `l1_arbitrary_text_never_panics`, `l1_zero_denominators_have_no_value`, `l1_tmam_zero_total_has_no_class`; semantics: `psi_errors_are_typed`, `cgroup_errors_are_typed`, `softirqs_errors_are_typed`, `perf_metrics_are_the_derived_ratios`, `branch_metrics_are_the_derived_ratios`, `memory_bandwidth_cascades_the_miss_hierarchy`, `mispredict_share_attributes_bad_speculation` |
| L-2 additivity / aggregatability | APPLIES: snapshots from disjoint readers (pressure stall, CPU throttling) merge commutatively and associatively, keeping every reading | property: `l2_snapshot_merge_is_a_union`; semantics: `snapshots_carry_the_catalog_kinds` |
| L-3 scale invariance | APPLIES: scaling every numeric field scales the parsed value (pressure averages and totals, cgroup counters, per-CPU softirq counts), and uniformly scaling counter sets leaves every derived ratio invariant (branch rate, branch MPKI, cascade rates, bandwidth per ns) | property: `l3_psi_scaling_commutes`, `l3_cgroup_scaling_commutes`, `l3_softirqs_scaling_commutes`, `l3_branch_and_memory_scaling_commutes` |
| L-4 distributional honesty | APPLIES (construction): every parsed value carries its source line count (`lines()`); counter sets carry their counts verbatim through accessors, never a normalized value; counters are exact kernel integers, so there is no disclosure threshold to tier | property: `l4_reads_carry_line_counts`, `l4_counter_sets_carry_their_counts`; semantics: `psi_cpu_maps_the_some_line`, `cgroup_maps_cpu_stat`, `softirqs_map_header_and_rows` |
| L-5 causal isolation | N/A: no pluggable dependency or external input to toggle; pure parsing of text the caller supplies | - |
| L-6 graceful degradation fidelity | N/A: no dependency-loss path; [`PerfError`] reports IO or parse failure and nothing degrades silently | - |
| L-7 user impact coupling | N/A: no SLI is defined here | - |
| L-8 queue-vs-processing separation | N/A BY CONSTRUCTION: PSI reports stall shares, not a wait/service split; no merge of the two exists | - |
| L-9 counter delta integrity | APPLIES: parsed values are monotonic counter readings; every delta goes through `rt-counters` (`CounterDelta`, `DecreasePolicy`, `DeltaIntegrity`), never reimplemented here. `PerfCounters`, `BranchCounters`, and `MemBandwidth` have no `CounterKind`, so `since` returns `None` on any decrease instead of guessing wrap versus restart | property: `l9_deltas_go_through_rt_counters`; semantics: `deltas_compose_with_rt_counters`, `perf_deltas_refuse_a_reset`, `branch_deltas_refuse_a_reset`, `memory_deltas_refuse_a_reset` |
| L-10 observer effect bound | N/A: the readers observe; no instrumentation sits inside a measured path | - |
| L-11 Simpson guard | N/A: no aggregate-versus-segment reporting | - |
| L-12 survivorship and denominator reconciliation | N/A beyond L-4: source line counts are disclosed on every read | L-4 evidence |
| L-13 Goodhart resistance | N/A: no objective is optimized or gated; the TMAM classifier reports, it does not steer | - |
| L-14 risk measure coherence | N/A: no risk measure is defined | - |
| L-15 arrival-regime disclosure | N/A: no SLI or arrival process | - |
| L-16 hysteresis and recovery | N/A: no state machine | - |
| L-17 Little's law consistency | N/A: no queue decomposition | - |
| L-18 sampling adequacy | N/A: no sampling rate is claimed; the counters are exact kernel integers, and a sampling provider's regime is its own disclosure | - |
| L-19 estimator efficiency disclosure | N/A: IPC, MPKI, and TMAM fractions are exact ratios of counters, not sampling-based estimators | - |

## Property tier (`tests/laws.rs`)

Sampled over generated kernel-shaped text and arbitrary values with
proptest: no-panic on arbitrary input and typed errors on empty input,
zero-denominator definedness for every ratio, snapshot merge
commutativity and associativity, scale invariance of parsing and of the
derived counter ratios, source line-count accounting, counter sets that
carry their counts verbatim, delta composition through `rt-counters`, and
the TMAM fraction partition.

## Differential tier (MS-9, `tests/differential.rs`)

The real parsers are compared against the forever-oracle
(`src/oracle.rs`, naive token scanning and direct arithmetic) over
generated kernel-shaped text: pressure files, `cpu.stat`, `/proc/softirqs`,
the TMAM classifier, IPC/MPKI, and the branch and memory-bandwidth metrics
(miss rates, the cascading miss-hierarchy rates, bandwidth per ns, the
mispredict share). The oracle agrees on proptest-shaped
lines; arbitrary text is covered by the L-1 no-panic property instead.

## Live tier (`tests/semantics.rs`)

Linux-gated (`cfg(target_os = "linux")`): every `/proc/pressure/*`
resource, the current cgroup's `cpu.stat`, and `/proc/softirqs` are read
through the thin wrappers and checked for shape (line counts, percentage
bounds, row width equals the header CPU count). An absent or unreadable
source is tolerated: the test asserts only on sources that parse. No host
value is asserted.

## Model-checking tier (kani)

Not claimed. The arithmetic here is saturated sums and floating-point
ratios; the L-9 delta harnesses live in `rt-counters`.

## Lean tier

Not claimed. The statements are finite string parsing and `u64` arithmetic.
