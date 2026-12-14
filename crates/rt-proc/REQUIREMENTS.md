# Requirements: rt-proc

## IO lane

Declared per the io-lanes contract. Lanes: `native-only`, `io_uring`,
`both` (IO behind a trait), `wasm` (pure logic, stdio, clock, fs).

| Crate | Lane | Reason |
|-------|------|--------|
| rt-proc | native-only | Reads `/proc`: files, threads, and the process and kernel interfaces behind them are native OS interfaces (io-lanes rule 1), so no wasm leg is added. The parsers are pure `&str` functions and hold no IO themselves. |

## Measurement tier (MS-1)

| Crate | Tier | Why | MS items N/A |
|-------|------|-----|--------------|
| rt-proc | T2 | Measurement infrastructure: produces the P-6/P-9/P-10/P-13 counter readings that runtime dashboards and estimators consume | MS-2 (no bench target: parsing fixed text; the kernel is the measured system, not this crate), MS-4 (the parsers allocate nothing: values are fixed-size `Copy`), MS-5 (no iai target), MS-6 (no service or hot path), MS-7 (library, no distributed binary) |

All items not listed N/A apply at the T2 column of the measurement
standard. MS-3: the evidence class is `recorded`. MS-8: the law table
below. MS-9: `src/oracle.rs` plus `tests/differential.rs`. MS-10: no
hand-transcribed numbers (the `/proc` smoke test asserts shape, never a
host value). MS-12: every read carries its source line count (L-4); L-18
and L-19 are N/A (no sampling rate claim, no sampling-based estimator).

## Layer

`rt-proc` is L2: it depends on `rt-counters` (L0) for the counter kinds,
readings, and snapshot vocabulary. It reads the OS directly; no other
kit is involved.

## Non-goals

`/proc/pressure` (PSI, P-8) and the cgroupfs throttling counters (P-7)
belong to `rt-perf` (a future crate). This crate reads the process files
(`status`, `stat`, `smaps_rollup`) and `/proc/vmstat` only.

## Law harness (ADR-0028 L-1..L-19)

| Law | Disposition | Evidence |
|-----|-------------|----------|
| L-1 zero denominator resilience | APPLIES as input resilience: malformed, empty, truncated, negative, and overflowing text returns a typed [`ParseError`], never a panic and never a silent value | property: `l1_arbitrary_text_never_panics`, `l1_decimal_roundtrip`; semantics: `missing_fields_are_typed`, `truncated_values_are_invalid`, `negative_values_are_typed`, `huge_values_overflow`, `stat_truncation_is_typed` |
| L-2 additivity / aggregatability | APPLIES: snapshots from disjoint procfs readers merge commutatively and associatively, keeping every reading | property: `l2_snapshot_merge_is_a_union` |
| L-3 scale invariance | APPLIES: scaling every numeric field scales the parsed value by the same factor | property: `l3_scaling_commutes_with_parsing` |
| L-4 distributional honesty | APPLIES (construction): every parsed value carries its source line count (`lines()`; `Swap` carries the sum of both sources); counters are exact integers, so there is no disclosure threshold to tier | property: `l4_status_reads_carry_line_counts`, `l4_swap_reads_carry_line_counts`; semantics: `rss_maps_status_fields`, `swap_joins_status_and_vmstat` |
| L-5 causal isolation | N/A: no pluggable dependency or external input to toggle; pure parsing of text the caller supplies | - |
| L-6 graceful degradation fidelity | N/A: no dependency-loss path; [`ProcError`] reports IO or parse failure and nothing degrades silently | - |
| L-7 user impact coupling | N/A: no SLI is defined here | - |
| L-8 queue-vs-processing separation | N/A BY CONSTRUCTION: one snapshot per source at one instant; no wait/service merge exists | - |
| L-9 counter delta integrity | APPLIES: parsed values are monotonic counter readings; every delta goes through `rt-counters` (`CounterDelta`, `DecreasePolicy`, `DeltaIntegrity`), never reimplemented here | property: `l9_deltas_go_through_rt_counters`; semantics: `deltas_compose_with_rt_counters`, `snapshots_carry_the_catalog_kinds` |
| L-10 observer effect bound | N/A: the reader observes; no instrumentation sits inside a measured path | - |
| L-11 Simpson guard | N/A: no aggregate-versus-segment reporting | - |
| L-12 survivorship and denominator reconciliation | N/A beyond L-4: source line counts are disclosed on every read | L-4 evidence |
| L-13 Goodhart resistance | N/A: no objective is optimized or gated | - |
| L-14 risk measure coherence | N/A: no risk measure is defined | - |
| L-15 arrival-regime disclosure | N/A: no SLI or arrival process | - |
| L-16 hysteresis and recovery | N/A: no state machine | - |
| L-17 Little's law consistency | N/A: no queue decomposition | - |
| L-18 sampling adequacy | N/A: no sampling rate is claimed; the counters are exact kernel integers | - |
| L-19 estimator efficiency disclosure | N/A: no sampling-based estimator; the values are read, not estimated | - |

## Property tier (`tests/laws.rs`)

Sampled over generated procfs-shaped text and arbitrary strings with
proptest: no-panic on arbitrary input and typed errors on empty input,
decimal round-trips, disjoint-snapshot merge commutativity and
associativity, scale invariance of parsing, source line-count accounting
for one and two sources, and delta composition through `rt-counters`
(monotonic and restart).

## Differential tier (MS-9, `tests/differential.rs`)

The real parsers are compared against the forever-oracle
(`src/oracle.rs`, naive whitespace-token and field-number parsing) over
generated procfs-shaped text: status (`Rss`, `ContextSwitches`),
`smaps_rollup` (`Pss` and the derived `Uss`), stat (`PageFaults`,
`CpuTimes`, including comms with spaces and parentheses), and vmstat
(`Swap`). The oracle agrees on proptest-shaped lines; arbitrary text is
covered by the L-1 no-panic property instead.

## Live tier (`tests/semantics.rs`)

Linux-gated (`cfg(target_os = "linux")`): the host's own
`/proc/self/status`, `/proc/self/stat`, `/proc/self/smaps_rollup`, and
`/proc/vmstat` are read through the thin wrappers and checked for shape
(positive sizes, HWM >= RSS, line counts, total = sum of parts). No host
value is asserted.

## Model-checking tier (kani)

Not claimed. The only arithmetic here is decimal accumulation and
saturating sums inside `str::parse` and the accessors; the L-9 delta
harnesses live in `rt-counters`.

## Lean tier

Not claimed. The statements are finite string and `u64` parsing.
