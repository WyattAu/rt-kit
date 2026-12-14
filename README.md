# rt-kit

Runtime introspection plane for the WyattAu estate (ADR-0027, ADR-0028):
typed counter readers and the deterministic arithmetic over their
readings.

This repo is in the kit-freeze discipline: one crate, fully done, before the
next one is founded. The plane's planned crates are `rt-counters` (L0),
`rt-alloc` (L1), `rt-proc` (L2), and `rt-perf` (L2); only `rt-counters`
exists today.

## Crates

| Crate | Layer | Concern | Depends on |
|-------|-------|---------|------------|
| `rt-counters` | L0 | typed monotonic counter readings, deltas with wrap/restart integrity, rates, snapshot merge | nothing |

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

## Laws

The ADR-0028 harness applies as far as a law has a shape here:
L-1 (zero denominator), L-2 (merge additivity), L-3 (unit scaling),
L-4 (sample counts), and L-9 (counter delta integrity) are property
tested; L-9 also has bounded kani harnesses. The per-law dispositions and
the proof tiers are in `crates/rt-counters/REQUIREMENTS.md`.

## Build

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

### Wasm lane proof

`rt-counters` is a wasm-lane crate (pure logic, no threads or kernel
interfaces). The workspace builds for both wasm targets; this is
build-only evidence (no wasm test runner):

```bash
rustup target add wasm32-unknown-unknown wasm32-wasip1   # once
CARGO_TARGET_DIR=$HOME/.cache/cargo-target-q1 cargo build --workspace --target wasm32-unknown-unknown
CARGO_TARGET_DIR=$HOME/.cache/cargo-target-q1 cargo build --workspace --target wasm32-wasip1
```

The target directory is private to this lane and never committed.

## Layout

```
crates/rt-counters/   the crate (src, tests, REQUIREMENTS.md)
```

## License

MIT OR Apache-2.0.
