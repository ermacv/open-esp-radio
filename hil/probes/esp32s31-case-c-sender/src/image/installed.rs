//! The probe's installation of the contract: its port, by which the data
//! plane's rates are checked, and its transmit gate, open for the run. The
//! radio's life is the session's (`radio`): the port here answers a
//! transition at once and touches no hardware.
use super::rates::Caps;
use core::convert::Infallible;
use core::task::{Context, Poll};
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::data::Sealed;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, AmpduLengthTable, Channel, GateNow, GatePort, Install, InterfaceLayout,
    LiveRunning, PhyFormat, PortBase, PortKey, PortPools, PortSink, RadioLayout, RadioPort,
    Retired, RetuneFailure, RetunePoll, Retuning, Running, Signal, StartFailed, StartPoll,
    Starting, Station, StopFrom, StopPoll, StopRight, Stopped, Stopping, TransmitGate, TxFacts,
    UnitsHome,
};
use oer_protocols_radio_contracts_installation::Mint;

/// One station: a key, a group key and an agreement of it.
pub(super) type Layout = RadioLayout<(InterfaceLayout<Station, 1, 1, 1>,)>;

/// The probe's installation: its port and its gate, open.
pub(super) struct Installed<'id> {
    pub(super) port: ProbeRadio<'id>,
    pub(super) gate: TransmitGate<'id>,
}

impl<'id> Installed<'id> {
    /// The installation `mint` makes, its gate opened.
    pub(super) fn new(mint: Mint<'id, PortPools<Layout>>) -> Self {
        let Install {
            key,
            stopped,
            mut gate,
            ..
        } = mint.into_pools();
        // The probe's own bring-up started the radio.
        let (_running, live) = key.started(key.start(stopped));
        let mut port = ProbeRadio(key);
        if let GateNow::Shut(shut) = gate.now() {
            let _open = shut.open(&mut port, &live);
        }
        Self { port, gate }
    }
}

/// The port the rates and the gate are asked of.
pub(super) struct ProbeRadio<'id>(PortKey<'id>);

/// The A-MPDUs the sender makes: HT, up to its longest PSDU (IEEE Std
/// 802.11-2020, 9.4.2.55.3: 2^16 - 1 octets), and HE, up to what the
/// queue's length holds, as many; the rate's longest PPDU bounds both.
pub(super) const AMPDU_LENGTHS: AmpduLengthTable = AmpduLengthTable::uniform(65_535);

/// What the port aggregates, at most `max_subframes` frames each.
pub(super) const fn ampdu(max_subframes: u16) -> AmpduCapabilities {
    AmpduCapabilities {
        max_subframes,
        formats: PhyFormat::Ht.set().union(PhyFormat::He.set()),
        max_length: &AMPDU_LENGTHS,
    }
}

impl<'id> PortBase<'id> for ProbeRadio<'id> {
    type Caps = Caps;
    type Layout = Layout;
}

impl<'id> RadioPort<'id> for ProbeRadio<'id> {
    /// The probe's channel is the session's, set before the port is made.
    type Channel = Infallible;
    type Released<'a>
        = ()
    where
        Self: 'a;

    fn start(&mut self, _: Stopped<'id>, channel: Infallible, _: Instant) -> Starting<'id> {
        match channel {}
    }

    fn poll_start(
        &mut self,
        starting: Starting<'id>,
        _: &mut Context<'_>,
        _: Instant,
    ) -> Result<StartPoll<'id>, StartFailed<'id>> {
        let (running, live) = self.0.started(starting);
        Ok(StartPoll::Running(running, live))
    }

    fn retune(
        &mut self,
        _: Running<'id>,
        _: LiveRunning<'id>,
        channel: Infallible,
        _: Instant,
    ) -> Retuning<'id> {
        match channel {}
    }

    fn poll_retune(
        &mut self,
        retuning: Retuning<'id>,
        _: &mut Context<'_>,
        _: Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>> {
        let (running, live) = self.0.retuned(retuning);
        Ok(RetunePoll::Running(running, live))
    }

    fn stop(&mut self, _: &mut StopRight<'id>, from: StopFrom<'id>) -> Stopping<'id> {
        self.0.stop(from)
    }

    fn poll_stop(
        &mut self,
        stopping: Stopping<'id>,
        _: &mut Context<'_>,
        _: Instant,
    ) -> StopPoll<'id> {
        StopPoll::Stopped(self.0.stopped(stopping))
    }

    fn poll_units_home(&mut self, _: &mut Context<'_>) -> Poll<UnitsHome<'id>> {
        Poll::Ready(self.0.units_home())
    }

    fn retire(&mut self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        self.0.retire(stopped, units)
    }

    fn release(&mut self, retired: Retired<'id>, right: StopRight<'id>) {
        self.0.release(retired, right);
    }

    fn channel(&self) -> Channel {
        crate::radio::CHANNEL.into()
    }

    fn ampdu_capabilities(&self) -> AmpduCapabilities {
        ampdu(super::transmit::MOST_SUBFRAMES)
    }
}

impl<'id> GatePort<'id> for ProbeRadio<'id> {
    fn serve(&mut self, _: TxFacts, _: Signal, _: Instant, _: &mut impl PortSink) {}

    fn gate_opened(&mut self, _: Sealed) {}

    fn begin_close(&mut self, _: Sealed, _: Instant) {}

    fn poll_close(&mut self, _: Sealed, _: Instant, _: &mut impl PortSink) -> Poll<()> {
        Poll::Ready(())
    }
}
