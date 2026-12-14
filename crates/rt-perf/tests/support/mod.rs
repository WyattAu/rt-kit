//! Shared proptest strategies and fixtures: kernel-shaped text.
#![allow(dead_code)] // each test file uses a subset of this module
#![allow(clippy::format_push_string)] // fixture builders favor readable format! over write!

use proptest::prelude::*;

/// Pressure record kinds this crate reads.
pub const PSI_KINDS: [&str; 2] = ["some", "full"];

/// `cpu.stat` keys this crate reads.
pub const CGROUP_KEYS: [&str; 3] = ["nr_periods", "nr_throttled", "throttled_usec"];

/// Softirq row names the strategies generate.
pub const SOFTIRQ_NAMES: [&str; 5] = ["HI", "TIMER", "NET_RX", "SCHED", "RCU"];

/// A kernel-shaped value: decimal, negative, overflowing, empty, or
/// garbage.
pub fn value_text() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => any::<u64>().prop_map(|value| value.to_string()),
        1 => any::<u64>().prop_map(|value| format!("-{value}")),
        1 => Just("18446744073709551616".to_string()),
        1 => Just(String::new()),
        1 => Just("x".to_string()),
    ]
}

/// An `avg`-shaped value: zero to two decimals, or malformed.
pub fn avg_text() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => (0u32..=10_000).prop_map(|hundredths| format!("{}.{:02}", hundredths / 100, hundredths % 100)),
        1 => (0u32..=10_000).prop_map(|hundredths| format!("{}.{}", hundredths / 100, hundredths % 10)),
        1 => any::<u32>().prop_map(|value| value.to_string()),
        1 => Just("1.234".to_string()),
        1 => Just("-1.00".to_string()),
        1 => Just("x.y".to_string()),
        1 => Just(String::new()),
    ]
}

/// A noise line that never repeats one of the keys this crate reads.
fn noise_line() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("# comment".to_string()),
        Just("usage_usec 12345".to_string()),
        Just("not a kernel line".to_string()),
    ]
}

/// A hundredths value formatted the way the kernel prints an average.
#[must_use]
pub fn hundredths_text(hundredths: u32) -> String {
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// A pressure file with known values.
#[must_use]
pub fn psi_values(
    avg10: u32,
    avg60: u32,
    avg300: u32,
    total: u64,
    full_total: Option<u64>,
) -> String {
    let mut text = format!(
        "some avg10={} avg60={} avg300={} total={total}\n",
        hundredths_text(avg10),
        hundredths_text(avg60),
        hundredths_text(avg300),
    );
    if let Some(full) = full_total {
        text.push_str(&format!(
            "full avg10={} avg60={} avg300={} total={full}\n",
            hundredths_text(avg10),
            hundredths_text(avg60),
            hundredths_text(avg300),
        ));
    }
    text
}

/// A pressure file with random subsets of the records and random values.
pub fn psi_text() -> impl Strategy<Value = String> {
    (
        prop::sample::subsequence(PSI_KINDS.to_vec(), 0..=2),
        prop::collection::vec((avg_text(), avg_text(), avg_text(), value_text()), 0..=2),
        prop::collection::vec(noise_line(), 0..2),
    )
        .prop_map(|(kinds, values, noise)| {
            let mut text = String::new();
            for (kind, (avg10, avg60, avg300, total)) in kinds.iter().zip(values.iter()) {
                text.push_str(kind);
                text.push_str(&format!(
                    " avg10={avg10} avg60={avg60} avg300={avg300} total={total}\n"
                ));
            }
            for line in noise {
                text.push_str(&line);
                text.push('\n');
            }
            text
        })
}

/// A `cpu.stat` file with known values.
#[must_use]
pub fn cgroup_values(periods: u64, throttled: u64, usec: u64) -> String {
    format!(
        "usage_usec 999\nuser_usec 111\nsystem_usec 222\nnr_periods {periods}\nnr_throttled {throttled}\nthrottled_usec {usec}\n"
    )
}

/// A `cpu.stat` file with a random subset of the keys and random values.
pub fn cgroup_text() -> impl Strategy<Value = String> {
    (
        prop::sample::subsequence(CGROUP_KEYS.to_vec(), 0..=3),
        prop::collection::vec(value_text(), 0..=3),
        prop::collection::vec(noise_line(), 0..2),
    )
        .prop_map(|(keys, values, noise)| {
            let mut text = String::new();
            for (key, value) in keys.iter().zip(values.iter()) {
                text.push_str(key);
                text.push(' ');
                text.push_str(value);
                text.push('\n');
            }
            for line in noise {
                text.push_str(&line);
                text.push('\n');
            }
            text
        })
}

/// A softirqs file with one row per count vector.
#[must_use]
pub fn softirqs_values(cpus: usize, counts: &[u64]) -> String {
    let mut text = String::from("                    ");
    for cpu in 0..cpus {
        text.push_str(&format!("CPU{cpu}       "));
    }
    text.push('\n');
    for name in SOFTIRQ_NAMES {
        text.push_str(&format!("{name:>12}:"));
        for count in counts {
            text.push_str(&format!("  {count}"));
        }
        text.push('\n');
    }
    text
}

/// A softirqs file with random CPUs, rows, and counts; occasionally a row
/// carries the wrong number of counts.
pub fn softirqs_text() -> impl Strategy<Value = String> {
    (
        1usize..=4,
        prop::sample::subsequence(SOFTIRQ_NAMES.to_vec(), 0..=5),
    )
        .prop_flat_map(|(cpus, names)| {
            let rows = prop::collection::vec(
                prop::collection::vec(
                    value_text(),
                    cpus.saturating_sub(1)..=cpus.saturating_add(1),
                ),
                names.len(),
            );
            (Just(cpus), Just(names), rows)
        })
        .prop_map(|(cpus, names, rows)| {
            let mut text = String::from("                    ");
            for cpu in 0..cpus {
                text.push_str(&format!("CPU{cpu}       "));
            }
            text.push('\n');
            for (name, counts) in names.iter().zip(rows.iter()) {
                text.push_str(&format!("{name:>12}:"));
                for count in counts {
                    text.push_str(&format!("  {count}"));
                }
                text.push('\n');
            }
            text
        })
}
