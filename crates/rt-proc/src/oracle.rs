//! The forever-oracle: naive reference parsers, independent of the reader
//! types. Never optimized, never deleted (MS-9).
//!
//! The production parsers are single-pass and unit-aware; the oracle is
//! the plainest string handling that gets the same answer on
//! procfs-shaped text (one `key: value` or `key value` field per line, no
//! leading whitespace before a key).

/// `key: value` lookup by whitespace tokens; first match wins.
#[must_use]
pub fn status(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let Some(name) = name.strip_suffix(':') else {
            continue;
        };
        if name == key {
            return tokens.next().and_then(|raw| raw.parse::<u64>().ok());
        }
    }
    None
}

/// `key value` lookup in a vmstat-shaped file; first match wins.
#[must_use]
pub fn vmstat(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some(key) {
            continue;
        }
        return tokens.next().and_then(|raw| raw.parse::<u64>().ok());
    }
    None
}

/// `VmRSS` and `VmHWM` from a status file.
#[must_use]
pub fn rss(text: &str) -> Option<(u64, u64)> {
    Some((status(text, "VmRSS")?, status(text, "VmHWM")?))
}

/// `Pss` and the derived `Uss` from a `smaps_rollup` file.
#[must_use]
pub fn pss(text: &str) -> Option<(u64, u64)> {
    let proportional = status(text, "Pss")?;
    let clean = status(text, "Private_Clean")?;
    let dirty = status(text, "Private_Dirty")?;
    Some((proportional, clean.saturating_add(dirty)))
}

/// A numeric `/proc/<pid>/stat` field by proc(5) field number.
#[must_use]
pub fn stat(text: &str, field: usize) -> Option<u64> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    text.get(..open)?.trim().parse::<u64>().ok()?;
    text.get(close + 1..)?
        .split_whitespace()
        .nth(field.checked_sub(3)?)?
        .parse::<u64>()
        .ok()
}

/// `min_flt` and `maj_flt` from a stat file.
#[must_use]
pub fn page_faults(text: &str) -> Option<(u64, u64)> {
    Some((stat(text, 10)?, stat(text, 12)?))
}

/// `utime` and `stime` from a stat file.
#[must_use]
pub fn cpu_times(text: &str) -> Option<(u64, u64)> {
    Some((stat(text, 14)?, stat(text, 15)?))
}

/// `voluntary_ctxt_switches` and `nonvoluntary_ctxt_switches`.
#[must_use]
pub fn context_switches(text: &str) -> Option<(u64, u64)> {
    Some((
        status(text, "voluntary_ctxt_switches")?,
        status(text, "nonvoluntary_ctxt_switches")?,
    ))
}

/// `VmSwap` from status and `pswpin`/`pswpout` from vmstat.
#[must_use]
pub fn swap(status_text: &str, vmstat_text: &str) -> Option<(u64, u64, u64)> {
    Some((
        status(status_text, "VmSwap")?,
        vmstat(vmstat_text, "pswpin")?,
        vmstat(vmstat_text, "pswpout")?,
    ))
}
