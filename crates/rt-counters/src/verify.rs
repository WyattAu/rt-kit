//! Kani model-checking harnesses for the L-9 delta math.
//!
//! Bounded to symbolic `u64` values; results are recorded in
//! REQUIREMENTS.md. Run with `cargo kani --harness <name>`.

use crate::{CounterDelta, CounterKind, CounterReading, DecreasePolicy, DeltaIntegrity};

fn pair(prev: u64, curr: u64, policy: DecreasePolicy) -> Option<CounterDelta> {
    CounterDelta::between(
        CounterReading::new(CounterKind::ContextSwitches, prev, 0),
        CounterReading::new(CounterKind::ContextSwitches, curr, 1),
        policy,
    )
}

/// L-9: when `curr >= prev` the delta is the plain difference.
#[kani::proof]
fn monotonic_delta_is_the_difference() {
    let prev: u64 = kani::any();
    let curr: u64 = kani::any();
    kani::assume(curr >= prev);
    let Some(delta) = pair(prev, curr, DecreasePolicy::Restart) else {
        return;
    };
    assert_eq!(delta.delta(), curr - prev);
    assert_eq!(delta.integrity(), DeltaIntegrity::Monotonic);
}

/// L-9: a decrease under `Wrap` is the explicit `2^64` span.
#[kani::proof]
fn wrap_delta_is_the_explicit_span() {
    let prev: u64 = kani::any();
    let curr: u64 = kani::any();
    kani::assume(curr < prev);
    let Some(delta) = pair(prev, curr, DecreasePolicy::Wrap) else {
        return;
    };
    assert_eq!(delta.integrity(), DeltaIntegrity::Wrapped);
    assert_eq!(
        u128::from(delta.delta()),
        u128::from(u64::MAX) - u128::from(prev) + u128::from(curr) + 1
    );
}

/// L-9: a decrease under `Restart` counts from zero.
#[kani::proof]
fn restart_delta_is_the_new_value() {
    let prev: u64 = kani::any();
    let curr: u64 = kani::any();
    kani::assume(curr < prev);
    let Some(delta) = pair(prev, curr, DecreasePolicy::Restart) else {
        return;
    };
    assert_eq!(delta.delta(), curr);
    assert_eq!(delta.integrity(), DeltaIntegrity::Restarted);
}
