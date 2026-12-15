# rt-kit

Runtime introspection plane for the WyattAu estate (ADR-0027, ADR-0028):
typed counter readers and the deterministic arithmetic over their
readings.

This repo is in the kit-freeze discipline: one crate, fully done, before the
next one is founded. The plane's planned crates are `rt-counters` (L0),
`rt-alloc-meter` (L1), `rt-proc` (L2), and `rt-perf` (L2); all four exist today.

## Crates

| Crate | Layer | Concern | Depends on |
|-------|-------|---------|------------|
| `rt-counters` | L0 | typed monotonic counter readings, deltas with wrap/restart integrity, rates, snapshot merge | nothing |
| `rt-alloc-meter` | L1 | allocation rate per work unit, live-set snapshots, churn, size-class cohorts | `alloc-kit`, `rt-counters` |
| `rt-proc` | L2 | typed procfs readers: RSS/PSS, page faults, context switches, swap, CPU times | `rt-counters` |
| `rt-perf` | L2 | pressure, cgroup throttling and softirq readers; perf counter values with IPC/MPKI/TMAM | `rt-counters` |

## rt-counters

`rt-counters` is the counter-reader vocabulary every later runtime crate
feeds. It parses nothing: OS readers (`/proc`, cgroupfs, `perf_event_open`)
are `rt-proc` and `rt-perf` work, native-only. This crate is pure
arithmetic over readings a caller supplies.

- `CounterKind`: one typed variant per catalog capability (P-6 context
  switches, P-7 cgroup throttling, P-8 pressure stalls, P-9 RSS/PSS,
  P-10 major/minor faults, P-11 reclaim, P-12 slab/unaccounted, P-13 swap
  in/out, P-16 clock samples, P-27 STW pauses). `catalog()` returns the
  capability id.
- `CounterReading`: a kind, a monotonic `u64` value, and the read
  timestamp in nanoseconds.
- `CounterDelta`: the typed delta between two readings. A decrease is
  interpreted by a stated `DecreasePolicy` (`Restart` or `Wrap`) and
  recorded in `DeltaIntegrity` (`monotonic`, `wrapped`, `restarted`):
  two samples cannot distinguish a wrap from a restart, so the policy is
  explicit and the result is disclosed (L-9).
- `rate_per_sec` / `rate_per_ns`: rates from the (delta, ns) pair,
  `None` on a zero-length window, never a division by zero (L-1).
- `CounterSnapshot`: fixed-size, allocation-free snapshot of all counters
  at one instant, with `deltas_from` (pairwise deltas) and `merge` (shard
  sums, L-2).
- `CounterDelta::merge`: shard delta merge, additive in delta and sample
  count with a conservative integrity join (L-2).
- Every read carries its sample count (L-4): `samples()` on a delta,
  `readings()` on a snapshot.
- `oracle`: the forever-reference naive implementation used by the
  differential tests (MS-9).

Evidence class: `recorded` (deterministic arithmetic over caller-supplied
readings). No wall-clock threshold is claimed or gated.

## rt-alloc-meter

`rt-alloc-meter` composes `alloc-kit`'s counting-allocator snapshots into the
allocation quantities the catalog names (P-17..P-20). It installs no
allocator hook: the integration test installs `alloc-kit`'s `Tracking`
allocator and drives the types from a scripted allocation sequence.

- `WorkUnit`: a named unit of work (name plus count); a zero count makes
  every rate `None`, never a division by zero (L-1).
- `AllocRate`: allocation and net live-bytes deltas per work unit from a
  snapshot pair (P-17). A `total_allocs` decrease is documented as a
  restart and disclosed in `DeltaIntegrity` (L-9); `rate_per_unit` returns
  `None` on a zero-sized work unit (L-1).
- `LiveSet` / `LiveSetDelta`: the outstanding allocation and byte gauges
  and their signed delta (P-18).
- `Churn`: allocations and derived frees per work unit (P-19). Frees are
  the epoch identity `allocs_delta - live_delta`, restarted with the
  counter epoch (L-9).
- `SizeClassCohort`: size-class x age survivor, death, and promotion
  counters (P-20). Objects age one bucket per `advance_unit`, deaths at
  age 0 are infant mortality, survivors leaving the last bucket are
  promoted. `merge` is elementwise checked addition, order-independent
  (L-2).
- `oracle`: the forever-reference naive implementation used by the
  differential tests (MS-9).

Evidence class: `recorded` (deterministic arithmetic over caller-supplied
snapshots). No wall-clock threshold is claimed or gated.

## rt-proc

`rt-proc` reads procfs text into typed values that convert to
`rt-counters` readings (P-6, P-9, P-10, P-13). Parsing is pure: every
reader has a `parse_*` function over `&str` and a thin `read*` wrapper.

- `Rss` / `Pss` (P-9): `VmRSS`/`VmHWM` from `status`; `Pss` and the
  derived `Uss` (`Private_Clean + Private_Dirty`) from `smaps_rollup`.
  `Rss::unaccounted` is the P-12 RSS-minus-PSS value as a
  `CounterReading`.
- `PageFaults` (P-10): `min_flt`/`maj_flt` from `stat`, parsed after the
  comm field (which may contain spaces and parentheses).
- `ContextSwitches` (P-6): voluntary/nonvoluntary from `status`.
- `Swap` (P-13): `VmSwap` occupancy from `status` plus `pswpin`/`pswpout`
  (the `vmstat` si/so columns) from `/proc/vmstat`.
- `CpuTimes` (from `stat`'s `utime`/`stime`): the catalog names no
  CPU-time capability, so it maps to no `CounterKind` and stays a typed
  tick pair.
- `ProcReadings`: the trait mapping a parsed value onto a
  `CounterSnapshot` at a timestamp; `ParseError`/`ProcError` are the
  typed failures (never a panic).
- `oracle`: the forever-reference naive parsers used by the differential
  tests (MS-9).

Non-goals: `/proc/pressure` (PSI) and cgroupfs counters are `rt-perf`'s
scope. IO lane: native-only (reads `/proc`); no wasm leg.

Evidence class: `recorded` (deterministic parsing of caller-supplied
text). The Linux-gated `/proc` smoke test asserts shape, never a host
value.

## rt-perf

`rt-perf` reads the kernel's performance interfaces into typed values
(P-1, P-2, P-3, P-5, P-7, P-8). Parsing is pure: every reader has a
`parse_*` function over `&str` and a thin `read*` wrapper.

- `Psi` / `PsiStall` (P-8): `/proc/pressure/{cpu,memory,io}`: `some` and
  (where the kernel reports it) `full` records with `avg10`/`avg60`/`avg300`
  in hundredths of a percent and cumulative `total` in microseconds.
- `CgroupThrottle` (P-7): cgroupfs `cpu.stat` `nr_periods`/`nr_throttled`/
  `throttled_usec`, with `throttled_ratio` (`None` at zero periods, L-1).
- `Softirqs` / `SoftirqRow` / `SoftirqName` (P-5): `/proc/softirqs`
  per-CPU vector counts, typed names with a verbatim `Other` fallback.
- `PerfCounters` (P-1, P-3): the typed instructions/cycles/cache
  references/cache misses/dTLB misses values with `ipc`, `mpki`,
  `llc_mpki`, `dtlb_mpki`, `cache_miss_rate` (all `None` at a zero
  denominator, L-1) and `since` (a reset is `None`, never a guessed wrap).
- `BranchCounters` (P-1): the typed `branch-instructions`/`branch-misses`
  values with `branch_miss_rate` and `mpki` (both `None` at a zero
  denominator, L-1) and `since`.
- `MemBandwidth` (P-3): the typed L1 accesses/misses, LLC misses, and
  DRAM read/write bytes with `dram_bytes`, `bandwidth_per_ns` (bytes per
  ns, numerically GB/s), `miss_hierarchy_rates` (the cascading L1 and LLC
  miss rates), and `since`; every ratio is `None` at its zero
  denominator (L-1).
- `TopdownSlots` / `TmamClass` (P-2): the four level-1 slots counters,
  their total, the dominant class (deterministic tie order), each
  class fraction, and `mispredict_share` (the branch-mispredict share of
  bad-speculation slots, from `BranchCounters`).
- `PerfReadings`: the trait mapping a parsed value onto a
  `CounterSnapshot` at a timestamp; `ParseError`/`PerfError` are the typed
  failures (never a panic).
- `oracle`: the forever-reference naive parsers and arithmetic used by the
  differential tests (MS-9).

`perf_event_open` is out of scope in this version: it is a raw syscall and
needs `unsafe`, which the workspace forbids. `PerfCounters`,
`BranchCounters`, `MemBandwidth`, and `TopdownSlots` are the typed values
a permitted provider fills.

Non-goals: P-4 (NUMA) and the P-16 estimator are catalog-track work not
built here. IO lane: native-only (reads `/proc` and cgroupfs); no wasm
leg.

Evidence class: `recorded` (deterministic parsing of caller-supplied
text and arithmetic over caller-supplied counter values). The Linux-gated
smoke test asserts shape, never a host value.

## Laws

The ADR-0028 harness applies as far as a law has a shape here:
L-1 (zero denominator), L-2 (merge additivity), L-3 (unit scaling),
L-4 (sample counts), and L-9 (counter delta integrity) are property
tested; `rt-counters` also has bounded L-9 kani harnesses. `rt-proc`
adds input resilience (L-1), snapshot union (L-2), parse scaling (L-3),
source line counts (L-4), and delta composition through `rt-counters`
(L-9). The per-law dispositions and the proof tiers are in
`crates/rt-counters/REQUIREMENTS.md`, `crates/rt-alloc-meter/REQUIREMENTS.md`,
`crates/rt-proc/REQUIREMENTS.md`, and `crates/rt-perf/REQUIREMENTS.md`.

## Build

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

### Wasm lane proof

`rt-counters` and `rt-alloc-meter` are wasm-lane crates (pure logic, no threads
or kernel interfaces). `rt-proc` and `rt-perf` are native-only and are not
part of this proof. The two wasm-lane crates build for both wasm targets;
this is build-only evidence (no wasm test runner):

```bash
rustup target add wasm32-unknown-unknown wasm32-wasip1   # once
CARGO_TARGET_DIR=$HOME/.cache/cargo-target-q1 cargo build -p rt-counters -p rt-alloc-meter --target wasm32-unknown-unknown
CARGO_TARGET_DIR=$HOME/.cache/cargo-target-q1 cargo build -p rt-counters -p rt-alloc-meter --target wasm32-wasip1
```

The target directory is private to this lane and never committed.

## Layout

```
crates/rt-counters/   the crate (src, tests, REQUIREMENTS.md)
crates/rt-alloc-meter/      the crate (src, tests, REQUIREMENTS.md)
crates/rt-proc/       the crate (src, tests, REQUIREMENTS.md)
crates/rt-perf/       the crate (src, tests, REQUIREMENTS.md)
```

## License

MIT OR Apache-2.0.
