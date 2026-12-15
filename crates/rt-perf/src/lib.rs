//! Runtime introspection from the kernel's performance interfaces:
//! pressure stalls, cgroup throttling, softirqs, and microarchitectural
//! counter values (P-1, P-2, P-3, P-5, P-7, P-8).
//!
//! `rt-perf` is the L2 crate of the runtime introspection plane (ADR-0027).
//! It parses Linux pressure, cgroup and softirq text into typed values, and
//! carries the typed perf counter values with their derived metrics: IPC,
//! MPKI and branch mispredict rates (P-1), the TMAM level-1 topdown
//! classifier (P-2), cache, TLB and memory-bandwidth miss rates (P-3),
//! softirq saturation counts (P-5), cgroup CPU throttling (P-7), and
//! pressure stall information (P-8).
//!
//! Parsing is pure: every reader has a `parse_*` function over `&str`, and
//! a thin `read*` wrapper that reads the file. Tests drive the parsers with
//! captured and generated text; a Linux-gated smoke test reads the host's
//! own sources.
//!
//! # IO lane
//!
//! Native-only (io-lanes contract): `/proc/pressure`, cgroupfs, `/proc/softirqs`
//! and `perf_event_open` are privileged kernel interfaces, so there is no
//! wasm leg. The parsers themselves are pure `&str` functions and are
//! available on every platform.
//!
//! # `perf_event_open` is out of scope in this version
//!
//! Opening a perf event is a raw syscall, which needs `unsafe`; the
//! workspace forbids unsafe code. This crate therefore ships the typed
//! counter values a permitted provider fills ([`PerfCounters`],
//! [`BranchCounters`], [`MemBandwidth`], [`TopdownSlots`]) and every
//! derived metric, but not the syscall wrapper. See `REQUIREMENTS.md`.
//!
//! # Evidence class
//!
//! `recorded`: deterministic parsing of text a caller supplies and
//! deterministic arithmetic over counter values a caller supplies. The
//! live smoke test is Linux-gated and asserts shape, never a host value.
//!
//! # Laws
//!
//! L-1 (malformed input and zero denominators), L-2 (snapshot merge), L-3
//! (scale invariance), L-4 (source line counts on every read), and L-9
//! (deltas via `rt-counters`) are property-tested; `REQUIREMENTS.md`
//! records every disposition.
//!
//! # Example
//!
//! ```
//! use rt_perf::{
//!     BranchCounters, CgroupThrottle, MemBandwidth, PerfCounters, Psi, TopdownSlots, TmamClass,
//! };
//!
//! let psi = Psi::parse("some avg10=1.50 avg60=0.25 avg300=0.00 total=1234\n");
//! assert_eq!(psi.map(|psi| psi.some().total_us()), Ok(1234));
//! assert_eq!(psi.map(|psi| psi.some().avg10()), Ok(150));
//!
//! let throttle =
//!     CgroupThrottle::parse_cpu_stat("nr_periods 100\nnr_throttled 5\nthrottled_usec 2500\n");
//! assert_eq!(throttle.map(CgroupThrottle::nr_throttled), Ok(5));
//!
//! let counters = PerfCounters::new(2_000, 1_000, 500, 50, 10);
//! assert_eq!(counters.ipc(), Some(2.0));
//! assert_eq!(counters.llc_mpki(), Some(25.0));
//!
//! let branches = BranchCounters::new(1_000, 50);
//! assert_eq!(branches.branch_miss_rate(), Some(0.05));
//!
//! let memory = MemBandwidth::new(1_000, 100, 10, 4_000, 2_000);
//! assert_eq!(memory.miss_hierarchy_rates(), (Some(0.1), Some(0.1)));
//! assert_eq!(memory.bandwidth_per_ns(1_000), Some(6.0));
//!
//! let slots = TopdownSlots::new(70, 10, 10, 10);
//! assert_eq!(slots.classify(), Some(TmamClass::Retiring));
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The forever-oracle: naive reference formulations, independent of the
/// reader types. Never optimized, never deleted (MS-9).
pub mod oracle;

use core::fmt;
use std::num::IntErrorKind;
use std::path::Path;

use rt_counters::{CounterKind, CounterSnapshot};

/// Canonical kernel sources this crate reads.
pub mod path {
    /// `/proc/pressure/cpu`: CPU pressure (the `some` line only).
    pub const PRESSURE_CPU: &str = "/proc/pressure/cpu";
    /// `/proc/pressure/memory`: memory pressure (`some` and `full`).
    pub const PRESSURE_MEMORY: &str = "/proc/pressure/memory";
    /// `/proc/pressure/io`: IO pressure (`some` and `full`).
    pub const PRESSURE_IO: &str = "/proc/pressure/io";
    /// `/sys/fs/cgroup/cpu.stat`: the current cgroup's CPU statistics,
    /// including throttling.
    pub const CGROUP_CPU_STAT: &str = "/sys/fs/cgroup/cpu.stat";
    /// `/proc/softirqs`: per-CPU softirq counts.
    pub const SOFTIRQS: &str = "/proc/softirqs";
}

/// Why a kernel text did not parse.
///
/// Typed, never a panic: every malformed, truncated, negative, or
/// overflowing input lands on one of these (L-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParseError {
    /// A required field is absent.
    Missing(&'static str),
    /// A field's value is not a valid number of its type.
    Invalid(&'static str),
    /// A field's value is negative.
    Negative(&'static str),
    /// A field's value does not fit its type.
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
        write!(formatter, "{what} kernel field: {field}")
    }
}

impl std::error::Error for ParseError {}

/// Why reading a kernel source failed: the file did not open, or its text
/// did not parse.
#[derive(Debug)]
pub enum PerfError {
    /// The source could not be read.
    Io(std::io::Error),
    /// The source text did not parse.
    Parse(ParseError),
}

impl fmt::Display for PerfError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "io: {error}"),
            Self::Parse(error) => write!(formatter, "parse: {error}"),
        }
    }
}

impl std::error::Error for PerfError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
        }
    }
}

impl From<std::io::Error> for PerfError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ParseError> for PerfError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

/// A parsed value that maps onto `rt-counters` readings.
///
/// Only readers whose counters have a [`CounterKind`] implement this;
/// [`Softirqs`], [`PerfCounters`], [`BranchCounters`], and
/// [`MemBandwidth`] do not, because the catalog has no kind for per-CPU
/// softirq counts or for the P-1..P-4 perf counters today.
pub trait PerfReadings: Sized {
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

/// One pressure stall record: the three exponential averages and the
/// cumulative stall time for `some` or `full`.
///
/// Averages are in hundredths of a percent (the kernel prints two
/// decimals, so `avg10=12.34` is `1234`); `total` is in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct PsiStall {
    avg10: u32,
    avg60: u32,
    avg300: u32,
    total_us: u64,
}

impl PsiStall {
    /// The 10-second average, in hundredths of a percent.
    #[must_use]
    pub const fn avg10(self) -> u32 {
        self.avg10
    }

    /// The 60-second average, in hundredths of a percent.
    #[must_use]
    pub const fn avg60(self) -> u32 {
        self.avg60
    }

    /// The 300-second average, in hundredths of a percent.
    #[must_use]
    pub const fn avg300(self) -> u32 {
        self.avg300
    }

    /// Cumulative stall time in microseconds.
    #[must_use]
    pub const fn total_us(self) -> u64 {
        self.total_us
    }
}

/// Pressure stall information from one `/proc/pressure/*` file (P-8).
///
/// The `some` line is required; the `full` line is absent for the CPU
/// resource (the kernel does not report it there).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Psi {
    some: PsiStall,
    full: Option<PsiStall>,
    lines: u32,
}

impl Psi {
    /// Parse a pressure file.
    ///
    /// The first `some` and `full` lines win; unknown lines and keys are
    /// ignored. Averages accept one or two decimal places.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when the `some` line or one of its
    /// four fields is absent, and [`ParseError::Invalid`],
    /// [`ParseError::Negative`], or [`ParseError::Overflow`] when a
    /// present value is not a valid number.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut some: Option<PsiStall> = None;
        let mut full: Option<PsiStall> = None;
        for line in text.lines() {
            let mut tokens = line.split_whitespace();
            let Some(kind) = tokens.next() else {
                continue;
            };
            let slot = match kind {
                "some" => &mut some,
                "full" => &mut full,
                _ => continue,
            };
            if slot.is_some() {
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
            *slot = Some(PsiStall {
                avg10: parse_hundredths("avg10", avg10.ok_or(ParseError::Missing("avg10"))?)?,
                avg60: parse_hundredths("avg60", avg60.ok_or(ParseError::Missing("avg60"))?)?,
                avg300: parse_hundredths("avg300", avg300.ok_or(ParseError::Missing("avg300"))?)?,
                total_us: parse_u64("total", total.ok_or(ParseError::Missing("total"))?)?,
            });
        }
        Ok(Self {
            some: some.ok_or(ParseError::Missing("some"))?,
            full,
            lines: line_count(text),
        })
    }

    /// The `some` record: at least one task stalled.
    #[must_use]
    pub const fn some(self) -> PsiStall {
        self.some
    }

    /// The `full` record (all tasks stalled), absent for the CPU
    /// resource.
    #[must_use]
    pub const fn full(self) -> Option<PsiStall> {
        self.full
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// Read and parse one pressure resource.
    ///
    /// # Errors
    ///
    /// Returns [`PerfError`] when the file cannot be read or does not
    /// parse.
    pub fn read(resource: PressureResource) -> Result<Self, PerfError> {
        Self::read_from(Path::new(resource.path()))
    }

    /// Read and parse `path` as a pressure file.
    ///
    /// # Errors
    ///
    /// Returns [`PerfError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, PerfError> {
        Ok(Self::parse(&std::fs::read_to_string(path)?)?)
    }
}

impl PerfReadings for Psi {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::PressureStall, self.some.total_us);
    }
}

/// The pressure resources `/proc/pressure` exposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PressureResource {
    /// CPU pressure (`some` only).
    Cpu,
    /// Memory pressure (`some` and `full`).
    Memory,
    /// IO pressure (`some` and `full`).
    Io,
}

impl PressureResource {
    /// Every resource, in declaration order.
    pub const ALL: [Self; 3] = [Self::Cpu, Self::Memory, Self::Io];

    /// The procfs path for this resource.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Cpu => path::PRESSURE_CPU,
            Self::Memory => path::PRESSURE_MEMORY,
            Self::Io => path::PRESSURE_IO,
        }
    }

    /// Stable lowercase name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Io => "io",
        }
    }
}

/// CPU throttling from a cgroup's `cpu.stat` (P-7).
///
/// `nr_periods` is the number of enforcement periods, `nr_throttled` the
/// periods where the group was throttled, and `throttled_usec` the total
/// throttled time in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CgroupThrottle {
    nr_periods: u64,
    nr_throttled: u64,
    throttled_usec: u64,
    lines: u32,
}

impl CgroupThrottle {
    /// Parse a cgroup v2 `cpu.stat` file.
    ///
    /// Only the three throttling keys are read; `usage_usec`, `user_usec`,
    /// and `system_usec` are ignored. The first occurrence of a key wins.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when a throttling key is absent,
    /// and [`ParseError::Invalid`], [`ParseError::Negative`], or
    /// [`ParseError::Overflow`] when a present value is not a `u64`.
    pub fn parse_cpu_stat(text: &str) -> Result<Self, ParseError> {
        let mut periods: Option<u64> = None;
        let mut throttled: Option<u64> = None;
        let mut usec: Option<u64> = None;
        for line in text.lines() {
            let mut tokens = line.split_whitespace();
            let Some(key) = tokens.next() else {
                continue;
            };
            let (field, slot) = match key {
                "nr_periods" => ("nr_periods", &mut periods),
                "nr_throttled" => ("nr_throttled", &mut throttled),
                "throttled_usec" => ("throttled_usec", &mut usec),
                _ => continue,
            };
            if slot.is_some() {
                continue;
            }
            let raw = tokens.next().ok_or(ParseError::Missing(field))?;
            *slot = Some(parse_u64(field, raw)?);
        }
        Ok(Self {
            nr_periods: periods.ok_or(ParseError::Missing("nr_periods"))?,
            nr_throttled: throttled.ok_or(ParseError::Missing("nr_throttled"))?,
            throttled_usec: usec.ok_or(ParseError::Missing("throttled_usec"))?,
            lines: line_count(text),
        })
    }

    /// Enforcement periods observed (`nr_periods`).
    #[must_use]
    pub const fn nr_periods(self) -> u64 {
        self.nr_periods
    }

    /// Periods in which the group was throttled (`nr_throttled`).
    #[must_use]
    pub const fn nr_throttled(self) -> u64 {
        self.nr_throttled
    }

    /// Total throttled time in microseconds (`throttled_usec`).
    #[must_use]
    pub const fn throttled_usec(self) -> u64 {
        self.throttled_usec
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.lines
    }

    /// The fraction of periods that were throttled, or `None` when no
    /// period elapsed (L-1: zero denominator).
    #[must_use]
    pub fn throttled_ratio(self) -> Option<f64> {
        if self.nr_periods == 0 {
            return None;
        }
        Some(self.nr_throttled as f64 / self.nr_periods as f64)
    }

    /// Read and parse [`path::CGROUP_CPU_STAT`] for the current cgroup.
    ///
    /// # Errors
    ///
    /// Returns [`PerfError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, PerfError> {
        Self::read_from(Path::new(path::CGROUP_CPU_STAT))
    }

    /// Read and parse `path` as a `cpu.stat` file.
    ///
    /// # Errors
    ///
    /// Returns [`PerfError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, PerfError> {
        Ok(Self::parse_cpu_stat(&std::fs::read_to_string(path)?)?)
    }
}

impl PerfReadings for CgroupThrottle {
    fn record(self, snapshot: &mut CounterSnapshot) {
        let _ = snapshot.set(CounterKind::CpuThrottled, self.nr_throttled);
    }
}

/// The kernel's softirq vector names.
///
/// The ten names current kernels print are typed variants; a name this
/// crate does not know is kept verbatim in [`SoftirqName::Other`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SoftirqName {
    /// High-priority tasklets.
    Hi,
    /// Timer wheel.
    Timer,
    /// Network transmit.
    NetTx,
    /// Network receive.
    NetRx,
    /// Block IO completion.
    Block,
    /// Polled interrupt IO.
    IrqPoll,
    /// Regular tasklets.
    Tasklet,
    /// Scheduler.
    Sched,
    /// High-resolution timers.
    Hrtimer,
    /// RCU callbacks.
    Rcu,
    /// Any name this version does not know.
    Other(String),
}

impl SoftirqName {
    /// Classify a `/proc/softirqs` row name.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name {
            "HI" => Self::Hi,
            "TIMER" => Self::Timer,
            "NET_TX" => Self::NetTx,
            "NET_RX" => Self::NetRx,
            "BLOCK" => Self::Block,
            "IRQ_POLL" => Self::IrqPoll,
            "TASKLET" => Self::Tasklet,
            "SCHED" => Self::Sched,
            "HRTIMER" => Self::Hrtimer,
            "RCU" => Self::Rcu,
            other => Self::Other(other.to_string()),
        }
    }

    /// The name as printed by the kernel.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Hi => "HI",
            Self::Timer => "TIMER",
            Self::NetTx => "NET_TX",
            Self::NetRx => "NET_RX",
            Self::Block => "BLOCK",
            Self::IrqPoll => "IRQ_POLL",
            Self::Tasklet => "TASKLET",
            Self::Sched => "SCHED",
            Self::Hrtimer => "HRTIMER",
            Self::Rcu => "RCU",
            Self::Other(name) => name,
        }
    }
}

impl fmt::Display for SoftirqName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One `/proc/softirqs` row: a vector name and its per-CPU counts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SoftirqRow {
    name: SoftirqName,
    counts: Vec<u64>,
}

impl SoftirqRow {
    /// The vector name.
    #[must_use]
    pub fn name(&self) -> &SoftirqName {
        &self.name
    }

    /// Per-CPU counts, in header CPU order.
    #[must_use]
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }

    /// The count for `cpu`, or `None` when out of range.
    #[must_use]
    pub fn count(&self, cpu: usize) -> Option<u64> {
        self.counts.get(cpu).copied()
    }

    /// Total across CPUs, saturating at `u64::MAX`.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.counts
            .iter()
            .fold(0u64, |sum, count| sum.saturating_add(*count))
    }
}

/// Per-CPU softirq counts from `/proc/softirqs` (P-5).
///
/// Every row carries one count per CPU named in the header.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Softirqs {
    cpus: usize,
    rows: Vec<SoftirqRow>,
    lines: u32,
}

impl Softirqs {
    /// Parse a `/proc/softirqs` file.
    ///
    /// The first `CPU...` header line fixes the CPU count; every following
    /// `NAME:` row must carry exactly that many counts. Rows before the
    /// header are ignored, and duplicate names are kept in file order.
    ///
    /// # Errors
    ///
    /// Returns [`ParseError::Missing`] when there is no header, and
    /// [`ParseError::Invalid`] when a header token is not a CPU name, a
    /// count is not a `u64`, or a row has the wrong number of counts.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut cpus: Option<usize> = None;
        let mut rows = Vec::new();
        for line in text.lines() {
            let mut tokens = line.split_whitespace();
            let Some(first) = tokens.next() else {
                continue;
            };
            if first.starts_with("CPU") {
                if cpus.is_none() {
                    let mut count = 1usize;
                    for token in tokens {
                        if !token.starts_with("CPU") {
                            return Err(ParseError::Invalid("header"));
                        }
                        count = count.saturating_add(1);
                    }
                    cpus = Some(count);
                }
                continue;
            }
            let Some(name) = first.strip_suffix(':') else {
                continue;
            };
            let Some(cpus) = cpus else {
                continue;
            };
            let mut counts = Vec::new();
            for token in tokens {
                counts.push(parse_u64("softirq", token)?);
            }
            if counts.len() != cpus {
                return Err(ParseError::Invalid("softirq"));
            }
            rows.push(SoftirqRow {
                name: SoftirqName::from_name(name),
                counts,
            });
        }
        Ok(Self {
            cpus: cpus.ok_or(ParseError::Missing("header"))?,
            rows,
            lines: line_count(text),
        })
    }

    /// CPUs named in the header.
    #[must_use]
    pub const fn cpus(&self) -> usize {
        self.cpus
    }

    /// Rows in file order.
    #[must_use]
    pub fn rows(&self) -> &[SoftirqRow] {
        &self.rows
    }

    /// The first row named `name`.
    #[must_use]
    pub fn row(&self, name: &str) -> Option<&SoftirqRow> {
        self.rows.iter().find(|row| row.name.as_str() == name)
    }

    /// The total of the first row named `name` across CPUs.
    #[must_use]
    pub fn total(&self, name: &str) -> Option<u64> {
        self.row(name).map(SoftirqRow::total)
    }

    /// Source lines the value was parsed from (L-4).
    #[must_use]
    pub const fn lines(&self) -> u32 {
        self.lines
    }

    /// Read and parse [`path::SOFTIRQS`].
    ///
    /// # Errors
    ///
    /// Returns [`PerfError`] when the file cannot be read or does not
    /// parse.
    pub fn read() -> Result<Self, PerfError> {
        Self::read_from(Path::new(path::SOFTIRQS))
    }

    /// Read and parse `path` as a softirqs file.
    ///
    /// # Errors
    ///
    /// Returns [`PerfError`] when the file cannot be read or does not
    /// parse.
    pub fn read_from(path: &Path) -> Result<Self, PerfError> {
        Ok(Self::parse(&std::fs::read_to_string(path)?)?)
    }
}

/// Microarchitectural counter values for one measurement window.
///
/// This is the typed value a permitted perf provider fills: the
/// `perf_event_open` syscall wrapper itself is out of scope here because
/// it needs unsafe code. A decrease between two values is a counter reset
/// (restart), not a wrap, because perf counters are read into `u64` and a
/// reset is the only ordinary decrease; [`PerfCounters::since`] returns
/// `None` rather than guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct PerfCounters {
    instructions: u64,
    cycles: u64,
    cache_references: u64,
    cache_misses: u64,
    dtlb_misses: u64,
}

impl PerfCounters {
    /// Construct a counter set from its five values.
    #[must_use]
    pub const fn new(
        instructions: u64,
        cycles: u64,
        cache_references: u64,
        cache_misses: u64,
        dtlb_misses: u64,
    ) -> Self {
        Self {
            instructions,
            cycles,
            cache_references,
            cache_misses,
            dtlb_misses,
        }
    }

    /// Retired instructions.
    #[must_use]
    pub const fn instructions(self) -> u64 {
        self.instructions
    }

    /// Core cycles.
    #[must_use]
    pub const fn cycles(self) -> u64 {
        self.cycles
    }

    /// Last-level cache references.
    #[must_use]
    pub const fn cache_references(self) -> u64 {
        self.cache_references
    }

    /// Last-level cache misses.
    #[must_use]
    pub const fn cache_misses(self) -> u64 {
        self.cache_misses
    }

    /// Data TLB misses.
    #[must_use]
    pub const fn dtlb_misses(self) -> u64 {
        self.dtlb_misses
    }

    /// Instructions per cycle (P-1), or `None` when no cycle elapsed
    /// (L-1: zero denominator).
    #[must_use]
    pub fn ipc(self) -> Option<f64> {
        ratio(self.instructions, self.cycles)
    }

    /// Misses per kilo-instruction (P-1), or `None` when no instruction
    /// retired (L-1: zero denominator).
    #[must_use]
    pub fn mpki(self, misses: u64) -> Option<f64> {
        per_kilo(misses, self.instructions)
    }

    /// Last-level cache misses per kilo-instruction (P-3).
    #[must_use]
    pub fn llc_mpki(self) -> Option<f64> {
        self.mpki(self.cache_misses)
    }

    /// Data TLB misses per kilo-instruction (P-3).
    #[must_use]
    pub fn dtlb_mpki(self) -> Option<f64> {
        self.mpki(self.dtlb_misses)
    }

    /// Last-level cache miss rate, or `None` when there were no cache
    /// references (L-1: zero denominator).
    #[must_use]
    pub fn cache_miss_rate(self) -> Option<f64> {
        ratio(self.cache_misses, self.cache_references)
    }

    /// The per-counter difference from an earlier value.
    ///
    /// Returns `None` when any counter decreased: that is a reset, and the
    /// caller must start a new baseline instead of receiving a guessed
    /// wrap or restart delta (L-9). Ordinary interval arithmetic then goes
    /// through `rt-counters` when a [`CounterKind`] exists.
    #[must_use]
    pub fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            instructions: self.instructions.checked_sub(earlier.instructions)?,
            cycles: self.cycles.checked_sub(earlier.cycles)?,
            cache_references: self
                .cache_references
                .checked_sub(earlier.cache_references)?,
            cache_misses: self.cache_misses.checked_sub(earlier.cache_misses)?,
            dtlb_misses: self.dtlb_misses.checked_sub(earlier.dtlb_misses)?,
        })
    }
}

/// Branch counter values for one measurement window.
///
/// The two counters are the perf events `branch-instructions` (retired
/// branch instructions) and `branch-misses` (mispredicted branches).
/// Like [`PerfCounters`], this is the typed value a permitted perf
/// provider fills: the `perf_event_open` wrapper itself is out of scope
/// because it needs unsafe code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct BranchCounters {
    branches: u64,
    branch_misses: u64,
}

impl BranchCounters {
    /// Construct a branch counter set from its two values.
    #[must_use]
    pub const fn new(branches: u64, branch_misses: u64) -> Self {
        Self {
            branches,
            branch_misses,
        }
    }

    /// Retired branch instructions (`branch-instructions`).
    #[must_use]
    pub const fn branches(self) -> u64 {
        self.branches
    }

    /// Mispredicted branches (`branch-misses`).
    #[must_use]
    pub const fn branch_misses(self) -> u64 {
        self.branch_misses
    }

    /// The mispredicted share of retired branches, or `None` when no
    /// branch retired (L-1: zero denominator).
    #[must_use]
    pub fn branch_miss_rate(self) -> Option<f64> {
        ratio(self.branch_misses, self.branches)
    }

    /// Branch mispredicts per kilo-instruction, or `None` when no
    /// instruction retired (L-1: zero denominator).
    #[must_use]
    pub fn mpki(self, instructions: u64) -> Option<f64> {
        per_kilo(self.branch_misses, instructions)
    }

    /// The per-counter difference from an earlier value.
    ///
    /// Returns `None` when either counter decreased: that is a reset,
    /// and the caller must start a new baseline instead of receiving a
    /// guessed wrap or restart delta (L-9).
    #[must_use]
    pub fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            branches: self.branches.checked_sub(earlier.branches)?,
            branch_misses: self.branch_misses.checked_sub(earlier.branch_misses)?,
        })
    }
}

/// Memory traffic and cache miss counters for one measurement window.
///
/// `l1d_accesses` and `l1d_misses` are the level-1 data cache access and
/// miss counts (the perf events `mem_load_retired.l1_hit` plus
/// `mem_load_retired.l1_miss`, or `mem_inst_retired.all_loads`, and
/// `mem_load_retired.l1_miss`); `llc_misses` is the last-level cache miss
/// count (`mem_load_retired.l3_miss` or
/// `offcore_response.demand_data_rd.l3_miss`); and `dram_read_bytes` /
/// `dram_write_bytes` are the memory traffic the uncore memory
/// controllers report (their CAS counts times the cache line size). Like
/// [`PerfCounters`], this is the typed value a permitted perf provider
/// fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MemBandwidth {
    l1d_accesses: u64,
    l1d_misses: u64,
    llc_misses: u64,
    dram_read_bytes: u64,
    dram_write_bytes: u64,
}

impl MemBandwidth {
    /// Construct a memory counter set from its five values.
    #[must_use]
    pub const fn new(
        l1d_accesses: u64,
        l1d_misses: u64,
        llc_misses: u64,
        dram_read_bytes: u64,
        dram_write_bytes: u64,
    ) -> Self {
        Self {
            l1d_accesses,
            l1d_misses,
            llc_misses,
            dram_read_bytes,
            dram_write_bytes,
        }
    }

    /// Level-1 data cache accesses.
    #[must_use]
    pub const fn l1d_accesses(self) -> u64 {
        self.l1d_accesses
    }

    /// Level-1 data cache misses.
    #[must_use]
    pub const fn l1d_misses(self) -> u64 {
        self.l1d_misses
    }

    /// Last-level cache misses.
    #[must_use]
    pub const fn llc_misses(self) -> u64 {
        self.llc_misses
    }

    /// DRAM bytes read.
    #[must_use]
    pub const fn dram_read_bytes(self) -> u64 {
        self.dram_read_bytes
    }

    /// DRAM bytes written.
    #[must_use]
    pub const fn dram_write_bytes(self) -> u64 {
        self.dram_write_bytes
    }

    /// Total DRAM traffic in bytes (read plus write), exactly: two `u64`
    /// counters can exceed `u64::MAX`, so the sum is `u128`.
    #[must_use]
    pub fn dram_bytes(self) -> u128 {
        u128::from(self.dram_read_bytes).saturating_add(u128::from(self.dram_write_bytes))
    }

    /// DRAM traffic per nanosecond (numerically GB/s) over an
    /// `elapsed_ns` window, or `None` when the window is empty (L-1:
    /// zero denominator).
    #[must_use]
    pub fn bandwidth_per_ns(self, elapsed_ns: u64) -> Option<f64> {
        ratio(self.dram_bytes(), elapsed_ns)
    }

    /// The cascading cache miss rates: the L1 miss rate among L1
    /// accesses, then the LLC miss rate among L1 misses.
    ///
    /// Each ratio is independently `None` at its zero denominator (L-1):
    /// no access leaves the L1 rate undefined, and no L1 miss leaves the
    /// LLC rate undefined.
    #[must_use]
    pub fn miss_hierarchy_rates(self) -> (Option<f64>, Option<f64>) {
        (
            ratio(self.l1d_misses, self.l1d_accesses),
            ratio(self.llc_misses, self.l1d_misses),
        )
    }

    /// The per-counter difference from an earlier value.
    ///
    /// Returns `None` when any counter decreased: that is a reset, and
    /// the caller must start a new baseline instead of receiving a
    /// guessed wrap or restart delta (L-9).
    #[must_use]
    pub fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            l1d_accesses: self.l1d_accesses.checked_sub(earlier.l1d_accesses)?,
            l1d_misses: self.l1d_misses.checked_sub(earlier.l1d_misses)?,
            llc_misses: self.llc_misses.checked_sub(earlier.llc_misses)?,
            dram_read_bytes: self.dram_read_bytes.checked_sub(earlier.dram_read_bytes)?,
            dram_write_bytes: self
                .dram_write_bytes
                .checked_sub(earlier.dram_write_bytes)?,
        })
    }
}

/// The four level-1 TMAM classes (P-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TmamClass {
    /// Retiring: useful work.
    Retiring,
    /// Bad speculation: mispredicted or machine-cleared work.
    BadSpeculation,
    /// Frontend bound: fetch, decode, or delivery limits.
    FrontendBound,
    /// Backend bound: execution, memory, or core limits.
    BackendBound,
}

impl TmamClass {
    /// Every class, in tie-break order.
    pub const ALL: [Self; 4] = [
        Self::Retiring,
        Self::BadSpeculation,
        Self::FrontendBound,
        Self::BackendBound,
    ];

    /// Stable lowercase name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Retiring => "retiring",
            Self::BadSpeculation => "bad-speculation",
            Self::FrontendBound => "frontend-bound",
            Self::BackendBound => "backend-bound",
        }
    }

    /// Catalog capability id this class serves.
    #[must_use]
    pub const fn catalog(self) -> &'static str {
        "P-2"
    }
}

/// The four level-1 topdown slots counters (P-2).
///
/// Each field is a slot count: the number of issue slots attributed to the
/// class. `total` is their sum, so the class fractions always partition
/// the observed slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct TopdownSlots {
    retiring: u64,
    bad_speculation: u64,
    frontend_bound: u64,
    backend_bound: u64,
}

impl TopdownSlots {
    /// Construct the slot set from its four counters.
    #[must_use]
    pub const fn new(
        retiring: u64,
        bad_speculation: u64,
        frontend_bound: u64,
        backend_bound: u64,
    ) -> Self {
        Self {
            retiring,
            bad_speculation,
            frontend_bound,
            backend_bound,
        }
    }

    /// The slots attributed to `class`.
    #[must_use]
    pub const fn count(self, class: TmamClass) -> u64 {
        match class {
            TmamClass::Retiring => self.retiring,
            TmamClass::BadSpeculation => self.bad_speculation,
            TmamClass::FrontendBound => self.frontend_bound,
            TmamClass::BackendBound => self.backend_bound,
        }
    }

    /// Total observed slots, exactly: four `u64` counters can exceed
    /// `u64::MAX`, so the sum is `u128`. It is the fraction denominator.
    #[must_use]
    pub fn total(self) -> u128 {
        u128::from(self.retiring)
            .saturating_add(u128::from(self.bad_speculation))
            .saturating_add(u128::from(self.frontend_bound))
            .saturating_add(u128::from(self.backend_bound))
    }

    /// The dominant class, or `None` when no slot was observed (L-1:
    /// zero denominator).
    ///
    /// Ties resolve to the earlier class in [`TmamClass::ALL`] order, so
    /// the answer is deterministic.
    #[must_use]
    pub fn classify(self) -> Option<TmamClass> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        let mut best = TmamClass::Retiring;
        for class in TmamClass::ALL {
            if self.count(class) > self.count(best) {
                best = class;
            }
        }
        Some(best)
    }

    /// The fraction of slots attributed to `class` in `0..=1`, or `None`
    /// when no slot was observed (L-1: zero denominator).
    #[must_use]
    pub fn fraction(self, class: TmamClass) -> Option<f64> {
        let total = self.total();
        if total == 0 {
            return None;
        }
        Some(self.count(class) as f64 / total as f64)
    }

    /// Branch-mispredict share of the bad-speculation slots.
    ///
    /// Bad speculation is branch mispredicts plus machine clears; with
    /// the `branch-misses` count from [`BranchCounters`], this ratio
    /// attributes the class to mispredicts (near or above 1) versus
    /// clears (well below 1). It is not clamped, because a mispredict
    /// that costs more than one slot can exceed 1 and clamping would
    /// hide that. It is `None` when no bad-speculation slot was observed
    /// (L-1: zero denominator).
    #[must_use]
    pub fn mispredict_share(self, branches: BranchCounters) -> Option<f64> {
        ratio(branches.branch_misses(), self.bad_speculation)
    }
}

/// Count source lines, saturating at `u32::MAX` (L-4).
fn line_count(text: &str) -> u32 {
    u32::try_from(text.lines().count()).unwrap_or(u32::MAX)
}

/// `numerator / denominator`, or `None` at a zero denominator (L-1).
fn ratio(numerator: impl Into<u128>, denominator: impl Into<u128>) -> Option<f64> {
    let denominator = denominator.into();
    if denominator == 0 {
        return None;
    }
    Some(numerator.into() as f64 / denominator as f64)
}

/// `value` per kilo of `base`, or `None` at a zero base (L-1).
fn per_kilo(value: u64, base: u64) -> Option<f64> {
    if base == 0 {
        return None;
    }
    Some(value as f64 / base as f64 * 1000.0)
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

/// Parse a decimal number with at most two fraction digits into hundredths
/// (L-1: the kernel's `avg` format is fixed-point).
fn parse_hundredths(field: &'static str, raw: &str) -> Result<u32, ParseError> {
    if raw.starts_with('-') {
        return Err(ParseError::Negative(field));
    }
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    let whole = parse_u64(field, whole)?;
    if fraction.len() > 2 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ParseError::Invalid(field));
    }
    let fraction = if fraction.is_empty() {
        0
    } else {
        let value = parse_u64(field, fraction)?;
        if fraction.len() == 2 {
            value
        } else {
            value * 10
        }
    };
    let hundredths = whole
        .checked_mul(100)
        .and_then(|scaled| scaled.checked_add(fraction))
        .ok_or(ParseError::Overflow(field))?;
    u32::try_from(hundredths).map_err(|_| ParseError::Overflow(field))
}
