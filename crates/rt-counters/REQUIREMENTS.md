# Requirements: rt-kit

## IO lane

Declared per the io-lanes contract. Lanes: `native-only`, `io_uring`,
`both` (IO behind a trait), `wasm` (pure logic, stdio, clock, fs).

| Crate | Lane | Reason |
|-------|------|--------|
| rt-counters | wasm | Pure arithmetic over caller-supplied counter readings: no threads, no syscalls, no kernel interfaces. Both wasm targets build (build-only). Procfs and cgroupfs readers arrive in `rt-proc`, which is native-only. |

## Measurement tier (MS-1)

| Crate | Tier | Why | MS items N/A |
|-------|------|-----|--------------|
| rt-counters | T2 | Measurement infrastructure: produces the counter deltas and rates that `rt-proc`, `rt-perf`, and the observability estimators consume | MS-2 (no bench target: fixed-size arithmetic, there is no kernel to measure), MS-4 (no allocation at all: fixed arrays and `Copy` values, so a budget is structurally zero), MS-5 (no iai target), MS-6 (no service or hot path), MS-7 (library, no distributed binary) |

All items not listed N/A apply at the T2 column of the measurement
standard. MS-3: the evidence class is `recorded` throughout. MS-8: the law
table below. MS-9: `src/oracle.rs` plus `tests/differential.rs`. MS-10: no
hand-transcribed numbers. MS-12: every read carries its sample count
(L-4); L-18 and L-19 are N/A (no sampling rate claim, no sampling-based
estimator).

## Layer

`rt-counters` is L0: it depends on no kit. The OS counter sources are
`rt-proc` (L2) and `rt-perf` (L2) work, not dependencies of this crate.

## Law harness (ADR-0028 L-1..L-19)

| Law | Disposition | Evidence |
|-----|-------------|----------|
| L-1 zero denominator resilience | APPLIES: `rate_per_sec` and `rate_per_ns` return `None` on a zero-length window; no division by zero | property: `l1_zero_window_has_no_rate`; semantics: `zero_window_has_no_rate` |
| L-2 additivity / aggregatability | APPLIES: delta merge is commutative, associative, and additive; a merged snapshot's delta equals the merge of the shard deltas | property: `l2_delta_merge_is_additive`, `l2_snapshot_merge_is_monolithic` |
| L-3 scale invariance | APPLIES: scaling counter values scales the delta and the rate by the same factor | property: `l3_scaling_commutes_with_delta_and_rate` |
| L-4 distributional honesty | APPLIES (construction): every delta carries `samples`, every snapshot carries `readings`; counters are exact integers, so there is no disclosure threshold to tier | property: `l4_reads_carry_sample_counts`; semantics: `snapshot_set_get_and_readings` |
| L-5 causal isolation | N/A: no pluggable dependency or external input to toggle; pure arithmetic over arguments | - |
| L-6 graceful degradation fidelity | N/A: no dependency-loss path; `Option` only reports invalid input (kind mismatch, regressed timestamp) | - |
| L-7 user impact coupling | N/A: no SLI is defined here | - |
| L-8 queue-vs-processing separation | N/A BY CONSTRUCTION: counters carry one value and one timestamp; no wait/service merge exists | - |
| L-9 counter delta integrity | APPLIES: every delta is over a monotonic counter with documented wrap/restart behavior; the policy is explicit and the interpretation is recorded in `DeltaIntegrity` | property: `l9_delta_matches_the_oracle`, `l9_deltas_telescope`; kani: `monotonic_delta_is_the_difference`, `wrap_delta_is_the_explicit_span`, `restart_delta_is_the_new_value`; differential: `delta_and_rate_match_the_naive_reference` |
| L-10 observer effect bound | N/A: no instrumentation inside a measured path; the crate only computes over readings | - |
| L-11 Simpson guard | N/A: no aggregate-versus-segment reporting | - |
| L-12 survivorship and denominator reconciliation | N/A beyond L-4: sample counts are disclosed on every read | L-4 evidence |
| L-13 Goodhart resistance | N/A: no objective is optimized or gated | - |
| L-14 risk measure coherence | N/A: no risk measure is defined | - |
| L-15 arrival-regime disclosure | N/A: no SLI or arrival process | - |
| L-16 hysteresis and recovery | N/A: no state machine | - |
| L-17 Little's law consistency | N/A: no queue decomposition | - |
| L-18 sampling adequacy | N/A: no sampling rate is claimed; `ClockSamples` is a counter of recorded samples, and the Allan/PSD estimator that consumes it owns its sampling declaration | - |
| L-19 estimator efficiency disclosure | N/A: no sampling-based estimator; rates are exact arithmetic over two readings | - |

## Property tier (`tests/laws.rs`, `tests/semantics.rs`)

Sampled over random inputs with proptest: zero-window rate definedness,
delta merge commutativity/associativity/additivity, snapshot-merge versus
shard-delta agreement, unit scaling of delta and rate, sample-count
accounting, oracle agreement for both decrease policies, telescoping over
an ordered chain, plus deterministic cases for monotonic, equal, restart,
wrap, kind mismatch, timestamp regression, rate units, integrity join,
snapshot reads, and the kind table.

## Differential tier (MS-9, `tests/differential.rs`)

The real `CounterDelta` and `CounterSnapshot` are compared against the
forever-oracle (`src/oracle.rs`, `u128` span arithmetic and seconds-first
rate) over arbitrary `u64` pairs under both decrease policies, including
zero-length windows, and snapshot pairwise deltas are compared to direct
reading pairs.

## Model-checking tier (kani, `src/verify.rs`)

Three bounded harnesses over symbolic `u64` values for L-9: the monotonic
delta is the difference, the wrap delta is the explicit `2^64` span, and
the restart delta is the new value. Results recorded here after the run.

| Harness | Result |
|---------|--------|
| `monotonic_delta_is_the_difference` | verified (kani 0.67.0, 2026-12-14) |
| `wrap_delta_is_the_explicit_span` | verified (kani 0.67.0, 2026-12-14) |
| `restart_delta_is_the_new_value` | verified (kani 0.67.0, 2026-12-14) |

## Lean tier

Not claimed. The statements here are finite `u64` arithmetic; the kani
harnesses already quantify over the full `u64` domain.
