//! The MAC's run in the port: started, quiet around a move of the channel,
//! running again, and halted for its block's reset.
//!
//! The run's state lies in its place, [`MacRun`], and is lent as the view of
//! the state it is in ([`MacRun::now`]) with that state's operations alone. A
//! stop goes from every state ([`MacRun::halt`]): it takes the place, and
//! the MAC goes away with it, to the radio's domain, whose reset of the block is
//! the one proof that the hardware no longer writes.
//!
//! What a run switches on and what switches it off:
//!
//! | Word | On | Off |
//! |---|---|---|
//! | the enables of the MAC's two banks (`WIFI_MAC`): the causes that the handler serves, and none | the run's start | [`MacRun::halt`], behind the walker's edge |
//! | the MAC's block, all of it: receive, queues, keys, agreements, priorities, the causes raised | the cold preparation and the run | the block's reset at every stop |
//! | the station's TBTT (`MODEM_PWR`, `STA_TSF_CONTROL` bit 26) | a connected station | [`MacRun::halt`], as `hal_disable_sta_tbtt`: this bit, then the bank's |
//! | the station's TSF (the same word, bits 31, 27, 22:19) | a connected station | [`MacRun::halt`], as `hal_disable_sta_tsf` |
//! | the access point's TSF (`SOFTAP_CONTROL`) | an access point's start | [`MacRun::halt`], as `hal_disable_softap_tsf` |
//! | the power bank's enable (`MODEM_PWR`) | the run's opening ([`PowerEvents`]) | [`MacRun::halt`], or the guard's end |
//!
//! What stays, written whole by each user before it is read, or the same at
//! every start:
//!
//! - the TBTT's interval, target and leads, and the TSF's load values: only a
//!   running beat reads them, and its start writes them all;
//! - the wake-up clears, the TSF's load and snapshot requests, the bank's
//!   clear: requests, which hold nothing;
//! - the slow clock's synchronisation and calibration, and the REGDMA link: one
//!   value each, written at every start. The vendor's stop leaves both, and
//!   its library calls no disable of the first.
//!
//! The receive beacon's priority and time have their operations in the HAL and
//! no caller; a wake time's priority has none: no run writes them.
//!
//! SOURCE: the pinned `libpp.a` and `libnet80211.a` read with Blobray:
//! `wifi_hw_stop`, `hal_deinit`, `pm_stop`, `wifi_station_stop`,
//! `wifi_softap_stop` and the leaves they call.

use core::marker::PhantomData;

use oer_portable_time_contracts_settle::SettleCounter;
use oer_protocols_ieee80211_contracts_lower_mac::ShutGate;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{HaltedMac, OpenMac};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{WalkerEdge, WalkerEnabled};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::mac::MacBusy;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{Chip, MacPlacement};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::tx_queue::{NoTransmit, TxQueues};
use oer_soc_espressif_esp32s31_hal::system::owner::{MacPowerInterruptRegisters, RadioAccess};

use crate::{BankEnable, ClosedLine, Masked, Unmasked};

/// The events of the power bank a run opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerEvents {
    /// The station's TBTT. The beat itself is a connected station's.
    StationTbtt,
}

impl<M: MacPlacement> BankEnable for MacPowerInterruptRegisters<M> {
    type Mask = PowerEvents;

    /// What an earlier run latched is cleared first, by one sample of it.
    fn publish(&mut self, events: PowerEvents) {
        self.clear_standing_power_interrupts();
        match events {
            PowerEvents::StationTbtt => self.enable_station_tbtt_interrupt(),
        }
    }
    fn mask_all(&mut self) {
        self.mask_all_power_interrupts();
    }
}

/// The proof that no chain of this port is on the air, nor waits in a queue
/// for it: what a quiet takes, because the MAC's stop request would cut one
/// (`HW_WIFIMAC_STOP_CUTS_TX_20261118`). It borrows what it is the proof of, so
/// no chain is started while it lives.
#[derive(Clone, Copy)]
pub struct NothingOut<'p> {
    of: PhantomData<&'p ()>,
}

impl NothingOut<'_> {
    pub(crate) const fn proved() -> Self {
        Self { of: PhantomData }
    }
}

/// The gate shuts only when what was on the air has ended.
impl<'p> From<&'p ShutGate<'_, '_>> for NothingOut<'p> {
    fn from(_shut: &'p ShutGate<'_, '_>) -> Self {
        Self::proved()
    }
}

/// Where the run stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RunState {
    /// The MAC runs.
    Up,
    /// The MAC was asked to stop and is idle.
    Quiet,
    /// The MAC was asked to stop and did not go idle.
    Out,
}

/// The MAC's run in its place: the open MAC, with the right `Q` to its transmit
/// queues, and the power bank, open. A run let go without a halt masks the power bank;
/// its MAC stays as it is until the block is reset, and enters nobody, for the guard of the
/// handler's line goes with it.
#[must_use = "a run ends by its halt, whose part the radio's domain resets"]
pub struct MacRun<'e, P: BankEnable, M: MacPlacement = Chip, Q = TxQueues> {
    open: OpenMac<M, Q>,
    power: Unmasked<'e, P>,
    state: RunState,
}

/// The view of the state the run is in ([`MacRun::now`]).
pub enum Run<'r, 'e, P: BankEnable, M: MacPlacement = Chip, Q = TxQueues> {
    /// The MAC runs.
    Up(RunUp<'r, 'e, P, M, Q>),
    /// The MAC is idle, its stop request standing.
    Quiet(RunQuiet<'r, 'e, P, M, Q>),
    /// The MAC did not go idle: nothing but a halt is offered.
    Out,
}

/// The run while the MAC runs.
#[must_use = "a view is used or let go; the state is the place's"]
pub struct RunUp<'r, 'e, P: BankEnable, M: MacPlacement = Chip, Q = TxQueues> {
    run: &'r mut MacRun<'e, P, M, Q>,
}

/// The run while the MAC is quiet.
#[must_use = "a quiet MAC receives nothing until it is resumed"]
pub struct RunQuiet<'r, 'e, P: BankEnable, M: MacPlacement = Chip, Q = TxQueues> {
    run: &'r mut MacRun<'e, P, M, Q>,
}

impl<'e, P: BankEnable, M: MacPlacement, Q> MacRun<'e, P, M, Q> {
    /// The run of an open MAC, its walker started and its power bank open: the MAC's interrupt
    /// banks cleared and the handler's causes enabled, then the MAC's receive released. The
    /// handler's line is closed still: what the MAC raises waits for its opening
    /// ([`MacSeen::listen`](crate::MacSeen::listen)). The core stays open until the block's
    /// reset.
    pub fn start(mut open: OpenMac<M, Q>, power: Unmasked<'e, P>, walker: &WalkerEnabled) -> Self {
        open.open_interrupts();
        open.start_receive(walker);
        Self {
            open,
            power,
            state: RunState::Up,
        }
    }

    /// The view of the state the run is in.
    pub fn now(&mut self) -> Run<'_, 'e, P, M, Q> {
        match self.state {
            RunState::Up => Run::Up(RunUp { run: self }),
            RunState::Quiet => Run::Quiet(RunQuiet { run: self }),
            RunState::Out => Run::Out,
        }
    }

    /// The MAC's registers, for the run's own operations: its keys,
    /// agreements, rules and readings.
    pub fn access(&mut self) -> &mut RadioAccess<M> {
        self.open.access()
    }

    /// The open MAC, lent: a transmit half works with its queues and its
    /// registers.
    pub fn open(&mut self) -> &mut OpenMac<M, Q> {
        &mut self.open
    }

    /// [`Self::access`], to read.
    pub const fn readings(&self) -> &RadioAccess<M> {
        self.open.readings()
    }

    /// End the run, from whatever state it is in, behind the end of its ring's service: the
    /// station's TBTT and TSF
    /// and the access point's TSF stopped, the power bank masked, then the MAC's own banks closed
    /// and cleared and the MAC
    /// halted after the walker's `edge`. The MAC goes to the radio's domain,
    /// which resets its block; the bank comes back masked.
    ///
    /// The line of the MAC's handler is closed already, before anything else of the stop: `_line`
    /// is that proof. So where the MAC's banks are closed is seen by nobody, and behind the edge
    /// their clear takes what the walker raised last.
    pub fn halt<L: ClosedLine, K: SettleCounter + ?Sized>(
        self,
        _line: &L,
        edge: WalkerEdge,
        counter: &K,
    ) -> (HaltedMac<M>, Masked<'e, P>) {
        let Self {
            mut open,
            power,
            state: _,
        } = self;
        open.access().stop_station_tbtt();
        let mut mac = open.wifi_mac_hal();
        mac.stop_station_tsf();
        mac.stop_access_point_tsf();
        let power = power.mask();
        (HaltedMac::halt(open, edge, counter), power)
    }
}

impl<'r, 'e, P: BankEnable, M: MacPlacement, Q> RunUp<'r, 'e, P, M, Q> {
    /// Ask the MAC to stop, and wait until it is idle: the PHY may tune then.
    /// `out` proves that the request cuts no chain. The walker, the ring, its
    /// keeper and both banks stay as they are.
    ///
    /// The longest stretch is 45 µs, in three settles
    /// ([`OpenMac::quiet`]),
    /// with nothing masked. The levels above its caller's enter as ever: the
    /// MAC's handler, and the ring's keeper, whose deadline is the ring's. It
    /// holds off the radio's own level and the application's:
    ///
    /// - on the radio's, no chain waits for its end (`out`), and no unit comes
    ///   while the MAC takes none: what the keeper sent down before waits
    ///   45 µs in a queue that does not grow;
    /// - on the application's, no deadline is in microseconds, and the tune
    ///   that follows runs there for about 140 µs.
    ///
    /// # Errors
    ///
    /// [`MacBusy`]: the MAC did not go idle, which the hardware must not do.
    /// The run is [`Run::Out`], the channel is not moved, and its owner halts
    /// it.
    pub fn quiet<K: SettleCounter + ?Sized>(
        self,
        _out: NothingOut<'_>,
        counter: &K,
    ) -> Result<RunQuiet<'r, 'e, P, M, Q>, MacBusy> {
        let Self { run } = self;
        run.state = RunState::Out;
        run.open.quiet(counter)?;
        run.state = RunState::Quiet;
        Ok(RunQuiet { run })
    }
}

impl<'r, 'e, P: BankEnable, M: MacPlacement> RunUp<'r, 'e, P, M, NoTransmit> {
    /// [`Self::quiet`] of a run that starts no chain: its MAC gave the queues
    /// up at its opening
    /// ([`OpenMac::without_transmit`]).
    ///
    /// # Errors
    ///
    /// As [`Self::quiet`].
    pub fn quiet_unsent<K: SettleCounter + ?Sized>(
        self,
        counter: &K,
    ) -> Result<RunQuiet<'r, 'e, P, M, NoTransmit>, MacBusy> {
        self.quiet(NothingOut::proved(), counter)
    }
}

impl<'r, 'e, P: BankEnable, M: MacPlacement, Q> RunQuiet<'r, 'e, P, M, Q> {
    /// Let the MAC run again, on whatever channel the PHY is tuned to.
    pub fn resume(self) -> RunUp<'r, 'e, P, M, Q> {
        let Self { run } = self;
        run.open.resume();
        run.state = RunState::Up;
        RunUp { run }
    }
}

#[cfg(test)]
mod tests;
