//! The forever-oracle: naive reference formulations, independent of the
//! reader types. Never optimized, never deleted (MS-9).
//!
//! The production parsers are single-pass and typed; the oracle is the
//! plainest string handling that gets the same answer on kernel-shaped
//! text, plus the direct arithmetic the derived metrics claim.

/// One pressure record: `(avg10, avg60, avg300, total_us)`, with the
/// averages in hundredths of a percent.
pub type Stall = (u32, u32, u32, u64);

/// A pressure file: the `some` record and the optional `full` record.
pub type PsiFields = (Stall, Option<Stall>);

/// A decimal with at most two fraction digits, as hundredths.
#[must_use]
pub fn hundredths(raw: &str) -> Option<u32> {
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    let whole: u32 = whole.parse().ok()?;
    let fraction: u32 = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<u32>().ok()?.checked_mul(10)?,
        2 => fraction.parse().ok()?,
        _ => return None,
    };
    whole.checked_mul(100)?.checked_add(fraction)
}

/// `/proc/pressure/*`: the first `some` and `full` records.
#[must_use]
pub fn psi(text: &str) -> Option<PsiFields> {
    let mut some = None;
    let mut full = None;
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(kind) = tokens.next() else {
            continue;
        };
        if kind != "some" && kind != "full" {
            continue;
        }
        if (kind == "some" && some.is_some()) || (kind == "full" && full.is_some()) {
            continue;
        }
        let mut avg10 = None;
        let mut avg60 = None;
        let mut avg300 = None;
        let mut total = None;
        for token in tokens {
            let Some((key, value)) = token.split_once('=') else {
                continue;
            };
            match key {
                "avg10" => avg10 = Some(value),
                "avg60" => avg60 = Some(value),
                "avg300" => avg300 = Some(value),
                "total" => total = Some(value),
                _ => {}
            }
        }
        let stall = (
            hundredths(avg10?)?,
            hundredths(avg60?)?,
            hundredths(avg300?)?,
            total?.parse::<u64>().ok()?,
        );
        if kind == "some" {
            some = Some(stall);
        } else {
            full = Some(stall);
        }
    }
    Some((some?, full))
}

/// A cgroup `cpu.stat`: `(nr_periods, nr_throttled, throttled_usec)`.
#[must_use]
pub fn cgroup(text: &str) -> Option<(u64, u64, u64)> {
    let mut periods = None;
    let mut throttled = None;
    let mut usec = None;
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(key) = tokens.next() else {
            continue;
        };
        let slot = match key {
            "nr_periods" if periods.is_none() => &mut periods,
            "nr_throttled" if throttled.is_none() => &mut throttled,
            "throttled_usec" if usec.is_none() => &mut usec,
            _ => continue,
        };
        *slot = Some(tokens.next()?.parse::<u64>().ok()?);
    }
    Some((periods?, throttled?, usec?))
}

/// One softirq row: `(name, per-CPU counts)`.
pub type SoftirqCounts = (String, Vec<u64>);

/// A softirqs file: the header CPU count and every row.
pub type SoftirqsFields = (usize, Vec<SoftirqCounts>);

/// `/proc/softirqs`: the header CPU count and every `(name, counts)` row.
#[must_use]
pub fn softirqs(text: &str) -> Option<SoftirqsFields> {
    let mut lines = text.lines();
    let header = lines.find(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|token| token.starts_with("CPU"))
    })?;
    let mut cpus = 0usize;
    for token in header.split_whitespace() {
        if !token.starts_with("CPU") {
            return None;
        }
        cpus += 1;
    }
    let mut rows = Vec::new();
    for line in lines {
        let mut tokens = line.split_whitespace();
        let Some(first) = tokens.next() else {
            continue;
        };
        let Some(name) = first.strip_suffix(':') else {
            continue;
        };
        let counts = tokens
            .map(|token| token.parse::<u64>().ok())
            .collect::<Option<Vec<u64>>>()?;
        if counts.len() != cpus {
            return None;
        }
        rows.push((name.to_string(), counts));
    }
    Some((cpus, rows))
}

/// The dominant TMAM class name, ties to the earlier class.
#[must_use]
pub fn topdown(
    retiring: u64,
    bad_speculation: u64,
    frontend_bound: u64,
    backend_bound: u64,
) -> Option<&'static str> {
    if retiring == 0 && bad_speculation == 0 && frontend_bound == 0 && backend_bound == 0 {
        return None;
    }
    let mut best = ("retiring", retiring);
    for (name, value) in [
        ("bad-speculation", bad_speculation),
        ("frontend-bound", frontend_bound),
        ("backend-bound", backend_bound),
    ] {
        if value > best.1 {
            best = (name, value);
        }
    }
    Some(best.0)
}

/// Instructions per cycle, `None` at a zero cycle count.
#[must_use]
pub fn ipc(instructions: u64, cycles: u64) -> Option<f64> {
    if cycles == 0 {
        return None;
    }
    Some(instructions as f64 / cycles as f64)
}

/// Misses per kilo-instruction, `None` at a zero instruction count.
#[must_use]
pub fn mpki(misses: u64, instructions: u64) -> Option<f64> {
    if instructions == 0 {
        return None;
    }
    Some(misses as f64 / instructions as f64 * 1000.0)
}

/// A ratio, `None` at a zero denominator (L-1).
#[must_use]
pub fn ratio(numerator: u64, denominator: u64) -> Option<f64> {
    if denominator == 0 {
        return None;
    }
    Some(numerator as f64 / denominator as f64)
}

/// The cascading cache miss rates: L1 misses among L1 accesses, then LLC
/// misses among L1 misses.
#[must_use]
pub fn miss_hierarchy(
    l1_accesses: u64,
    l1_misses: u64,
    llc_misses: u64,
) -> (Option<f64>, Option<f64>) {
    (ratio(l1_misses, l1_accesses), ratio(llc_misses, l1_misses))
}

/// DRAM bytes per nanosecond over a window, `None` at a zero window.
#[must_use]
pub fn bandwidth_per_ns(read_bytes: u64, write_bytes: u64, elapsed_ns: u64) -> Option<f64> {
    if elapsed_ns == 0 {
        return None;
    }
    let bytes = u128::from(read_bytes) + u128::from(write_bytes);
    Some(bytes as f64 / elapsed_ns as f64)
}

/// Branch mispredicts per bad-speculation slot, `None` at zero slots.
#[must_use]
pub fn mispredict_share(branch_misses: u64, bad_speculation: u64) -> Option<f64> {
    ratio(branch_misses, bad_speculation)
}
