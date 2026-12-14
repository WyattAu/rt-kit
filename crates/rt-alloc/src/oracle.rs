//! The forever-oracle: naive reference formulations for differential
//! testing (MS-9).
//!
//! These are the simplest correct expressions of the rate, live-delta, free
//! count, and histogram-merge laws, written independently of the reader types
//! (`i128` signed arithmetic, seconds-first style division). Never optimized,
//! never deleted.

/// Naive per-unit rate: `None` at a zero denominator (L-1), a plain division
/// otherwise.
#[must_use]
pub fn rate_per_unit(delta: u64, units: u64) -> Option<f64> {
    if units == 0 {
        return None;
    }
    Some(delta as f64 / units as f64)
}

/// Naive signed per-unit rate for gauge deltas.
#[must_use]
pub fn signed_rate_per_unit(delta: i128, units: u64) -> Option<f64> {
    if units == 0 {
        return None;
    }
    Some(delta as f64 / units as f64)
}

/// Naive live-set delta: later minus earlier, widened before subtracting so
/// no wrap can occur.
#[must_use]
pub fn live_delta(later: u64, earlier: u64) -> i128 {
    i128::from(later) - i128::from(earlier)
}

/// Naive free count over a snapshot pair: the allocation delta minus the
/// live-allocation delta, or within the new epoch after a restart.
#[must_use]
pub fn frees(total_prev: u64, total_curr: u64, live_prev: u64, live_curr: u64) -> i128 {
    if total_curr >= total_prev {
        return i128::from(total_curr - total_prev)
            - (i128::from(live_curr) - i128::from(live_prev));
    }
    i128::from(total_curr) - i128::from(live_curr)
}

/// Naive checked histogram-cell merge: `None` on overflow.
#[must_use]
pub fn merge_count(a: u64, b: u64) -> Option<u64> {
    a.checked_add(b)
}
