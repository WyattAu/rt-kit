# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/); versions follow
[semver](https://semver.org).

## [0.1.0] - 2026-12-14

### Added

- Workspace founded (ADR-0027, ADR-0028): `rt-kit`, the runtime
  introspection plane.
- `rt-counters`: `CounterKind` (one typed variant per catalog capability
  P-6, P-7, P-8, P-9, P-10, P-11, P-12, P-13, P-16, P-27) with
  `catalog()` ids and dense indices.
- `CounterReading`: (kind, value, ns) observations.
- `CounterDelta`: typed monotonic deltas with documented wrap/restart
  behavior (`DecreasePolicy`, `DeltaIntegrity`), `rate_per_sec` and
  `rate_per_ns` with `None` at a zero denominator (L-1), sample counts
  (L-4), and shard merge (L-2).
- `CounterSnapshot`: fixed-size, allocation-free per-instant snapshot
  with `deltas_from` and shard `merge`.
- `oracle`: forever-reference naive delta and rate formulations for the
  differential suite (MS-9).
- Law harness (MS-8) property tests for L-1, L-2, L-3, L-4, L-9 in
  `crates/rt-counters/tests/laws.rs`; differential suite in
  `crates/rt-counters/tests/differential.rs`; bounded kani harnesses for
  L-9 in `src/verify.rs`.
- `rt-alloc-meter` (L1, depends on `alloc-kit` and `rt-counters`): `WorkUnit`
  (named unit of work), `AllocRate` (allocation and net live-bytes deltas
  per work unit, P-17, with `rate_per_unit` and zero-unit resilience L-1),
  `LiveSet`/`LiveSetDelta` (gauge pair and signed delta, P-18), `Churn`
  (allocations and derived frees per unit, P-19), and `SizeClassCohort`
  (size-class x age survivor/death/promotion counters for infant
  mortality and promotion, P-20, with elementwise histogram merge L-2).
- `rt-alloc-meter` law harness for L-1, L-2, L-3, L-4, L-9 plus a differential
  suite against its own oracle, and an integration test that installs
  `alloc-kit`'s `Tracking` allocator and drives every type from a
  scripted allocation sequence.
- `rt-proc` (L2, native-only, depends on `rt-counters`): typed procfs
  readers `Rss`/`Pss` (P-9, `status` + `smaps_rollup`, with Uss derived as
  `Private_Clean + Private_Dirty` and the P-12 unaccounted value),
  `PageFaults` (P-10, comm-safe `stat` parsing), `ContextSwitches` (P-6),
  `Swap` (P-13, `VmSwap` + `pswpin`/`pswpout`), and `CpuTimes`
  (`utime`/`stime`). Pure `parse_*` functions over `&str`, thin `read*`
  wrappers, typed `ParseError`/`ProcError` (no panics), and the
  `ProcReadings` trait mapping parsed values onto `CounterSnapshot`s.
- `rt-proc` law harness for L-1, L-2, L-3, L-4, L-9, a differential suite
  against its own oracle, and a Linux-gated smoke test over the host's
  own `/proc`.
- `rt-perf` (L2, native-only, depends on `rt-counters`): pressure stall
  readers `Psi`/`PsiStall` (P-8, `some`/`full` with fixed-point averages and
  cumulative totals), `CgroupThrottle` (P-7, `cpu.stat`), `Softirqs` with
  typed `SoftirqName` (P-5), `PerfCounters` with IPC/MPKI/miss rates (P-1,
  P-3), and `TopdownSlots`/`TmamClass` for the level-1 topdown classifier
  (P-2). `perf_event_open` is out of scope in this version: it needs
  `unsafe`, which the workspace forbids, so the crate ships the typed
  values and derived metrics a permitted provider fills.
- `rt-perf` law harness for L-1, L-2, L-3, L-4, L-9, a differential suite
  against its own oracle, and a Linux-gated smoke test over the host's
  pressure, cgroup, and softirq sources.
- `rt-perf` branch and memory counter families: `BranchCounters`
  (`branch-instructions`/`branch-misses` with `branch_miss_rate`, `mpki`,
  and reset-safe `since`) and `MemBandwidth` (L1 accesses/misses, LLC
  misses, DRAM read/write bytes with `dram_bytes`, `bandwidth_per_ns`,
  the cascading `miss_hierarchy_rates`, and `since`), both L-1 safe, plus
  `TopdownSlots::mispredict_share` for the branch-mispredict share of bad
  speculation.
- Wasm lane proof: the workspace builds for `wasm32-unknown-unknown` and
  `wasm32-wasip1` (build-only; no wasm test runner).
