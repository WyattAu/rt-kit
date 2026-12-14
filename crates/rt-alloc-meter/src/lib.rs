//! Runtime allocation introspection: allocation rate per work unit, live-set
//! snapshots, churn, and size-class cohort tracking, composed from
//! `alloc-kit` counters.
//!
//! `rt-alloc` is the L1 crate of the runtime introspection plane (ADR-0027,
//! ADR-0028). `alloc-kit` owns the counting allocator; this crate composes its
//! [`Snapshot`] readings into the allocation quantities the catalog names:
//!
//! - P-17 allocation rate per unit of work: [`WorkUnit`], [`AllocRate`].
//! - P-18 live set versus resident set: [`LiveSet`] (the resident-set half is
//!   `rt-proc` work, not this crate).
//! - P-19 allocation churn: [`Churn`].
//! - P-20 infant mortality and promotion: [`SizeClassCohort`].
//!
//! Fragmentation quantities (P-21..P-24) need allocator backend maps this
//! crate does not have; they are not claimed here.
//!
//! No allocator hook is installed by the library. `alloc-kit`'s `Tracking`
//! allocator is installed by the integration test binary, and cohort events
//! are recorded from a scripted allocation sequence over its counters. The
//! library itself is pure arithmetic over snapshots.
//!
//! # Evidence class
//!
//! `recorded`: deterministic arithmetic over caller-supplied snapshots. No
//! wall-clock threshold is claimed or gated.
//!
//! # Laws
//!
//! The observability law harness (ADR-0028) applies where a law has a shape
//! here: L-1 (zero denominator), L-2 (merge and delta additivity), L-3
//! (per-unit scaling), L-4 (counts on every read), and L-9 (counter delta
//! integrity) are property-tested. `crates/rt-alloc/REQUIREMENTS.md` records
//! the per-law disposition.
//!
//! # Example
//!
//! ```
//! use alloc_kit::Snapshot;
//! use rt_alloc_meter::{AllocRate, LiveSet, WorkUnit};
//!
//! let prev = Snapshot { total_allocs: 10, live_allocs: 4, live_bytes: 100 };
//! let curr = Snapshot { total_allocs: 20, live_allocs: 6, live_bytes: 160 };
//!
//! let rate = AllocRate::between(prev, curr, WorkUnit::new("request", 5));
//! assert_eq!(rate.allocs(), 10);
//! assert_eq!(rate.allocs_per_unit(), Some(2.0));
//!
//! // A zero-sized work unit has no rate, never a division by zero (L-1).
//! let none = AllocRate::between(prev, curr, WorkUnit::new("request", 0));
//! assert_eq!(none.rate_per_unit(), None);
//!
//! // The live set is a gauge pair; its delta is signed.
//! let delta = LiveSet::from(curr).delta_from(LiveSet::from(prev));
//! assert_eq!((delta.allocs(), delta.bytes()), (2, 60));
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The forever-oracle: naive reference formulations, independent of the
/// reader types. Never optimized, never deleted (MS-9).
pub mod oracle;

use alloc_kit::Snapshot;
use rt_counters::DeltaIntegrity;

/// A named unit of work: what the allocation rates are per.
///
/// The name is a static label (`"request"`, `"item"`, `"op"`) and the count
/// is how many of them the observation window covered. A count of zero is
/// legal and makes every rate `None` (L-1), never a division by zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkUnit {
    name: &'static str,
    count: u64,
}

impl WorkUnit {
    /// Construct a work unit.
    #[must_use]
    pub const fn new(name: &'static str, count: u64) -> Self {
        Self { name, count }
    }

    /// One unit of work with the given name.
    #[must_use]
    pub const fn one(name: &'static str) -> Self {
        Self::new(name, 1)
    }

    /// The unit name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// How many units the window covered.
    #[must_use]
    pub const fn count(self) -> u64 {
        self.count
    }
}

/// Allocation rate per work unit (catalog P-17): the deltas of an
/// `alloc-kit` snapshot pair, divided by the work the window did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocRate {
    work: WorkUnit,
    allocs: u64,
    bytes: i128,
    integrity: DeltaIntegrity,
    samples: u32,
}

impl AllocRate {
    /// Allocation rate between two allocator snapshots.
    ///
    /// `allocs` is the delta of the monotonic `total_allocs` counter. A
    /// decrease cannot be told apart from a wrap, so it is documented and
    /// treated as a restart (`alloc-kit::reset`) and disclosed in
    /// [`AllocRate::integrity`] (L-9), matching `rt-counters`' default
    /// decrease policy.
    ///
    /// `bytes` is the signed delta of the `live_bytes` gauge: net live-bytes
    /// growth over the window (frees subtract). On a restart it is the live
    /// bytes of the new epoch. Use [`LiveSet`] when the absolute footprint
    /// is wanted instead of the net change.
    #[must_use]
    pub fn between(prev: Snapshot, curr: Snapshot, work: WorkUnit) -> Self {
        let (allocs, bytes, integrity) = match curr.total_allocs.checked_sub(prev.total_allocs) {
            Some(delta) => (
                delta as u64,
                curr.live_bytes as i128 - prev.live_bytes as i128,
                DeltaIntegrity::Monotonic,
            ),
            None => (
                curr.total_allocs as u64,
                curr.live_bytes as i128,
                DeltaIntegrity::Restarted,
            ),
        };
        Self {
            work,
            allocs,
            bytes,
            integrity,
            samples: 2,
        }
    }

    /// The work unit the rate is per.
    #[must_use]
    pub const fn work(self) -> WorkUnit {
        self.work
    }

    /// The unit name.
    #[must_use]
    pub const fn unit(self) -> &'static str {
        self.work.name()
    }

    /// How many work units the window covered.
    #[must_use]
    pub const fn units(self) -> u64 {
        self.work.count()
    }

    /// Allocations in the window (the `total_allocs` delta).
    #[must_use]
    pub const fn allocs(self) -> u64 {
        self.allocs
    }

    /// Net live-bytes change in the window (signed gauge delta).
    #[must_use]
    pub const fn bytes(self) -> i128 {
        self.bytes
    }

    /// How the `total_allocs` delta treated a decrease (L-9).
    #[must_use]
    pub const fn integrity(self) -> DeltaIntegrity {
        self.integrity
    }

    /// Number of raw snapshots folded into this rate (L-4).
    #[must_use]
    pub const fn samples(self) -> u32 {
        self.samples
    }

    /// Allocations and net bytes per work unit, or `None` when the work unit
    /// count is zero (L-1).
    #[must_use]
    pub fn rate_per_unit(self) -> Option<RatePerUnit> {
        if self.units() == 0 {
            return None;
        }
        let units = self.units() as f64;
        Some(RatePerUnit {
            allocs: self.allocs as f64 / units,
            bytes: self.bytes as f64 / units,
        })
    }

    /// Allocations per work unit, or `None` on a zero-sized work unit (L-1).
    #[must_use]
    pub fn allocs_per_unit(self) -> Option<f64> {
        self.rate_per_unit().map(RatePerUnit::allocs)
    }

    /// Net live bytes per work unit, or `None` on a zero-sized work unit
    /// (L-1).
    #[must_use]
    pub fn bytes_per_unit(self) -> Option<f64> {
        self.rate_per_unit().map(RatePerUnit::bytes)
    }
}

/// A pair of per-work-unit rates: allocations and net bytes (P-17).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RatePerUnit {
    allocs: f64,
    bytes: f64,
}

impl RatePerUnit {
    /// Allocations per work unit.
    #[must_use]
    pub const fn allocs(self) -> f64 {
        self.allocs
    }

    /// Net live bytes per work unit.
    #[must_use]
    pub const fn bytes(self) -> f64 {
        self.bytes
    }
}

/// The live allocation set at one instant (catalog P-18): outstanding
/// allocation count and outstanding bytes.
///
/// Both are gauges, not counters: they rise and fall with allocation and
/// free, so there is no wrap or restart interpretation. The delta between
/// two live sets is signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LiveSet {
    live_allocs: u64,
    live_bytes: u64,
}

impl LiveSet {
    /// Construct a live set.
    #[must_use]
    pub const fn new(live_allocs: u64, live_bytes: u64) -> Self {
        Self {
            live_allocs,
            live_bytes,
        }
    }

    /// Outstanding allocations.
    #[must_use]
    pub const fn live_allocs(self) -> u64 {
        self.live_allocs
    }

    /// Outstanding bytes.
    #[must_use]
    pub const fn live_bytes(self) -> u64 {
        self.live_bytes
    }

    /// Signed change from an earlier live set (later minus earlier).
    #[must_use]
    pub fn delta_from(self, earlier: Self) -> LiveSetDelta {
        LiveSetDelta {
            allocs: i128::from(self.live_allocs) - i128::from(earlier.live_allocs),
            bytes: i128::from(self.live_bytes) - i128::from(earlier.live_bytes),
        }
    }
}

impl From<Snapshot> for LiveSet {
    fn from(snapshot: Snapshot) -> Self {
        Self::new(snapshot.live_allocs as u64, snapshot.live_bytes as u64)
    }
}

/// The signed change between two [`LiveSet`] readings.
///
/// Gauges can shrink, so both components are signed `i128` and no
/// wrap/restart interpretation applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LiveSetDelta {
    allocs: i128,
    bytes: i128,
}

impl LiveSetDelta {
    /// Change in outstanding allocations.
    #[must_use]
    pub const fn allocs(self) -> i128 {
        self.allocs
    }

    /// Change in outstanding bytes.
    #[must_use]
    pub const fn bytes(self) -> i128 {
        self.bytes
    }
}

/// Allocation churn per work unit (catalog P-19): allocations and frees over
/// an `alloc-kit` snapshot pair.
///
/// Frees are derived, not counted directly: `alloc-kit` tracks the
/// monotonic allocation total and the live-allocation gauge, so
/// `frees = allocs_delta - live_delta` holds exactly within one epoch. On a
/// counter restart the epoch restarts too and frees are taken within the new
/// epoch (`total_allocs - live_allocs`), disclosed in [`Churn::integrity`]
/// (L-9). Frees can be negative when pre-restart objects are freed after a
/// restart; the integrity field says when not to trust the split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Churn {
    work: WorkUnit,
    allocs: u64,
    frees: i128,
    integrity: DeltaIntegrity,
    samples: u32,
}

impl Churn {
    /// Churn between two allocator snapshots.
    #[must_use]
    pub fn between(prev: Snapshot, curr: Snapshot, work: WorkUnit) -> Self {
        let (allocs, frees, integrity) = match curr.total_allocs.checked_sub(prev.total_allocs) {
            Some(delta) => (
                delta as u64,
                i128::from(delta as u64) - (curr.live_allocs as i128 - prev.live_allocs as i128),
                DeltaIntegrity::Monotonic,
            ),
            None => (
                curr.total_allocs as u64,
                curr.total_allocs as i128 - curr.live_allocs as i128,
                DeltaIntegrity::Restarted,
            ),
        };
        Self {
            work,
            allocs,
            frees,
            integrity,
            samples: 2,
        }
    }

    /// The work unit the rates are per.
    #[must_use]
    pub const fn work(self) -> WorkUnit {
        self.work
    }

    /// How many work units the window covered.
    #[must_use]
    pub const fn units(self) -> u64 {
        self.work.count()
    }

    /// Allocations in the window.
    #[must_use]
    pub const fn allocs(self) -> u64 {
        self.allocs
    }

    /// Frees in the window (derived; signed for the restart caveat).
    #[must_use]
    pub const fn frees(self) -> i128 {
        self.frees
    }

    /// How the allocation delta treated a decrease (L-9).
    #[must_use]
    pub const fn integrity(self) -> DeltaIntegrity {
        self.integrity
    }

    /// Number of raw snapshots folded into this churn reading (L-4).
    #[must_use]
    pub const fn samples(self) -> u32 {
        self.samples
    }

    /// Allocations per work unit, or `None` on a zero-sized work unit (L-1).
    #[must_use]
    pub fn allocs_per_unit(self) -> Option<f64> {
        per_unit(self.allocs as f64, self.units())
    }

    /// Frees per work unit, or `None` on a zero-sized work unit (L-1).
    #[must_use]
    pub fn frees_per_unit(self) -> Option<f64> {
        per_unit(self.frees as f64, self.units())
    }

    /// Allocations plus frees per work unit, or `None` on a zero-sized work
    /// unit (L-1).
    #[must_use]
    pub fn churn_per_unit(self) -> Option<f64> {
        let allocs = self.allocs_per_unit()?;
        let frees = self.frees_per_unit()?;
        Some(allocs + frees)
    }
}

/// A power-of-two size class for cohort tracking (catalog P-20).
///
/// Class `i` covers sizes in `[2^i, 2^(i+1))` bytes, so class 0 covers 0 and
/// 1 bytes. [`SizeClass::COUNT`] classes cover everything below 64 KiB;
/// larger sizes saturate into the last class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SizeClass(usize);

/// Number of tracked size classes.
pub const CLASS_COUNT: usize = 16;

/// Number of tracked age buckets per size class, in work units survived.
///
/// Age `AGE_COUNT - 1` is the last tracked bucket: a survivor there that
/// advances one more work unit is promoted out of the cohort.
pub const AGE_COUNT: usize = 8;

impl SizeClass {
    /// Number of size classes.
    pub const COUNT: usize = CLASS_COUNT;

    /// Class from a dense index, or `None` when out of range.
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < CLASS_COUNT {
            Some(Self(index))
        } else {
            None
        }
    }

    /// The class covering `bytes`: floor(log2) for `bytes >= 2`, class 0
    /// below, saturating at the last class for huge sizes.
    #[must_use]
    pub const fn for_bytes(bytes: u64) -> Self {
        let index = if bytes <= 1 {
            0
        } else {
            63 - bytes.leading_zeros() as usize
        };
        if index < CLASS_COUNT {
            Self(index)
        } else {
            Self(CLASS_COUNT - 1)
        }
    }

    /// Dense index in `0..COUNT`.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }

    /// Inclusive lower bound in bytes (`2^index`).
    #[must_use]
    pub const fn lower_bytes(self) -> u64 {
        1 << self.0
    }

    /// Exclusive upper bound in bytes (`2^(index + 1)`); the last class is a
    /// catch-all above its lower bound.
    #[must_use]
    pub const fn upper_bytes(self) -> u64 {
        1 << (self.0 + 1)
    }
}

/// Size-class x age cohort counters for infant mortality and promotion
/// (catalog P-20).
///
/// An object enters at age 0 when [`SizeClassCohort::allocated`] records it.
/// Each [`SizeClassCohort::advance_unit`] is one work unit: every survivor
/// ages by one bucket, and survivors leaving the last bucket are counted as
/// promotions. [`SizeClassCohort::freed`] records a death at the age the
/// object reached, so deaths at age 0 are infant mortality.
///
/// The type is counters only: it does not hook the allocator. An allocator
/// integration tags each allocation with its epoch and calls `freed` with
/// the age at free (see the integration test for a scripted sequence over
/// `alloc-kit`'s `Tracking` allocator).
///
/// Merging two cohorts is elementwise checked addition and is
/// order-independent (L-2); a merge that would overflow leaves the receiver
/// unchanged and reports failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeClassCohort {
    survivors: [[u64; AGE_COUNT]; CLASS_COUNT],
    deaths: [[u64; AGE_COUNT]; CLASS_COUNT],
    promotions: [u64; CLASS_COUNT],
    units: u64,
}

impl SizeClassCohort {
    /// An empty cohort.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            survivors: [[0; AGE_COUNT]; CLASS_COUNT],
            deaths: [[0; AGE_COUNT]; CLASS_COUNT],
            promotions: [0; CLASS_COUNT],
            units: 0,
        }
    }

    /// Record one allocation entering its class at age 0.
    ///
    /// Returns `false` (and records nothing) when the survivor count would
    /// overflow.
    pub fn allocated(&mut self, class: SizeClass) -> bool {
        let Some(slot) = self
            .survivors
            .get_mut(class.index())
            .and_then(|row| row.first_mut())
        else {
            return false;
        };
        match slot.checked_add(1) {
            Some(next) => {
                *slot = next;
                true
            }
            None => false,
        }
    }

    /// Record one free of an object that survived `age` work units.
    ///
    /// Returns `false` (and records nothing) when no survivor is tracked at
    /// that (class, age) pair or the death count would overflow.
    pub fn freed(&mut self, class: SizeClass, age: usize) -> bool {
        let survivors = self
            .survivors
            .get(class.index())
            .and_then(|row| row.get(age))
            .copied();
        let deaths = self
            .deaths
            .get(class.index())
            .and_then(|row| row.get(age))
            .copied();
        let (Some(survivors), Some(deaths)) = (survivors, deaths) else {
            return false;
        };
        if survivors == 0 {
            return false;
        }
        let Some(deaths) = deaths.checked_add(1) else {
            return false;
        };
        if let Some(slot) = self
            .survivors
            .get_mut(class.index())
            .and_then(|row| row.get_mut(age))
        {
            *slot = survivors - 1;
        }
        if let Some(slot) = self
            .deaths
            .get_mut(class.index())
            .and_then(|row| row.get_mut(age))
        {
            *slot = deaths;
        }
        true
    }

    /// Advance every tracked object by one work unit.
    ///
    /// Survivors in the last age bucket are promoted out of the cohort.
    /// Returns the number promoted this step. Counts saturate at `u64::MAX`
    /// instead of wrapping.
    pub fn advance_unit(&mut self) -> u64 {
        let mut promoted = 0u64;
        for class in 0..CLASS_COUNT {
            let Some(row) = self.survivors.get_mut(class) else {
                continue;
            };
            if let Some(top) = row.get_mut(AGE_COUNT - 1) {
                promoted = promoted.saturating_add(*top);
                if let Some(total) = self.promotions.get_mut(class) {
                    *total = total.saturating_add(*top);
                }
                *top = 0;
            }
            for age in (0..(AGE_COUNT - 1)).rev() {
                let count = row.get(age).copied().unwrap_or(0);
                if count == 0 {
                    continue;
                }
                if let Some(next) = row.get_mut(age + 1) {
                    *next = next.saturating_add(count);
                }
                if let Some(slot) = row.get_mut(age) {
                    *slot = 0;
                }
            }
        }
        self.units = self.units.saturating_add(1);
        promoted
    }

    /// Merge `other` into this cohort (L-2).
    ///
    /// Elementwise checked addition of survivors, deaths, promotions, and
    /// the work-unit count. All-or-nothing: on overflow the receiver is
    /// unchanged and `false` is returned.
    pub fn merge(&mut self, other: &Self) -> bool {
        let mut merged = self.clone();
        for class in 0..CLASS_COUNT {
            let (Some(row), Some(other_row)) =
                (merged.survivors.get_mut(class), other.survivors.get(class))
            else {
                return false;
            };
            for (dst, src) in row.iter_mut().zip(other_row) {
                if !add_count(dst, *src) {
                    return false;
                }
            }
            let (Some(row), Some(other_row)) =
                (merged.deaths.get_mut(class), other.deaths.get(class))
            else {
                return false;
            };
            for (dst, src) in row.iter_mut().zip(other_row) {
                if !add_count(dst, *src) {
                    return false;
                }
            }
            let (Some(dst), Some(src)) = (
                merged.promotions.get_mut(class),
                other.promotions.get(class),
            ) else {
                return false;
            };
            if !add_count(dst, *src) {
                return false;
            }
        }
        if !add_count(&mut merged.units, other.units) {
            return false;
        }
        *self = merged;
        true
    }

    /// Tracked survivors of `class` at `age`.
    #[must_use]
    pub fn survivors(&self, class: SizeClass, age: usize) -> u64 {
        self.survivors
            .get(class.index())
            .and_then(|row| row.get(age))
            .copied()
            .unwrap_or(0)
    }

    /// Deaths of `class` at `age` (objects freed after surviving `age`
    /// units).
    #[must_use]
    pub fn deaths(&self, class: SizeClass, age: usize) -> u64 {
        self.deaths
            .get(class.index())
            .and_then(|row| row.get(age))
            .copied()
            .unwrap_or(0)
    }

    /// Objects of `class` promoted out of tracking.
    #[must_use]
    pub fn promotions(&self, class: SizeClass) -> u64 {
        self.promotions.get(class.index()).copied().unwrap_or(0)
    }

    /// Deaths at age 0: objects freed within their first work unit.
    #[must_use]
    pub fn infant_mortality(&self, class: SizeClass) -> u64 {
        self.deaths(class, 0)
    }

    /// Promotions per work unit, or `None` when no work unit was observed
    /// (L-1).
    #[must_use]
    pub fn promotion_rate(&self, class: SizeClass) -> Option<f64> {
        per_unit(self.promotions(class) as f64, self.units)
    }

    /// Infant deaths per work unit, or `None` when no work unit was observed
    /// (L-1).
    #[must_use]
    pub fn infant_mortality_rate(&self, class: SizeClass) -> Option<f64> {
        per_unit(self.infant_mortality(class) as f64, self.units)
    }

    /// Work units observed (L-4).
    #[must_use]
    pub const fn units(&self) -> u64 {
        self.units
    }

    /// Currently tracked survivors across every class and age (L-4).
    #[must_use]
    pub fn tracked(&self) -> u64 {
        self.survivors
            .iter()
            .flatten()
            .copied()
            .fold(0u64, u64::saturating_add)
    }
}

impl Default for SizeClassCohort {
    fn default() -> Self {
        Self::new()
    }
}

/// Add `src` into `dst`, reporting overflow instead of wrapping.
fn add_count(dst: &mut u64, src: u64) -> bool {
    match dst.checked_add(src) {
        Some(sum) => {
            *dst = sum;
            true
        }
        None => false,
    }
}

/// `value / units`, or `None` at a zero denominator (L-1).
fn per_unit(value: f64, units: u64) -> Option<f64> {
    if units == 0 {
        return None;
    }
    Some(value / units as f64)
}
