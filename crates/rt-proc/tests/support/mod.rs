//! Shared proptest strategies and fixtures: procfs-shaped text.
#![allow(dead_code)] // each test file uses a subset of this module

use proptest::prelude::*;

/// Status keys this crate reads.
pub const STATUS_KEYS: [&str; 5] = [
    "VmRSS",
    "VmHWM",
    "VmSwap",
    "voluntary_ctxt_switches",
    "nonvoluntary_ctxt_switches",
];

/// `smaps_rollup` keys this crate reads.
pub const SMAPS_KEYS: [&str; 3] = ["Pss", "Private_Clean", "Private_Dirty"];

/// vmstat keys this crate reads.
pub const VMSTAT_KEYS: [&str; 2] = ["pswpin", "pswpout"];

/// A procfs-shaped value: decimal, negative, overflowing, empty, or
/// garbage.
pub fn value_text() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => any::<u64>().prop_map(|value| value.to_string()),
        1 => any::<u64>().prop_map(|value| format!("-{value}")),
        1 => Just("99999999999999999999999".to_string()),
        1 => Just(String::new()),
        1 => Just("kB".to_string()),
    ]
}

/// A noise line that never repeats one of the keys this crate reads.
fn noise_line() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("Name:\tbash".to_string()),
        Just("Threads:\t4".to_string()),
        Just("not a procfs line".to_string()),
    ]
}

/// A `key: value` file with a random subset of `keys` (each at most once)
/// plus noise lines.
pub fn keyed_text(keys: Vec<&'static str>) -> impl Strategy<Value = String> {
    let size = keys.len();
    (
        prop::sample::subsequence(keys, 0..=size),
        prop::collection::vec(value_text(), 0..=size),
        prop::collection::vec(noise_line(), 0..3),
    )
        .prop_map(|(keys, values, noise)| {
            let mut text = String::new();
            for (key, value) in keys.iter().zip(values.iter()) {
                text.push_str(key);
                text.push_str(":\t");
                text.push_str(value);
                text.push_str(" kB\n");
            }
            for line in noise {
                text.push_str(&line);
                text.push('\n');
            }
            text
        })
}

/// A status-shaped file.
pub fn status_text() -> impl Strategy<Value = String> {
    keyed_text(STATUS_KEYS.to_vec())
}

/// A `smaps_rollup`-shaped file.
pub fn smaps_text() -> impl Strategy<Value = String> {
    keyed_text(SMAPS_KEYS.to_vec())
}

/// A vmstat-shaped file with a random subset of the keys, each at most
/// once.
pub fn vmstat_text() -> impl Strategy<Value = String> {
    let size = VMSTAT_KEYS.len();
    (
        prop::sample::subsequence(VMSTAT_KEYS.to_vec(), 0..=size),
        prop::collection::vec(value_text(), 0..=size),
    )
        .prop_map(|(keys, values)| {
            let mut text = String::new();
            for (key, value) in keys.iter().zip(values.iter()) {
                text.push_str(key);
                text.push(' ');
                text.push_str(value);
                text.push('\n');
            }
            text
        })
}

/// A stat token: decimal, negative, overflowing, or garbage.
pub fn token_text() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => any::<u64>().prop_map(|value| value.to_string()),
        1 => any::<u64>().prop_map(|value| format!("-{value}")),
        1 => Just("18446744073709551616".to_string()),
        1 => Just("x".to_string()),
    ]
}

/// A stat-shaped file: a pid, a comm that may contain spaces or
/// parentheses, and up to sixteen trailing tokens.
pub fn stat_text() -> impl Strategy<Value = String> {
    (
        prop_oneof![
            8 => any::<u64>().prop_map(|pid| pid.to_string()),
            1 => Just("x".to_string()),
        ],
        any::<String>(),
        prop::collection::vec(token_text(), 0..=16),
    )
        .prop_map(|(pid, comm, tokens)| format!("{pid} ({comm}) {}", tokens.join(" ")))
}

/// A complete status text with the given `VmRSS` and `VmHWM`.
pub fn rss_status(vm_rss: u64, vm_hwm: u64) -> String {
    format!("VmHWM:\t{vm_hwm} kB\nVmRSS:\t{vm_rss} kB\n")
}

/// A complete stat text with the four fields this crate reads.
pub fn stat_fields_text(min_flt: u64, maj_flt: u64, utime: u64, stime: u64) -> String {
    format!("42 (rt-proc) S 0 0 0 0 0 0 {min_flt} 0 {maj_flt} 0 {utime} {stime} 0 0 0")
}

/// A complete status text with the two context-switch fields.
pub fn switches_status(voluntary: u64, nonvoluntary: u64) -> String {
    format!("voluntary_ctxt_switches:\t{voluntary}\nnonvoluntary_ctxt_switches:\t{nonvoluntary}\n")
}
