//! The forever-oracle: naive reference formulations for differential
//! testing (MS-9).
//!
//! These are the simplest correct expressions of the delta and rate
//! laws, written independently of the reader types (`u128` modulus
//! arithmetic instead of wrapping subtraction, seconds-first rate). Never
//! optimized, never deleted.

use crate::{DecreasePolicy, DeltaIntegrity};

/// Naive counter delta: an ordinary difference for the monotonic case,
/// explicit `2^64` span arithmetic for the wrap case, and the new value
/// for a restart.
#[must_use]
pub fn delta(prev: u64, curr: u64, policy: DecreasePolicy) -> (u64, DeltaIntegrity) {
    if curr >= prev {
        return (curr - prev, DeltaIntegrity::Monotonic);
    }
    match policy {
        DecreasePolicy::Restart => (curr, DeltaIntegrity::Restarted),
        DecreasePolicy::Wrap => {
            let span = u128::from(u64::MAX) + 1;
            let wrapped = span - u128::from(prev) + u128::from(curr);
            (
                u64::try_from(wrapped).unwrap_or(u64::MAX),
                DeltaIntegrity::Wrapped,
            )
        }
    }
}

/// Naive rate: convert the window to seconds first, then divide, or
/// `None` at a zero denominator.
#[must_use]
pub fn rate_per_sec(delta: u64, elapsed_ns: u64) -> Option<f64> {
    if elapsed_ns == 0 {
        return None;
    }
    let seconds = elapsed_ns as f64 / 1e9;
    Some(delta as f64 / seconds)
}
