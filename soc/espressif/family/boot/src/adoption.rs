//! Adoption of an already initialized platform, without cold boot or a
//! platform-runtime dependency. Isolated verifier sessions use this same API.

/// Accept only the mapping the staged entry proves is already in use.
/// The board implementation performs no reset, remap or clock programming.
/// This contract belongs to platform-layout, not to the staged runtime.
pub fn adopt_mapping<
    B: oer_soc_espressif_family_contracts_layout::handoff::AdoptsBootstrapMapping,
>(
    board: B,
    proof: &oer_soc_espressif_family_contracts_layout::handoff::StageTwoHandoff,
) -> B::Mapping {
    board.adopt(proof)
}

/// The rate of the clock driving the CPU, in hertz: nonzero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuHz(core::num::NonZeroU32);

impl CpuHz {
    /// A rate, or `None` for zero.
    pub const fn new(hz: u32) -> Option<Self> {
        match core::num::NonZeroU32::new(hz) {
            Some(hz) => Some(Self(hz)),
            None => None,
        }
    }

    /// The rate in hertz.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// Read-only observation of the clock already driving the CPU: an integer
/// rate, or what makes it one no settle can be counted on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuRate {
    /// An integer divider of a root of known rate.
    Integer(CpuHz),
    /// A clock no settle can be counted on.
    Unsupported(UnsupportedCpuClock),
}

/// Why the CPU's clock is one no settle can be counted on: the adoption's
/// one failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnsupportedCpuClock {
    /// The root, or the root and its dividers, give no known rate; the
    /// divider is then not read.
    UnknownRate,
    /// A root of known rate under a fractional divider.
    FractionalDivider,
}

impl UnsupportedCpuClock {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::UnknownRate => "cpu-clock-rate-unknown",
            Self::FractionalDivider => "cpu-clock-fractional",
        }
    }
}

/// The owner of the CPU clock's words: adoption reads it and hands it on to
/// the port's output, where it rests as the words' one writer.
pub trait CpuClock {
    /// Read the CPU clock once; no clock register is written.
    fn sample(&self) -> CpuRate;
}

/// The adopted rate, the value the settle counter is made from, or why the
/// clock is one no settle can be counted on.
///
/// # Errors
/// [`UnsupportedCpuClock`] for a clock of no known rate or a fractional
/// divider.
pub fn adopt_cpu_clock<C: CpuClock>(clock: &C) -> Result<CpuHz, UnsupportedCpuClock> {
    match clock.sample() {
        CpuRate::Integer(hz) => Ok(hz),
        CpuRate::Unsupported(unsupported) => Err(unsupported),
    }
}

/// Hardware adapters supplied by the chip. Each method transfers its exact
/// affine owners; this driver owns the order, including the watchdog window.
pub trait Port: Sized {
    type CpuClock: CpuClock;
    type Console;
    type CoreControl;
    type Debug;
    type Resources;
    /// The watchdogs as the reset's claim splits them, not yet written.
    type Watchdogs;
    /// The watchdogs as the arming step gives them.
    type ArmedWatchdogs;
    type Output;

    fn install_console(console: Self::Console) -> Result<(), InitError>;
    fn install_core_control(core: Self::CoreControl) -> Result<(), InitError>;
    fn publish_debug_status(debug: Self::Debug) -> Result<(), InitError>;
    /// Publish the interrupt observers/configuration and assemble the remaining
    /// owners after watchdog arming, the CPU clock's owner among them, at
    /// rest. No cold-start register owner is returned.
    fn finish(
        resources: Self::Resources,
        watchdogs: Self::ArmedWatchdogs,
        cpu: CpuHz,
        cpu_clock: Self::CpuClock,
    ) -> Self::Output;
}

/// The reset claim's unstarted owners. No ready runtime is contained here.
#[must_use = "the adoption driver consumes the unstarted owners"]
pub struct Owners<P: Port> {
    pub cpu_clock: P::CpuClock,
    pub console: P::Console,
    pub core_control: P::CoreControl,
    pub debug: P::Debug,
    pub watchdogs: P::Watchdogs,
    pub resources: P::Resources,
}

/// Why adoption could not install the image's platform owners.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitError {
    ConsoleInstalled,
    CoreControlInstalled,
    DebugStatusPublished,
    /// The CPU clock is one no settle can be counted on.
    CpuClock(UnsupportedCpuClock),
}

impl InitError {
    /// Stable diagnostic spelling; images retain their existing report format.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::ConsoleInstalled => "console-installed",
            Self::CoreControlInstalled => "core-control-installed",
            Self::DebugStatusPublished => "debug-status-published",
            Self::CpuClock(unsupported) => unsupported.reason(),
        }
    }
}

/// Adopt existing clocks and install runtime owners in the original order:
/// the CPU clock's sample, the console, the core control and the debug
/// status, then `arm_watchdogs`, the chip's arming step, then the port's
/// finish. This neither resets/remaps PSRAM nor starts a second cold boot.
/// The output is hardware for a session or a staged runner, not a staged
/// `Runtime`. A refusal before the arming leaves the watchdogs unwritten.
pub fn initialize<P: Port>(
    owners: Owners<P>,
    arm_watchdogs: impl FnOnce(P::Watchdogs) -> P::ArmedWatchdogs,
) -> Result<P::Output, InitError> {
    let Owners {
        cpu_clock,
        console,
        core_control,
        debug,
        watchdogs,
        resources,
    } = owners;
    let cpu = adopt_cpu_clock(&cpu_clock).map_err(InitError::CpuClock)?;
    P::install_console(console)?;
    P::install_core_control(core_control)?;
    P::publish_debug_status(debug)?;
    let watchdogs = arm_watchdogs(watchdogs);
    Ok(P::finish(resources, watchdogs, cpu, cpu_clock))
}

#[cfg(test)]
mod tests;
