//! Runtime introspection from procfs: typed readers for the process and
//! kernel counters the observability catalog names (P-6, P-9, P-10, P-13).
//!
//! `rt-proc` is the L2 crate of the runtime introspection plane (ADR-0027).
//! It parses Linux procfs text into typed values that convert to
//! `rt-counters` readings: [`Rss`] and [`Pss`] (P-9), [`PageFaults`]
//! (P-10), [`ContextSwitches`] (P-6), [`Swap`] (P-13), and [`CpuTimes`].
//!
//! Parsing is pure: every reader has a `parse_*` function over `&str`, and
//! a thin `read*` wrapper that reads the file. Tests drive the parsers with
//! captured and generated text; a Linux-gated smoke test reads the host's
//! own `/proc`.
//!
//! # IO lane
//!
//! Native-only (io-lanes contract): reading `/proc` is a native interface,
//! so there is no wasm leg. The parsers themselves are pure `&str`
//! functions and are available on every platform.
//!
//! # Non-goals
//!
//! `/proc/pressure` (PSI) and cgroupfs counters are `rt-perf`'s scope (a
//! future crate); this crate reads process and vm counters only.
//!
//! # Evidence class
//!
//! `recorded`: deterministic parsing of text a caller supplies. The `/proc`
//! smoke test is Linux-gated and asserts shape, never a host value.
//!
//! # Laws
//!
//! L-1 (malformed or empty input never panics), L-2 (snapshot merge), L-3
//! (scale invariance), L-4 (source line counts on every read), and L-9
//! (deltas via `rt-counters`) are property-tested; `REQUIREMENTS.md`
//! records every disposition.
//!
//! # Example
//!
//! ```
//! use rt_proc::Rss;
//!
//! let status = "VmHWM:\t  900 kB\nVmRSS:\t  800 kB\n";
//! let rss = Rss::parse_status(status);
//! assert_eq!(rss.map(Rss::vm_rss_kb), Ok(800));
//! assert_eq!(rss.map(Rss::lines), Ok(2));
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod oracle;

use core::fmt;
use std::num::IntErrorKind;
use std::path::Path;

use rt_counters::{CounterKind, CounterReading, CounterSnapshot};

/// Canonical procfs sources this crate reads.
pub mod path {
    /// `/proc/self/status`: process memory, swap, and context-switch
    /// counters.
    pub const STATUS: &str = "/proc/self/status";
    /// `/proc/self/stat`: page faults and CPU times.
    pub const STAT: &str = "/proc/self/stat";
    /// `/proc/self/smaps_rollup`: rolled-up `Pss` and the private resident
    /// set that derives `Uss`.
    pub const SMAPS_ROLLUP: &str = "/proc/self/smaps_rollup";
    /// `/proc/vmstat`: system-wide paging counters (`pswpin`/`pswpout`).
    pub const VMSTAT: &str = "/proc/vmstat";
}

/// Why a procfs text did not parse.
///
/// Typed, never a panic: every malformed, truncated, negative, or
/// overflowing input lands on one of these (L-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParseError {
    /// A required field is absent.
    Missing(&'static str),
    /// A field's value is not an unsigned decimal integer.
    Invalid(&'static str),
    /// A field's value is negative.
    Negative(&'static str),
    /// A field's value does not fit in `u64`.
    Overflow(&'static str),
}

impl ParseError {
    /// The field the error is about.
    #[must_use]
    pub const fn field(self) -> &'static str {
        match self {
            Self::Missing(field)
            | Self::Invalid(field)
            | Self::Negative(field)
            | Self::Overflow(field) => field,
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, field) = match self {
            Self::Missing(field) => ("missing", *field),
            Self::Invalid(field) => ("invalid", *field),
            Self::Negative(field) => ("negative", *field),
            Self::Overflow(field) => ("overflow", *field),
        };
        write!(formatter, "{what} procfs field: {field}")
    }
}

impl std::error::Error for ParseError {}

/// Why reading a procfs source failed: the file did not open, or its text
/// did not parse.
#[derive(Debug)]
pub enum ProcError {
    /// The source could not be read.
    Io(std::io::Error),
    /// The source text did not parse.
    Parse(ParseError),
}

impl fmt::Display for ProcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "io: {error}"),
            Self::Parse(error) => write!(formatter, "parse: {error}"),
        }
    }
}

impl std::error::Error for ProcError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
        }
    }
}

impl From<std::io::Error> for ProcError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ParseError> for ProcError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

/// A parsed procfs value that maps onto `rt-counters` readings.
///
/// [`CpuTimes`] does not implement this: the catalog has no CPU-time
/// capability (P-28 excludes wall-clock-derived CPU overhead), so its
/// ticks have no [`CounterKind`] to map to today.
pub trait ProcReadings: Sized {
    /// Record this value's counters into `snapshot`.
    fn record(self, snapshot: &mut CounterSnapshot);

    /// The counter snapshot this value contributes at `at_ns`.
    #[must_use]
    fn snapshot(self, at_ns: u64) -> CounterSnapshot {
        let mut snapshot = CounterSnapshot::new(at_ns);
        self.record(&mut snapshot);
        snapshot
    }
}

/// Resident and high-water memory from `/proc/<pid>/status` (P-9).
///
/// Values are in kibibytes, the unit procfs reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Rss {
    resident: u64,
    peak: u64,
    lines: u32,
}

impl Rss {
    /// Parse a status file's `VmRSS` and `VmHWM` fields.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when either field is absent, and
    /// [`ParseError::Invalid`], [`ParseError::Negative`], or
    /// [`ParseError::Overflow`] when a present value is not a `u64`.
    pub fn parse_status(text: &str) -> Result<Self, ParseError> {
        Ok(Self {
            resident: status_u64(text, "VmRSS")?,
            peak: status_u64(text, "VmHWM")?,
            lines: line_count(text),
        })
    }

    /// Resident set size in kB (`VmRSS`).
    #[must_use]
    pub const fn vm_rss_kb(self) -> u64 {
        self.resident
    }

    /// Peak resident set size in kB (`VmHWM`).
    #[must_use]
    pub const fn vm_hwm_kb(self) -> u64 {
        self.peak
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// P-12 unaccounted memory at `at_ns`: RSS minus the rolled-up `Pss`.
    ///
    /// Saturates at zero when the `Pss` rollup exceeds RSS.
    #[must_use]
    pub fn unaccounted(self, pss: Pss, at_ns: u64) -> CounterReading {
        CounterReading::new(
            CounterKind::UnaccountedBytes,
            self.resident.saturating_sub(pss.proportional),
            at_ns,
        )
    }

    /// Read and parse [`path::STATUS`].
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, ProcError> {
        Self::read_from(Path::new(path::STATUS))
    }

    /// Read and parse `path` as a status file.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, ProcError> {
        Ok(Self::parse_status(&std::fs::read_to_string(path)?)?)
    }
}

impl ProcReadings for Rss {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::ResidentSet, self.resident);
    }
}

/// Proportional and unique set size from `/proc/<pid>/smaps_rollup` (P-9).
///
/// `Pss` is read from the rollup; `Uss` is the private resident set
/// (`Private_Clean + Private_Dirty`), because `smaps_rollup` has no `Uss`
/// line. Values are in kB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pss {
    proportional: u64,
    unique: u64,
    lines: u32,
}

impl Pss {
    /// Parse a `smaps_rollup` file's `Pss`, `Private_Clean`, and
    /// `Private_Dirty` fields.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when a field is absent, and
    /// [`ParseError::Invalid`], [`ParseError::Negative`], or
    /// [`ParseError::Overflow`] when a present value is not a `u64`.
    pub fn parse_smaps_rollup(text: &str) -> Result<Self, ParseError> {
        let proportional = status_u64(text, "Pss")?;
        let clean = status_u64(text, "Private_Clean")?;
        let dirty = status_u64(text, "Private_Dirty")?;
        Ok(Self {
            proportional,
            unique: clean.saturating_add(dirty),
            lines: line_count(text),
        })
    }

    /// Proportional set size in kB (`Pss`).
    #[must_use]
    pub const fn pss_kb(self) -> u64 {
        self.proportional
    }

    /// Unique set size in kB, derived as `Private_Clean + Private_Dirty`.
    #[must_use]
    pub const fn uss_kb(self) -> u64 {
        self.unique
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// Read and parse [`path::SMAPS_ROLLUP`].
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, ProcError> {
        Self::read_from(Path::new(path::SMAPS_ROLLUP))
    }

    /// Read and parse `path` as a `smaps_rollup` file.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, ProcError> {
        Ok(Self::parse_smaps_rollup(&std::fs::read_to_string(path)?)?)
    }
}

impl ProcReadings for Pss {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::ProportionalSet, self.proportional);
    }
}

/// Minor and major page faults from `/proc/<pid>/stat` (P-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PageFaults {
    minor: u64,
    major: u64,
    lines: u32,
}

impl PageFaults {
    /// Parse a stat file's `min_flt` and `maj_flt` fields.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when the comm field or either
    /// counter is absent, [`ParseError::Invalid`] when the pid or a
    /// counter is not an unsigned integer, and [`ParseError::Negative`]
    /// or [`ParseError::Overflow`] when a counter value is out of range.
    pub fn parse_stat(text: &str) -> Result<Self, ParseError> {
        let fields = stat_fields(text)?;
        Ok(Self {
            minor: parse_u64(
                "min_flt",
                fields.min_flt.ok_or(ParseError::Missing("min_flt"))?,
            )?,
            major: parse_u64(
                "maj_flt",
                fields.maj_flt.ok_or(ParseError::Missing("maj_flt"))?,
            )?,
            lines: line_count(text),
        })
    }

    /// Minor faults (`min_flt`).
    #[must_use]
    pub const fn minor(self) -> u64 {
        self.minor
    }

    /// Major faults (`maj_flt`).
    #[must_use]
    pub const fn major(self) -> u64 {
        self.major
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// Read and parse [`path::STAT`].
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, ProcError> {
        Self::read_from(Path::new(path::STAT))
    }

    /// Read and parse `path` as a stat file.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, ProcError> {
        Ok(Self::parse_stat(&std::fs::read_to_string(path)?)?)
    }
}

impl ProcReadings for PageFaults {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::MinorFaults, self.minor);
        let _ = snapshot.set(CounterKind::MajorFaults, self.major);
    }
}

/// Voluntary and nonvoluntary context switches from
/// `/proc/<pid>/status` (P-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContextSwitches {
    voluntary: u64,
    nonvoluntary: u64,
    lines: u32,
}

impl ContextSwitches {
    /// Parse a status file's `voluntary_ctxt_switches` and
    /// `nonvoluntary_ctxt_switches` fields.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when either field is absent, and
    /// [`ParseError::Invalid`], [`ParseError::Negative`], or
    /// [`ParseError::Overflow`] when a present value is not a `u64`.
    pub fn parse_status(text: &str) -> Result<Self, ParseError> {
        Ok(Self {
            voluntary: status_u64(text, "voluntary_ctxt_switches")?,
            nonvoluntary: status_u64(text, "nonvoluntary_ctxt_switches")?,
            lines: line_count(text),
        })
    }

    /// Switches that yielded voluntarily.
    #[must_use]
    pub const fn voluntary(self) -> u64 {
        self.voluntary
    }

    /// Switches that did not yield voluntarily.
    #[must_use]
    pub const fn nonvoluntary(self) -> u64 {
        self.nonvoluntary
    }

    /// Total switches, saturating at `u64::MAX`.
    #[must_use]
    pub const fn total(self) -> u64 {
        self.voluntary.saturating_add(self.nonvoluntary)
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// Read and parse [`path::STATUS`].
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, ProcError> {
        Self::read_from(Path::new(path::STATUS))
    }

    /// Read and parse `path` as a status file.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, ProcError> {
        Ok(Self::parse_status(&std::fs::read_to_string(path)?)?)
    }
}

impl ProcReadings for ContextSwitches {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::ContextSwitches, self.total());
    }
}

/// Swap occupancy and paging from a status file and `/proc/vmstat`
/// (P-13).
///
/// `VmSwap` is the occupied swap; `pswpin`/`pswpout` are the cumulative
/// pages paged in and out (the `vmstat` si/so columns), so their deltas
/// are the swap bandwidth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Swap {
    occupied: u64,
    in_pages: u64,
    out_pages: u64,
    lines: u32,
}

impl Swap {
    /// Parse `VmSwap` from a status file and `pswpin`/`pswpout` from a
    /// vmstat file.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when a field is absent, and
    /// [`ParseError::Invalid`], [`ParseError::Negative`], or
    /// [`ParseError::Overflow`] when a present value is not a `u64`.
    pub fn parse(status: &str, vmstat: &str) -> Result<Self, ParseError> {
        Ok(Self {
            occupied: status_u64(status, "VmSwap")?,
            in_pages: vmstat_u64(vmstat, "pswpin")?,
            out_pages: vmstat_u64(vmstat, "pswpout")?,
            lines: line_count(status).saturating_add(line_count(vmstat)),
        })
    }

    /// Occupied swap in kB (`VmSwap`).
    #[must_use]
    pub const fn vm_swap_kb(self) -> u64 {
        self.occupied
    }

    /// Pages paged in since boot (`pswpin`, the `vmstat` si column).
    #[must_use]
    pub const fn in_pages(self) -> u64 {
        self.in_pages
    }

    /// Pages paged out since boot (`pswpout`, the `vmstat` so column).
    #[must_use]
    pub const fn out_pages(self) -> u64 {
        self.out_pages
    }

    /// Source lines parsed: status plus vmstat, saturating (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// Read [`path::STATUS`] and [`path::VMSTAT`] and parse them.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when a file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, ProcError> {
        Self::read_from(Path::new(path::STATUS), Path::new(path::VMSTAT))
    }

    /// Read `status_path` and `vmstat_path` and parse them.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when a file cannot be read or does not
    /// parse.
    pub fn read_from(status_path: &Path, vmstat_path: &Path) -> Result<Self, ProcError> {
        let status = std::fs::read_to_string(status_path)?;
        let vmstat = std::fs::read_to_string(vmstat_path)?;
        Ok(Self::parse(&status, &vmstat)?)
    }
}

impl ProcReadings for Swap {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::SwapIn, self.in_pages);
        let _ = snapshot.set(CounterKind::SwapOut, self.out_pages);
    }
}

/// User and system CPU time from `/proc/<pid>/stat`, in clock ticks.
///
/// The catalog names no CPU-time capability (P-28 excludes
/// wall-clock-derived CPU overhead), so this type maps to no
/// [`CounterKind`]; the ticks are monotonic `u64` counters a caller can
/// track with `rt-counters` under a kind it owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CpuTimes {
    user: u64,
    system: u64,
    lines: u32,
}

impl CpuTimes {
    /// Parse a stat file's `utime` and `stime` fields.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when the comm field or either
    /// counter is absent, [`ParseError::Invalid`] when the pid or a
    /// counter is not an unsigned integer, and [`ParseError::Negative`]
    /// or [`ParseError::Overflow`] when a counter value is out of range.
    pub fn parse_stat(text: &str) -> Result<Self, ParseError> {
        let fields = stat_fields(text)?;
        Ok(Self {
            user: parse_u64("utime", fields.utime.ok_or(ParseError::Missing("utime"))?)?,
            system: parse_u64("stime", fields.stime.ok_or(ParseError::Missing("stime"))?)?,
            lines: line_count(text),
        })
    }

    /// User-mode ticks (`utime`).
    #[must_use]
    pub const fn user_ticks(self) -> u64 {
        self.user
    }

    /// System-mode ticks (`stime`).
    #[must_use]
    pub const fn system_ticks(self) -> u64 {
        self.system
    }

    /// Total ticks, saturating at `u64::MAX`.
    #[must_use]
    pub const fn total_ticks(self) -> u64 {
        self.user.saturating_add(self.system)
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// Read and parse [`path::STAT`].
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, ProcError> {
        Self::read_from(Path::new(path::STAT))
    }

    /// Read and parse `path` as a stat file.
    ///
    /// # Errors
    ///
    /// Returns [`ProcError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, ProcError> {
        Ok(Self::parse_stat(&std::fs::read_to_string(path)?)?)
    }
}

/// Count source lines, saturating at `u32::MAX` (L-4).
fn line_count(text: &str) -> u32 {
    u32::try_from(text.lines().count()).unwrap_or(u32::MAX)
}

/// Parse an unsigned decimal with a typed error (L-1).
fn parse_u64(field: &'static str, raw: &str) -> Result<u64, ParseError> {
    let raw = raw.trim();
    if raw.starts_with('-') {
        return Err(ParseError::Negative(field));
    }
    raw.parse::<u64>().map_err(|error| match error.kind() {
        IntErrorKind::PosOverflow => ParseError::Overflow(field),
        _ => ParseError::Invalid(field),
    })
}

/// The raw value text of `key` in a `key: value` file; first match wins.
fn status_raw<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name == key).then_some(value)
    })
}

/// Parse `key`'s first token from a `key: value [unit]` file.
fn status_u64(text: &str, key: &'static str) -> Result<u64, ParseError> {
    let raw = status_raw(text, key).ok_or(ParseError::Missing(key))?;
    parse_u64(key, raw.split_whitespace().next().unwrap_or(""))
}

/// Parse `key`'s value from a `/proc/vmstat`-shaped file; first match wins.
fn vmstat_u64(text: &str, key: &'static str) -> Result<u64, ParseError> {
    for line in text.lines() {
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some(key) {
            continue;
        }
        let raw = tokens.next().ok_or(ParseError::Missing(key))?;
        return parse_u64(key, raw);
    }
    Err(ParseError::Missing(key))
}

/// The raw `/proc/<pid>/stat` tokens this crate reads.
struct StatFields<'a> {
    min_flt: Option<&'a str>,
    maj_flt: Option<&'a str>,
    utime: Option<&'a str>,
    stime: Option<&'a str>,
}

/// Locate the fields after the comm field of `/proc/<pid>/stat`.
///
/// proc(5) numbers fields from 1 and the comm field may contain spaces
/// and parentheses, so the pid is the text before the first `(` and the
/// trailing fields start after the last `)`.
fn stat_fields(text: &str) -> Result<StatFields<'_>, ParseError> {
    let open = text.find('(').ok_or(ParseError::Missing("comm"))?;
    let close = text.rfind(')').ok_or(ParseError::Missing("comm"))?;
    if close <= open {
        return Err(ParseError::Missing("comm"));
    }
    let pid = text.get(..open).ok_or(ParseError::Invalid("pid"))?;
    pid.trim()
        .parse::<u64>()
        .map_err(|_| ParseError::Invalid("pid"))?;
    let rest = text.get(close + 1..).ok_or(ParseError::Invalid("stat"))?;
    let mut fields = StatFields {
        min_flt: None,
        maj_flt: None,
        utime: None,
        stime: None,
    };
    for (index, token) in rest.split_whitespace().enumerate() {
        match index {
            // Token 0 is field 3 (state): token index = field - 3.
            7 => fields.min_flt = Some(token),
            9 => fields.maj_flt = Some(token),
            11 => fields.utime = Some(token),
            12 => fields.stime = Some(token),
            _ => {}
        }
    }
    Ok(fields)
}
