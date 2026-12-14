//! Runtime introspection: typed monotonic counter readings, deltas with
//! wrap/restart integrity, rates, and shard snapshot merge.
//!
//! `rt-counters` is the L0 crate of the runtime introspection plane
//! (ADR-0027, ADR-0028). It defines the counter-reader vocabulary that
//! `rt-proc` (L2, native-only) later feeds from procfs and cgroupfs: one
//! [`CounterKind`] per catalog capability (P-6, P-7, P-8, P-9, P-10,
//! P-11, P-12, P-13, P-16, P-27), a [`CounterReading`] of (value,
//! timestamp), a [`CounterDelta`] with documented wrap/restart behavior
//! (L-9), a [`CounterSnapshot`] of all counters at one instant, and
//! delta merge across shards (L-2).
//!
//! No `/proc` parsing lives here: this crate is pure arithmetic over
//! readings a caller supplies. The OS readers are `rt-proc`'s job.
//!
//! # Evidence class
//!
//! `recorded`: deterministic arithmetic over caller-supplied readings.
//! No wall-clock threshold is claimed or gated.
//!
//! # Laws
//!
//! The observability law harness (ADR-0028) applies where a law has a
//! shape here; `crates/rt-counters/REQUIREMENTS.md` records the per-law
//! disposition and proof tier. In short: L-1 (zero denominator), L-2
//! (delta and snapshot merge additivity), L-3 (unit scaling), L-4
//! (sample counts on every read), and L-9 (wrap/restart integrity) are
//! property-tested; L-9 also has bounded kani harnesses.
//!
//! # Example
//!
//! ```
//! use rt_counters::{CounterDelta, CounterKind, CounterReading, DecreasePolicy};
//!
//! let prev = CounterReading::new(CounterKind::ContextSwitches, 900, 1_000);
//! let curr = CounterReading::new(CounterKind::ContextSwitches, 100, 2_000);
//!
//! // A decrease is a restart (or a wrap) only by stated policy: two
//! // samples cannot distinguish them.
//! let delta = CounterDelta::between(prev, curr, DecreasePolicy::Restart);
//! assert_eq!(delta.map(CounterDelta::delta), Some(100));
//! assert_eq!(delta.map(CounterDelta::integrity).map(|i| i.name()), Some("restarted"));
//! // A zero-length window has no rate, never a division by zero.
//! let same = CounterReading::new(CounterKind::ContextSwitches, 110, 2_000);
//! let zero = CounterDelta::between(curr, same, DecreasePolicy::Restart);
//! assert_eq!(zero.map(|d| d.rate_per_sec()), Some(None));
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The forever-oracle: naive reference formulations, independent of the
/// reader types. Never optimized, never deleted (MS-9).
pub mod oracle;

/// Kani model-checking harnesses for the L-9 delta math.
#[cfg(kani)]
mod verify;

/// The runtime counter families this plane reads (catalog P-6..P-27).
///
/// One variant per counter a reader can expose. [`CounterKind::catalog`]
/// maps each variant to its capability id in
/// `docs/catalog/observability-quant-catalog.md`; the ids are the
/// contract, the variant names are local.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CounterKind {
    /// P-6: context switches (`ctxt` deltas).
    ContextSwitches,
    /// P-7: cgroup CPU throttling (`nr_throttled`).
    CpuThrottled,
    /// P-8: pressure stall information (some/full stall counters).
    PressureStall,
    /// P-9: resident set size.
    ResidentSet,
    /// P-9: proportional set size.
    ProportionalSet,
    /// P-10: minor page faults.
    MinorFaults,
    /// P-10: major page faults.
    MajorFaults,
    /// P-11: pages scanned by reclaim.
    ReclaimScanned,
    /// P-11: pages reclaimed.
    ReclaimReclaimed,
    /// P-12: slab bytes.
    SlabBytes,
    /// P-12: unaccounted memory (RSS minus summed PSS).
    UnaccountedBytes,
    /// P-13: pages swapped in.
    SwapIn,
    /// P-13: pages swapped out.
    SwapOut,
    /// P-16: recorded clock-frequency samples (the Allan/PSD estimator's
    /// input count).
    ClockSamples,
    /// P-27: stop-the-world pause events.
    StwPauses,
}

impl CounterKind {
    /// Number of counter kinds.
    pub const COUNT: usize = 15;

    /// Every kind, in declaration order (the order [`CounterKind::index`]
    /// indexes).
    pub const ALL: [Self; Self::COUNT] = [
        Self::ContextSwitches,
        Self::CpuThrottled,
        Self::PressureStall,
        Self::ResidentSet,
        Self::ProportionalSet,
        Self::MinorFaults,
        Self::MajorFaults,
        Self::ReclaimScanned,
        Self::ReclaimReclaimed,
        Self::SlabBytes,
        Self::UnaccountedBytes,
        Self::SwapIn,
        Self::SwapOut,
        Self::ClockSamples,
        Self::StwPauses,
    ];

    /// Stable lowercase name (ASCII, no spaces).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ContextSwitches => "context-switches",
            Self::CpuThrottled => "cpu-throttled",
            Self::PressureStall => "pressure-stall",
            Self::ResidentSet => "resident-set",
            Self::ProportionalSet => "proportional-set",
            Self::MinorFaults => "minor-faults",
            Self::MajorFaults => "major-faults",
            Self::ReclaimScanned => "reclaim-scanned",
            Self::ReclaimReclaimed => "reclaim-reclaimed",
            Self::SlabBytes => "slab-bytes",
            Self::UnaccountedBytes => "unaccounted-bytes",
            Self::SwapIn => "swap-in",
            Self::SwapOut => "swap-out",
            Self::ClockSamples => "clock-samples",
            Self::StwPauses => "stw-pauses",
        }
    }

    /// Catalog capability id this counter serves.
    #[must_use]
    pub const fn catalog(self) -> &'static str {
        match self {
            Self::ContextSwitches => "P-6",
            Self::CpuThrottled => "P-7",
            Self::PressureStall => "P-8",
            Self::ResidentSet | Self::ProportionalSet => "P-9",
            Self::MinorFaults | Self::MajorFaults => "P-10",
            Self::ReclaimScanned | Self::ReclaimReclaimed => "P-11",
            Self::SlabBytes | Self::UnaccountedBytes => "P-12",
            Self::SwapIn | Self::SwapOut => "P-13",
            Self::ClockSamples => "P-16",
            Self::StwPauses => "P-27",
        }
    }

    /// Dense index in `0..COUNT`, for fixed-array storage.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::ContextSwitches => 0,
            Self::CpuThrottled => 1,
            Self::PressureStall => 2,
            Self::ResidentSet => 3,
            Self::ProportionalSet => 4,
            Self::MinorFaults => 5,
            Self::MajorFaults => 6,
            Self::ReclaimScanned => 7,
            Self::ReclaimReclaimed => 8,
            Self::SlabBytes => 9,
            Self::UnaccountedBytes => 10,
            Self::SwapIn => 11,
            Self::SwapOut => 12,
            Self::ClockSamples => 13,
            Self::StwPauses => 14,
        }
    }
}

/// One counter observation: a kind, its monotonic value, and the
/// timestamp (ns) at which it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterReading {
    /// Which counter was read.
    pub kind: CounterKind,
    /// The raw counter value at `at_ns`.
    pub value: u64,
    /// Monotonic timestamp of the read, in nanoseconds.
    pub at_ns: u64,
}

impl CounterReading {
    /// Construct a reading.
    #[must_use]
    pub const fn new(kind: CounterKind, value: u64, at_ns: u64) -> Self {
        Self { kind, value, at_ns }
    }
}

/// How a decrease between consecutive readings is interpreted.
///
/// A `u64` counter can decrease for two reasons: it wrapped at `2^64`,
/// or it restarted (process restart, cgroup recreation, counter reset).
/// Two samples cannot distinguish them, so the caller states the policy
/// and the delta records the interpretation in [`DeltaIntegrity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecreasePolicy {
    /// Treat a decrease as a restart: the counter began again at the new
    /// value, so the delta is the new value itself.
    #[default]
    Restart,
    /// Treat a decrease as a `u64` wrap: the delta is the wrapping
    /// difference `2^64 - prev + curr`.
    Wrap,
}

/// What happened to the counter between the two readings of a delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DeltaIntegrity {
    /// `curr >= prev`: an ordinary monotonic delta.
    #[default]
    Monotonic,
    /// `curr < prev`, interpreted as a `u64` wrap under
    /// [`DecreasePolicy::Wrap`].
    Wrapped,
    /// `curr < prev`, interpreted as a restart under
    /// [`DecreasePolicy::Restart`].
    Restarted,
}

impl DeltaIntegrity {
    /// Stable lowercase name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Monotonic => "monotonic",
            Self::Wrapped => "wrapped",
            Self::Restarted => "restarted",
        }
    }

    /// Combine two integrities conservatively: the most disruptive wins
    /// (`Restarted` over `Wrapped` over `Monotonic`).
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Restarted, _) | (_, Self::Restarted) => Self::Restarted,
            (Self::Wrapped, _) | (_, Self::Wrapped) => Self::Wrapped,
            (Self::Monotonic, Self::Monotonic) => Self::Monotonic,
        }
    }
}

/// A typed counter delta over one observation window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterDelta {
    kind: CounterKind,
    delta: u64,
    elapsed_ns: u64,
    integrity: DeltaIntegrity,
    samples: u32,
}

impl CounterDelta {
    /// Delta between two readings of the same counter.
    ///
    /// Returns `None` when the kinds differ or `curr.at_ns <
    /// prev.at_ns` (the window is invalid). A zero-length window is
    /// valid: the delta is defined and its rate is `None` (L-1), never a
    /// division by zero. A decrease is interpreted by `policy` and
    /// recorded in [`CounterDelta::integrity`] (L-9).
    #[must_use]
    pub fn between(
        prev: CounterReading,
        curr: CounterReading,
        policy: DecreasePolicy,
    ) -> Option<Self> {
        if prev.kind != curr.kind {
            return None;
        }
        let elapsed_ns = curr.at_ns.checked_sub(prev.at_ns)?;
        let (delta, integrity) = match curr.value.checked_sub(prev.value) {
            Some(delta) => (delta, DeltaIntegrity::Monotonic),
            None => match policy {
                DecreasePolicy::Restart => (curr.value, DeltaIntegrity::Restarted),
                DecreasePolicy::Wrap => {
                    (curr.value.wrapping_sub(prev.value), DeltaIntegrity::Wrapped)
                }
            },
        };
        Some(Self {
            kind: curr.kind,
            delta,
            elapsed_ns,
            integrity,
            samples: 2,
        })
    }

    /// The counter kind.
    #[must_use]
    pub const fn kind(self) -> CounterKind {
        self.kind
    }

    /// The non-negative delta in counter units.
    #[must_use]
    pub const fn delta(self) -> u64 {
        self.delta
    }

    /// The observation window in nanoseconds.
    #[must_use]
    pub const fn elapsed_ns(self) -> u64 {
        self.elapsed_ns
    }

    /// How the delta treated a decrease (L-9).
    #[must_use]
    pub const fn integrity(self) -> DeltaIntegrity {
        self.integrity
    }

    /// Number of raw readings folded into this delta (L-4).
    #[must_use]
    pub const fn samples(self) -> u32 {
        self.samples
    }

    /// Rate in counter units per second, or `None` when the window is
    /// empty (L-1: zero denominator).
    #[must_use]
    pub fn rate_per_sec(self) -> Option<f64> {
        if self.elapsed_ns == 0 {
            return None;
        }
        Some(self.delta as f64 * 1e9 / self.elapsed_ns as f64)
    }

    /// Rate in counter units per nanosecond, or `None` when the window
    /// is empty (L-1: zero denominator).
    #[must_use]
    pub fn rate_per_ns(self) -> Option<f64> {
        if self.elapsed_ns == 0 {
            return None;
        }
        Some(self.delta as f64 / self.elapsed_ns as f64)
    }

    /// Merge two shard deltas of the same counter (L-2).
    ///
    /// Shard counters are partitions of one whole, so the merged delta
    /// and sample count are sums. The window is the union (`max`
    /// elapsed; shards in one merge are expected to share a window) and
    /// the integrity is the conservative join. Returns `None` on kind
    /// mismatch or arithmetic overflow.
    #[must_use]
    pub fn merge(self, other: Self) -> Option<Self> {
        if self.kind != other.kind {
            return None;
        }
        Some(Self {
            kind: self.kind,
            delta: self.delta.checked_add(other.delta)?,
            elapsed_ns: self.elapsed_ns.max(other.elapsed_ns),
            integrity: self.integrity.join(other.integrity),
            samples: self.samples.saturating_add(other.samples),
        })
    }
}

/// All counter values present at one instant.
///
/// Fixed size and `Copy`: one optional value per [`CounterKind`], plus
/// the snapshot timestamp. No allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterSnapshot {
    at_ns: u64,
    values: [Option<u64>; CounterKind::COUNT],
}

impl CounterSnapshot {
    /// An empty snapshot taken at `at_ns`.
    #[must_use]
    pub const fn new(at_ns: u64) -> Self {
        Self {
            at_ns,
            values: [None; CounterKind::COUNT],
        }
    }

    /// The snapshot timestamp in nanoseconds.
    #[must_use]
    pub const fn at_ns(self) -> u64 {
        self.at_ns
    }

    /// Record a value, returning the previous value for that kind.
    pub fn set(&mut self, kind: CounterKind, value: u64) -> Option<u64> {
        self.values.get_mut(kind.index())?.replace(value)
    }

    /// The value recorded for `kind`, if any.
    #[must_use]
    pub fn get(self, kind: CounterKind) -> Option<u64> {
        self.values.get(kind.index()).copied().flatten()
    }

    /// Number of counters present in this snapshot (L-4).
    #[must_use]
    pub fn readings(self) -> usize {
        self.values.iter().flatten().count()
    }

    /// Deltas for every counter present in both snapshots (L-9).
    ///
    /// Each delta uses the two snapshot timestamps as its window, so a
    /// snapshot pair read at one instant yields zero-length windows and
    /// rate-less deltas (L-1).
    pub fn deltas_from(
        self,
        earlier: Self,
        policy: DecreasePolicy,
    ) -> impl Iterator<Item = CounterDelta> {
        CounterKind::ALL.into_iter().filter_map(move |kind| {
            let prev = earlier.get(kind)?;
            let curr = self.get(kind)?;
            CounterDelta::between(
                CounterReading::new(kind, prev, earlier.at_ns),
                CounterReading::new(kind, curr, self.at_ns),
                policy,
            )
        })
    }

    /// Merge two shard snapshots (L-2).
    ///
    /// Per-kind values sum (a shard counter is a partition of the
    /// whole), and the timestamp is the later one. Returns `None` when a
    /// summed value overflows `u64`.
    #[must_use]
    pub fn merge(self, other: Self) -> Option<Self> {
        let mut merged = Self::new(self.at_ns.max(other.at_ns));
        for kind in CounterKind::ALL {
            let value = match (self.get(kind), other.get(kind)) {
                (Some(a), Some(b)) => Some(a.checked_add(b)?),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some(value) = value {
                if let Some(slot) = merged.values.get_mut(kind.index()) {
                    *slot = Some(value);
                }
            }
        }
        Some(merged)
    }
}
