//! Adoption of an already initialized platform, without cold boot or a
//! platform-runtime dependency. Isolated verifier sessions use this same API.

/// Hardware adapters supplied by the chip. Each method transfers its exact
/// affine owners; this driver owns the order. A watchdog is armed at each step: the
/// bootstrap's, which it handed over fed, until the runtime's own is.
pub trait Port: Sized {
    type Console;
    type CoreControl;
    /// The cores' owner, which the installation of the core control makes.
    type Cores;
    type Debug;
    type Resources;
    /// The watchdogs as the reset's claim splits them, not yet written.
    type Watchdogs;
    /// The watchdogs as the arming step gives them.
    type ArmedWatchdogs;
    type Output;

    fn install_core_control(core: Self::CoreControl) -> Self::Cores;
    fn publish_debug_status(debug: Self::Debug);
    /// Publish the interrupt observers/configuration and assemble the remaining
    /// owners after watchdog arming. No cold-start register owner is returned.
    /// The console comes through as it was split: who prints is lent it from the output.
    fn finish(
        console: Self::Console,
        resources: Self::Resources,
        cores: Self::Cores,
        watchdogs: Self::ArmedWatchdogs,
    ) -> Self::Output;
}

/// The reset claim's unstarted owners. No ready runtime is contained here.
#[must_use = "the adoption driver consumes the unstarted owners"]
pub struct Owners<P: Port> {
    pub console: P::Console,
    pub core_control: P::CoreControl,
    pub debug: P::Debug,
    pub watchdogs: P::Watchdogs,
    pub resources: P::Resources,
}

/// The bootstrap left no rate of the slow clock that a watchdog's hold can be counted at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoSlowClock;

/// Adopt existing clocks and install runtime owners: the core control, then
/// `arm_watchdogs`, the chip's arming step, then
/// the debug status, then the port's finish. This neither resets/remaps PSRAM nor
/// starts a second cold boot. The output is hardware for a session or a staged runner,
/// not a staged `Runtime`.
///
/// # Errors
/// [`NoSlowClock`]. The chip can be reset by then, and the bootstrap's watchdog is armed, so a
/// refusal never ends in a halt.
pub fn initialize<P: Port>(
    owners: Owners<P>,
    arm_watchdogs: impl FnOnce(P::Watchdogs) -> Result<P::ArmedWatchdogs, NoSlowClock>,
) -> Result<P::Output, NoSlowClock> {
    let Owners {
        console,
        core_control,
        debug,
        watchdogs,
        resources,
    } = owners;
    // First what a refusal below needs: the words its fatal path resets the chip with,
    // and then a watchdog that does it where they do not.
    let cores = P::install_core_control(core_control);
    let watchdogs = arm_watchdogs(watchdogs)?;
    P::publish_debug_status(debug);
    Ok(P::finish(console, resources, cores, watchdogs))
}

#[cfg(test)]
mod tests;
