//! What the port's life stands on: the one signal that it needs a stop, what was seen as it rose, and the
//! rights that say where the radio is.
//!
//! - [`Needs`] joins those that ask for a stop (the ring's server, the transmit device, the
//!   session, the MAC's handler, which left its line closed) into the contract's one signal
//!   ([`Facts::needs_stop`](oer_protocols_ieee80211_contracts_lower_mac::Facts::needs_stop)). What each of them
//!   saw lies in the port's one record ([`StopRecord`]), by which nothing is decided.
//! - [`Rights`] makes the contract's rights. The radio is said to be stopped by the proof that it is
//!   down ([`Down`]): the MAC was at its reset, or the session had none.

use crate::client::ResetMac;
use crate::places::MacPlaces;
use oer_ip_espressif_wifi_mac_block::events::{MacInterruptSeen, MacInterruptSeenSet};
/// What the record says of the ring's walk.
pub use oer_ip_espressif_wifi_mac_receive_order::{Anomaly, LastLost, Stray};
use oer_protocols_ieee80211_contracts_lower_mac::{
    Asleep, Closing, PortKey, Released, Retired, RetuneFailed, Retuning, RoomsHome, Running,
    Signal, Starting, StopFrom, StopRight, Stopped, Stopping, UnitsHome, Waking,
};

use oer_protocols_ieee80211_transmit_book::BuffersHome;

use crate::{
    MacSeen,
    link::{NoRadio, StopNeeded},
    staged::PlacesHome,
    transmit::{TxAnomalyRecord, TxIndication},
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

/// What the handler saw by which the port needed its stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandlerSaw {
    /// Of a fatal assertion, a cause that stands and a second entry that saw nothing, those that there were.
    pub seen: MacInterruptSeenSet,
    /// The bank's RAW word at the fatal assertion.
    pub raw: Option<u32>,
}

/// What was seen in the run that the port asked to stop, each observer's apart: two at once are both told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observed<C, F> {
    /// The MAC's handler.
    pub handler: Option<HandlerSaw>,
    /// The walk of the ring, whose descriptor's control word is `C`.
    pub ring: Option<Anomaly<C>>,
    /// The transmit device: the last of its queues that saw one.
    pub transmit: Option<TxAnomalyRecord>,
    /// The radio's session, by what failed there.
    pub session: Option<F>,
}

impl<C, F> Observed<C, F> {
    const NOTHING: Self = Self {
        handler: None,
        ring: None,
        transmit: None,
        session: None,
    };
}

/// The stops that the port asked for itself since its parts were made: how many, and what was seen at the last. A
/// record that outlives the runs behind it, and by which nothing is decided.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StopRecord<C, F> {
    /// How many, saturating.
    pub stops: u32,
    /// Nothing where there was none.
    pub last: Observed<C, F>,
}

/// The one signal that the port needs a stop. It stands from the first that asks to the answer,
/// which is one to all of them. Beside it lies the record of what they saw.
#[derive(Debug)]
pub struct Needs<C, F> {
    need: Need,
    entry: LastEntry,
    record: StopRecord<C, F>,
}

/// How the handler's last entry ended, as far as a look has heard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LastEntry {
    /// It saw a cause.
    Served,
    /// It saw nothing, and the line was opened again behind it.
    Nothing,
}

/// The causes behind which the handler leaves its line closed for the stop.
const CLOSED_FOR_GOOD: MacInterruptSeenSet = MacInterruptSeen::FatalAssertion
    .set()
    .union(MacInterruptSeen::Standing.set());

/// What a look answers for the handler's line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineIs {
    /// As it is: open, or closed for the stop.
    Left,
    /// Closed by an entry that saw nothing, and to be opened again.
    ToOpen,
}

impl<C, F> Default for Needs<C, F> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C, F> Needs<C, F> {
    /// Of a port at rest: nothing raises it.
    pub const fn new() -> Self {
        Self {
            need: Need::Answered,
            entry: LastEntry::Served,
            record: StopRecord {
                stops: 0,
                last: Observed::NOTHING,
            },
        }
    }

    /// The stops that were asked for so, and what was seen at the last.
    pub const fn record(&self) -> &StopRecord<C, F> {
        &self.record
    }

    /// A start begins: what lies in the handler's and the session's latches is an ended run's.
    /// The record stays.
    pub fn begin(&mut self, mac: &mut MacSeen, session: &mut StopNeeded<F>) {
        mac.begin();
        session.begin();
        self.need = Need::None;
        self.entry = LastEntry::Served;
    }

    /// Take what the ring's server says, what the handler latched, as its latch was emptied for
    /// this look, and what the session latched. The transmit
    /// device raises for itself ([`TxIndication`]).
    ///
    /// A fatal assertion and a cause that stands ask for the stop, and so does the second entry in
    /// a row that saw nothing; behind the first the line is opened again. The hardware makes none:
    /// of 2 999 825 entries none saw nothing. SOURCE: HW_WIFIMAC_ENTRIES_WITH_NOTHING_20261225.
    pub fn look(
        &mut self,
        ring: Option<Anomaly<C>>,
        (seen, mac): (MacInterruptSeenSet, &mut MacSeen),
        session: &mut StopNeeded<F>,
    ) -> (Signal, LineIs) {
        // It is emptied, whatever the others say.
        if let Some(failed) = session.take()
            && let Some(observed) = self.observes()
        {
            observed.session = Some(failed);
        }
        if let Some(anomaly) = ring
            && let Some(observed) = self.observes()
        {
            observed.ring = Some(anomaly);
        }
        let for_good = seen.intersection(CLOSED_FOR_GOOD);
        let stands = !for_good.is_empty();
        if stands {
            // The word is taken where it is told: the handler keeps it before it raises the cause.
            let raw = mac.fatal_word();
            self.handler_saw(for_good, raw);
        }
        // An entry that saw nothing closes its line, so it is the last of those latched.
        let line = match (seen.contains(MacInterruptSeen::Nothing), self.entry) {
            (true, LastEntry::Nothing) if seen == MacInterruptSeen::Nothing.set() => {
                self.handler_saw(seen, None);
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

    /// One asks for the stop: the signal stands, and here is where what it saw goes. The first of a run begins the
    /// record anew. `None` once the stop is asked: what is seen behind that asked for none.
    fn observes(&mut self) -> Option<&mut Observed<C, F>> {
        match self.need {
            Need::None => {
                self.need = Need::Stands;
                self.record = StopRecord {
                    stops: self.record.stops.saturating_add(1),
                    last: Observed::NOTHING,
                };
            }
            Need::Stands => {}
            Need::Answered => return None,
        }
        Some(&mut self.record.last)
    }

    /// The handler `seen` that, with the `raw` word where a fatal assertion was among it.
    fn handler_saw(&mut self, seen: MacInterruptSeenSet, raw: Option<u32>) {
        if let Some(observed) = self.observes() {
            let before = observed.handler;
            observed.handler = Some(HandlerSaw {
                seen: before.map_or(seen, |before| before.seen.union(seen)),
                raw: before.and_then(|before| before.raw).or(raw),
            });
        }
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

impl<C, F> TxIndication for Needs<C, F> {
    fn raise(&mut self, observed: TxAnomalyRecord) {
        if let Some(seen) = self.observes() {
            seen.transmit = Some(observed);
        }
    }
}

/// The proof that the radio is down: its MAC was at its reset, or never came. It is made where the
/// port has the one or the other, and shown once the MAC is home.
///
/// A halted MAC is not at its reset:
///
/// ```compile_fail,E0308
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Down;
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::HaltedMac;
/// fn down(mac: &HaltedMac) -> Down {
///     Down::by_reset(mac)
/// }
/// ```
///
/// and one at its reset is:
///
/// ```
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Down;
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::ResetMac;
/// fn down(mac: &ResetMac) -> Down {
///     Down::by_reset(mac)
/// }
/// ```
#[derive(Debug)]
#[must_use = "it says that the radio is stopped"]
pub struct Down(());

impl Down {
    /// The MAC is at its reset.
    pub const fn by_reset<M: MacPlaces>(_mac: &ResetMac<M>) -> Self {
        Self(())
    }

    /// The session had no MAC to lend, by its answer: nothing began.
    pub(crate) const fn no_mac(_none: NoRadio) -> Self {
        Self(())
    }

    /// The radio's parts are put together, and it was never asked to start.
    pub(crate) const fn never_started() -> Self {
        Self(())
    }

    /// Shown by the state that keeps it, a radio at rest.
    pub(crate) const fn shown(&self) -> Self {
        let Self(()) = self;
        Self(())
    }
}

/// The port's key to the contract's rights. The radio is stopped by the proof that it is down
/// ([`Down`]), and no other call here says so.
///
/// The key under it is out of reach:
///
/// ```compile_fail,E0616
/// use oer_protocols_ieee80211_contracts_lower_mac::{Stopped, Stopping};
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::life::Rights;
/// fn ended<'id>(rights: &Rights<'id>, stopping: Stopping<'id>) -> Stopped<'id> {
///     rights.key.stopped(stopping)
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
    pub const fn started(&self, starting: Starting<'id>) -> Running<'id> {
        self.key.started(starting)
    }

    /// A start failed, and the radio is down.
    pub fn start_failed(&self, starting: Starting<'id>, down: Down) -> Stopped<'id> {
        let Down(()) = down;
        self.key.start_failed(starting)
    }

    /// A retune began.
    pub const fn retune(&self, running: Running<'id>) -> Retuning<'id> {
        self.key.retune(running)
    }

    /// A retune is confirmed.
    pub const fn retuned(&self, retuning: Retuning<'id>) -> Running<'id> {
        self.key.retuned(retuning)
    }

    /// A retune failed.
    pub const fn retune_failed(&self, retuning: Retuning<'id>) -> RetuneFailed<'id> {
        self.key.retune_failed(retuning)
    }

    /// A close of RF began.
    pub const fn close(&self, running: Running<'id>) -> Closing<'id> {
        self.key.close(running)
    }

    /// RF is closed.
    pub const fn closed(&self, closing: Closing<'id>) -> Asleep<'id> {
        self.key.closed(closing)
    }

    /// A close failed.
    pub const fn close_failed(&self, closing: Closing<'id>) -> RetuneFailed<'id> {
        self.key.close_failed(closing)
    }

    /// A waking began.
    pub const fn wake(&self, asleep: Asleep<'id>) -> Waking<'id> {
        self.key.wake(asleep)
    }

    /// RF is open, and the radio on its channel.
    pub const fn woken(&self, waking: Waking<'id>) -> Running<'id> {
        self.key.woken(waking)
    }

    /// A waking failed.
    pub const fn wake_failed(&self, waking: Waking<'id>) -> RetuneFailed<'id> {
        self.key.wake_failed(waking)
    }

    /// A stop began.
    pub fn stop(&self, from: StopFrom<'id>) -> Stopping<'id> {
        self.key.stop(from)
    }

    /// A stop is confirmed: the radio is down.
    pub fn stopped(&self, stopping: Stopping<'id>, down: Down) -> Stopped<'id> {
        let Down(()) = down;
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
    pub const fn release(&self, rooms: RoomsHome<'id>, right: StopRight<'id>) -> Released<'id> {
        self.key.release(rooms, right)
    }
}

#[cfg(test)]
mod tests;
