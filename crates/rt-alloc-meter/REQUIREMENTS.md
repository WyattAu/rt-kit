# Requirements: rt-alloc-meter

## IO lane

Declared per the io-lanes contract. Lanes: `native-only`, `io_uring`,
`both` (IO behind a trait), `wasm` (pure logic, stdio, clock, fs).

| Crate | Lane | Reason |
|-------|------|--------|
| rt-alloc-meter | wasm | Pure arithmetic over `alloc-kit` snapshots: no threads, no syscalls, no kernel interfaces. The counting allocator it reads is plain atomics. Both wasm targets build (build-only); the property tests are native-gated. |

## Measurement tier (MS-1)

| Crate | Tier | Why | MS items N/A |
|-------|------|-----|--------------|
| rt-alloc-meter | T2 | Measurement infrastructure: produces the P-17..P-20 allocation quantities that runtime dashboards and estimators consume | MS-2 (no bench target: fixed-size arithmetic over snapshot pairs, there is no kernel to measure), MS-4 (no allocation in the library: fixed arrays and `Copy` values, so a budget is structurally zero), MS-5 (no iai target), MS-6 (no service or hot path), MS-7 (library, no distributed binary) |

All items not listed N/A apply at the T2 column of the measurement
standard. MS-3: the evidence class is `recorded` throughout. MS-8: the law
table below. MS-9: `src/oracle.rs` plus `tests/differential.rs`. MS-10: no
hand-transcribed numbers. MS-12: every rate carries its sample count and
work-unit count (L-4); L-18 and L-19 are N/A (no sampling rate claim, no
sampling-based estimator).

## Layer

`rt-alloc-meter` is L1: it depends on `alloc-kit` (L0, the counting allocator and
snapshot) and `rt-counters` (L0, the L-9 delta-integrity vocabulary). The
resident-set half of P-18 and the procfs counter sources are `rt-proc` (L2)
work, not dependencies of this crate.

## Law harness (ADR-0028 L-1..L-19)

| Law | Disposition | Evidence |
|-----|-------------|----------|
| L-1 zero denominator resilience | APPLIES: `AllocRate::rate_per_unit`, `allocs_per_unit`, `bytes_per_unit`, `Churn::allocs_per_unit`, `frees_per_unit`, `churn_per_unit`, `SizeClassCohort::promotion_rate`, and `infant_mortality_rate` return `None` on a zero-sized work unit; no division by zero | property: `l1_zero_units_has_no_rate`; semantics: `zero_work_unit_has_no_rate` |
| L-2 additivity / aggregatability | APPLIES: cohort histogram merge is commutative, associative, and the elementwise sum of the shards; live-set deltas are additive over a snapshot chain | property: `l2_cohort_merge_is_commutative`, `l2_cohort_merge_is_associative`, `l2_cohort_merge_is_elementwise_sum`, `l2_live_delta_is_additive`; differential: `cohort_merge_matches_the_naive_reference` |
| L-3 scale invariance | APPLIES: scaling the work-unit count scales every rate inversely; scaling the counter deltas scales the rate by the same factor | property: `l3_scaling_units_scales_rate`, `l3_scaling_counts_scales_rate` |
| L-4 distributional honesty | APPLIES (construction): every rate carries its snapshot sample count (2), every cohort read is backed by the work-unit count and the tracked population; counters are exact integers, so there is no disclosure threshold to tier | property: `l4_reads_carry_sample_counts`, `l4_cohort_counts_conserve` |
| L-5 causal isolation | N/A: no pluggable dependency or external input to toggle; pure arithmetic over arguments | - |
| L-6 graceful degradation fidelity | N/A: no dependency-loss path; `Option` only reports a zero denominator or an out-of-range cohort event | - |
| L-7 user impact coupling | N/A: no SLI is defined here | - |
| L-8 queue-vs-processing separation | N/A BY CONSTRUCTION: a snapshot pair bounds one window; no wait/service merge exists | - |
| L-9 counter delta integrity | APPLIES: every allocation-derived rate is a delta over the monotonic `total_allocs` counter; a decrease is documented as a restart (`alloc-kit::reset`) and disclosed in `DeltaIntegrity`; frees are the epoch identity over the same delta | property: `l9_alloc_delta_matches_the_documented_policy`, `l9_deltas_telescope`; differential: `frees_match_the_naive_reference`; semantics: `counter_restart_is_disclosed`, `churn_restart_reports_the_new_epoch` |
| L-10 observer effect bound | N/A: no instrumentation inside a measured path; the crate only computes over snapshots | - |
| L-11 Simpson guard | N/A: no aggregate-versus-segment reporting | - |
| L-12 survivorship and denominator reconciliation | N/A beyond L-4: the work-unit denominator and the tracked population are disclosed on every read | L-4 evidence |
| L-13 Goodhart resistance | N/A: no objective is optimized or gated | - |
| L-14 risk measure coherence | N/A: no risk measure is defined | - |
| L-15 arrival-regime disclosure | N/A: no SLI or arrival process | - |
| L-16 hysteresis and recovery | N/A: no state machine | - |
| L-17 Little's law consistency | N/A: no queue decomposition | - |
| L-18 sampling adequacy | N/A: no sampling rate is claimed; the counters are exact | - |
| L-19 estimator efficiency disclosure | N/A: no sampling-based estimator; rates are exact arithmetic over one snapshot pair | - |

## Property tier (`tests/laws.rs`)

Sampled over random snapshots and scripted cohort event sequences with
proptest: zero-unit rate definedness, cohort merge commutativity,
associativity, and elementwise-sum agreement, live-delta additivity,
work-unit and counter scaling, sample-count accounting, cohort count
conservation, the documented restart policy, and delta telescoping.

## Differential tier (MS-9, `tests/differential.rs`)

The real types are compared against the forever-oracle (`src/oracle.rs`,
`i128` widened arithmetic) over arbitrary snapshot pairs and cohort
histograms: rate math (including zero units), signed live deltas, derived
free counts, and elementwise histogram merge.

## Integration tier (`tests/tracking.rs`)

`alloc-kit`'s `Tracking` allocator is installed as the test binary's global
allocator and a scripted allocation sequence (allocate, free as an infant,
allocate, survive every age, free) drives `AllocRate`, `LiveSet`, `Churn`,
and `SizeClassCohort` from real counter snapshots. One test, because the
counters are process-wide.

## Model-checking tier (kani)

Not claimed. The L-9 arithmetic here is a two-branch checked subtraction
over snapshot fields, differentially tested against the oracle; the bounded
kani harnesses for the shared delta-integrity vocabulary live in
`rt-counters`.

## Lean tier

Not claimed. The statements are finite `usize`/`u64` arithmetic.
