//! The owner of Wi-Fi's words, and the life of the timers in them.

use oer_portable_machine_mmio::{At, Instance, On, Placement, Shut, StandsByStates, StandsOn};

use crate::registers::{WifiWords, clocks};

/// Wi-Fi's words of `MODEM_PWR` but its interrupt bank's, shut as long as their clock is not shown
/// ([`Self::opened`]). The MAC's three timers lie in them, outside the reset of the MAC's block: they are stopped as
/// the MAC halts, and as the words of a MAC that may run them are let go.
///
/// No operation is had of them without the clock's proof:
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_modem_pwr_block::{TimersMayRun, WifiPowerWords, registers::clocks};
/// use oer_portable_machine_mmio::StandsOn;
/// fn unclocked<P: StandsOn<clocks::Wifi, TimersMayRun>>(words: &mut WifiPowerWords<P>) {
///     words.stop_station_tbtt();
/// }
/// ```
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiPowerWords<P: StandsOn<clocks::Wifi, TimersMayRun>> {
    words: Shut<WifiWords<P>, clocks::Wifi>,
    /// Whether they may run.
    timers: Timers,
}

/// The MAC's three timers as their words' owner knows them: the station's TSF, its TBTT and the
/// access point's TSF.
enum Timers {
    /// None runs: the MAC's core is not open.
    Stopped,
    /// Each runs or not, as the open MAC's users started it.
    MayRun(TimersMayRun),
}

/// The state in which the timers may run, which lies in their words' owner alone. It shows that the words have their
/// clock: it is entered with the clock on ([`WifiPowerWords::open_timers`]), by a proof of which its chip says that the
/// clock stays on for as long as the states behind it are ([`StandsByStates`]).
///
/// ```compile_fail,E0423
/// use oer_ip_espressif_modem_pwr_block::TimersMayRun;
/// let _made = TimersMayRun(());
/// ```
pub struct TimersMayRun(());

impl<I: Instance> StandsOn<clocks::Wifi, TimersMayRun> for At<I> {}

impl<P: StandsOn<clocks::Wifi, TimersMayRun>> WifiPowerWords<P> {
    /// Own the words, the timers stopped. No MMIO.
    pub const fn new(words: Shut<WifiWords<P>, clocks::Wifi>) -> Self {
        Self {
            words,
            timers: Timers::Stopped,
        }
    }

    /// The words for as long as the clock that `clocks` shows is on.
    pub fn opened<'c, C>(&'c mut self, clocks: &'c C) -> WifiWords<On<'c, P>>
    where
        P: StandsOn<clocks::Wifi, C>,
    {
        self.words.opened(clocks)
    }

    /// Its MAC's core opens, the clock on as `clocks` shows: the timers may run from here.
    pub fn open_timers<C>(&mut self, _clocks: &C)
    where
        P: StandsByStates<clocks::Wifi, C>,
    {
        self.timers = Timers::MayRun(TimersMayRun(()));
    }

    /// Stop the three timers, if they may run.
    pub fn stop_timers(&mut self) {
        match &self.timers {
            Timers::MayRun(running) => self.words.opened(running).stop_timers(),
            Timers::Stopped => {}
        }
        self.timers = Timers::Stopped;
    }
}

impl<P: Placement> WifiWords<P> {
    /// Stop the three timers, whichever runs: the station's TBTT, its TSF, the access point's TSF.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_tsf.o]`: `hal_disable_sta_tbtt`,
    /// `hal_disable_sta_tsf`, `hal_disable_softap_tsf`.
    fn stop_timers(&mut self) {
        self.stop_station_tbtt();
        self.stop_station_tsf();
        self.stop_softap_tsf();
    }
}

/// The words of an open MAC let go take its timers down: the reset of the MAC's block does not reach
/// them. Of a MAC that is not open, whose words may lie behind a closed clock, nothing is written.
impl<P: StandsOn<clocks::Wifi, TimersMayRun>> Drop for WifiPowerWords<P> {
    fn drop(&mut self) {
        self.stop_timers();
    }
}
