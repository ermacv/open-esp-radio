//! What the port's life stands on: the one signal that it needs a stop, and the rights that say
//! where the radio is.
//!
//! - [`Needs`] joins those that ask for a stop (the ring's server, the transmit device, the
//!   session, the MAC's handler, which left its line closed) into the contract's one signal
//!   ([`Facts::needs_stop`](oer_protocols_ieee80211_contracts_lower_mac::Facts::needs_stop)).
//! - [`Rights`] makes the contract's rights. The radio is said to be stopped for the MAC at its
//!   reset, which is lent to the call, or at a failed start by the session's word that none came.

use oer_portable_memory_hand_over::QueueNotify;
use oer_protocols_ieee80211_contracts_lower_mac::{
    LiveRunning, PortKey, Retired, RetuneFailed, Retuning, Running, Signal, Starting, StopFrom,
    StopRight, Stopped, Stopping, UnitsHome,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::{
    client::ResetMac,
    registers::{MacInterruptSeen, MacPlacement},
};

use oer_soc_espressif_family_radio_ieee80211_transmit_book::BuffersHome;

use crate::{
    MacSeen,
    link::{Ask, Lent, NeedsMac, NoRadio, StopNeeded},
    staged::PlacesHome,
    transmit::TxIndication,
};

/// Whether the port needs a stop, over one run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Need {
    /// Nobody asked.
    None,
    /// One did, and the stop is not asked yet.
    Stands,
    /// It was answered: the stop is asked, or no run is there. Nothing raises it before the
    /// next start.
    Answered,
}

/// The one signal that the port needs a stop. It stands from the first that asks to the answer,
/// which is one to all of them.
#[derive(Debug)]
pub struct Needs {
    need: Need,
    entry: LastEntry,
}

/// How the handler's last entry ended, as far as a look has heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LastEntry {
    /// It saw a cause.
    Served,
    /// It saw nothing, and the line was opened again behind it.
    Nothing,
}

/// What a look answers for the handler's line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineIs {
    /// As it is: open, or closed for the stop.
    Left,
    /// Closed by an entry that saw nothing, and to be opened again.
    ToOpen,
}

impl Default for Needs {
    fn default() -> Self {
        Self::new()
    }
}

impl Needs {
    /// Of a port at rest: nothing raises it.
    pub const fn new() -> Self {
        Self {
            need: Need::Answered,
            entry: LastEntry::Served,
        }
    }

    /// A start begins: what lies in the handler's and the session's latches is an ended run's.
    pub fn begin(&mut self, mac: &mut MacSeen, session: &mut StopNeeded) {
        mac.begin();
        session.begin();
        self.need = Need::None;
        self.entry = LastEntry::Served;
    }

    /// Take what the ring's server says and what the handler and the session latched. The transmit
    /// device raises for itself ([`TxIndication`]).
    ///
    /// A fatal assertion and a cause that stands ask for the stop, and so does the second entry in
    /// a row that saw nothing; behind the first the line is opened again. The hardware makes none:
    /// of 2 999 825 entries none saw nothing. SOURCE: HW_WIFIMAC_ENTRIES_WITH_NOTHING_20261225.
    pub fn look(
        &mut self,
        ring: Signal,
        mac: &mut MacSeen,
        session: &mut StopNeeded,
    ) -> (Signal, LineIs) {
        // Each is emptied, whatever the others say.
        let seen = mac.take();
        let session = session.take().is_some();
        let stands = seen.contains(MacInterruptSeen::FatalAssertion)
            || seen.contains(MacInterruptSeen::Standing);
        if ring.is_raised() || stands || session {
            self.raise();
        }
        // An entry that saw nothing closes its line, so it is the last of those latched.
        let line = match (seen.contains(MacInterruptSeen::Nothing), self.entry) {
            (true, LastEntry::Nothing) if seen == MacInterruptSeen::Nothing.set() => {
                self.raise();
                LineIs::Left
            }
            (true, _) if !stands => {
                self.entry = LastEntry::Nothing;
                LineIs::ToOpen
            }
            (true, _) => LineIs::Left,
            (false, _) => {
                if !seen.is_empty() {
                    self.entry = LastEntry::Served;
                }
                LineIs::Left
            }
        };
        (self.signal(), line)
    }

    /// Whether it stands.
    pub const fn signal(&self) -> Signal {
        match self.need {
            Need::Stands => Signal::Raised,
            Need::None | Need::Answered => Signal::Quiet,
        }
    }

    /// The stop is asked, or the start in which it rose failed.
    pub const fn answered(&mut self) {
        self.need = Need::Answered;
    }
}

impl TxIndication for Needs {
    fn raise(&mut self) {
        if self.need == Need::None {
            self.need = Need::Stands;
        }
    }
}

/// The session's answer that it has no MAC. It is made of the answer to a question alone, where
/// the question is asked ([`ask_mac`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoMac {
    why: NoRadio,
}

impl NoMac {
    /// What of the radio failed.
    pub const fn why(self) -> NoRadio {
        self.why
    }
}

/// Ask the session for the MAC by `ask`, which comes back with the answer.
pub async fn ask_mac<N: QueueNotify, M: MacPlacement>(
    ask: Ask<NeedsMac, Lent<M>, N>,
) -> (Ask<NeedsMac, Lent<M>, N>, Result<ResetMac<M>, NoMac>) {
    let (answer, ask) = ask.ask(NeedsMac).answered().await;
    (ask, answer.map_err(|why| NoMac { why }))
}

/// Why a start that failed leaves the radio stopped.
pub enum NotRunning<'m, M: MacPlacement> {
    /// The session had no MAC to lend: nothing began.
    NoMac(NoMac),
    /// The MAC is at its reset.
    Reset(&'m ResetMac<M>),
}

/// The port's key to the contract's rights. The radio is stopped where the MAC is at its reset
/// or never came, and no other call here says so.
///
/// A halted MAC is not at its reset:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_contracts_lower_mac::{Stopped, Stopping};
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::HaltedMac;
/// fn ended<'id>(rights: &Rights<'id>, stopping: Stopping<'id>, mac: &HaltedMac) -> Stopped<'id> {
///     rights.stopped(stopping, mac)
/// }
/// ```
///
/// and the key under it is out of reach:
///
/// ```compile_fail,E0616
/// use oer_protocols_ieee80211_contracts_lower_mac::{Stopped, Stopping};
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
/// fn ended<'id>(rights: &Rights<'id>, stopping: Stopping<'id>) -> Stopped<'id> {
///     rights.key.stopped(stopping)
/// }
/// ```
///
/// With the MAC at its reset it builds:
///
/// ```
/// use oer_protocols_ieee80211_contracts_lower_mac::{Stopped, Stopping};
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
/// fn ended<'id>(rights: &Rights<'id>, stopping: Stopping<'id>, mac: &ResetMac) -> Stopped<'id> {
///     rights.stopped(stopping, mac)
/// }
/// ```
#[derive(Debug)]
pub struct Rights<'id> {
    key: PortKey<'id>,
}

impl<'id> Rights<'id> {
    /// Over the key that the installation's mint gave its port.
    pub const fn new(key: PortKey<'id>) -> Self {
        Self { key }
    }

    /// A start began.
    pub const fn start(&self, stopped: Stopped<'id>) -> Starting<'id> {
        self.key.start(stopped)
    }

    /// A start is confirmed.
    pub const fn started(&self, starting: Starting<'id>) -> (Running<'id>, LiveRunning<'id>) {
        self.key.started(starting)
    }

    /// A start failed, and the radio is stopped by what `because` shows.
    pub fn start_failed<M: MacPlacement>(
        &self,
        starting: Starting<'id>,
        because: NotRunning<'_, M>,
    ) -> Stopped<'id> {
        match because {
            NotRunning::NoMac(_) | NotRunning::Reset(_) => self.key.start_failed(starting),
        }
    }

    /// A retune began.
    pub const fn retune(&self, running: Running<'id>, live: LiveRunning<'id>) -> Retuning<'id> {
        self.key.retune(running, live)
    }

    /// A retune is confirmed.
    pub const fn retuned(&self, retuning: Retuning<'id>) -> (Running<'id>, LiveRunning<'id>) {
        self.key.retuned(retuning)
    }

    /// A retune failed.
    pub const fn retune_failed(&self, retuning: Retuning<'id>) -> RetuneFailed<'id> {
        self.key.retune_failed(retuning)
    }

    /// A stop began.
    pub fn stop(&self, from: StopFrom<'id>) -> Stopping<'id> {
        self.key.stop(from)
    }

    /// A stop is confirmed: the MAC is at its reset.
    pub const fn stopped<M: MacPlacement>(
        &self,
        stopping: Stopping<'id>,
        _mac: &ResetMac<M>,
    ) -> Stopped<'id> {
        self.key.stopped(stopping)
    }

    /// Every unit and every transmit buffer is home, as the two that hold them show.
    pub const fn units_home(
        &self,
        _buffers: BuffersHome<'_>,
        _places: PlacesHome<'_>,
    ) -> UnitsHome<'id> {
        self.key.units_home()
    }

    /// The installation is retired.
    pub fn retire(&self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        self.key.retire(stopped, units)
    }

    /// The installation is released.
    pub const fn release(&self, retired: Retired<'id>, right: StopRight<'id>) {
        self.key.release(retired, right);
    }
}

#[cfg(test)]
mod tests;
