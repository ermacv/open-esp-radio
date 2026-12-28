//! The owner of Wi-Fi's words, and the life of the timers in them.

use oer_portable_machine_mmio::Placement;

use crate::registers::WifiWords;

/// Wi-Fi's words of `MODEM_PWR` but its interrupt bank's. The MAC's three timers lie in
/// them, outside the reset of the MAC's block: they are stopped as the MAC halts, and as the
/// words of a MAC that may run them are let go.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiPowerWords<P: Placement> {
    pub(crate) words: WifiWords<P>,
    /// Whether they may run.
    timers: Timers,
}

/// The MAC's three timers as their words' owner knows them: the station's TSF, its TBTT and the
/// access point's TSF.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Timers {
    /// None runs: the MAC's core is not open.
    Stopped,
    /// Each runs or not, as the open MAC's users started it.
    MayRun,
}

impl<P: Placement> WifiPowerWords<P> {
    /// Own the words, the timers stopped. No MMIO.
    pub const fn new(words: WifiWords<P>) -> Self {
        Self {
            words,
            timers: Timers::Stopped,
        }
    }

    /// Its MAC's core opens: the timers may run from here.
    pub const fn open_timers(&mut self) {
        self.timers = Timers::MayRun;
    }

    /// Stop the three timers, whichever runs: the station's TBTT, its TSF, the access point's TSF.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_tsf.o]`: `hal_disable_sta_tbtt`,
    /// `hal_disable_sta_tsf`, `hal_disable_softap_tsf`.
    pub fn stop_timers(&mut self) {
        self.stop_station_tbtt();
        self.stop_station_tsf();
        self.stop_softap_tsf();
        self.timers = Timers::Stopped;
    }
}

/// The words of an open MAC let go take its timers down: the reset of the MAC's block does not reach
/// them. Of a MAC that is not open, whose words may lie behind a closed clock, nothing is written.
impl<P: Placement> Drop for WifiPowerWords<P> {
    fn drop(&mut self) {
        match self.timers {
            Timers::MayRun => self.stop_timers(),
            Timers::Stopped => {}
        }
    }
}
