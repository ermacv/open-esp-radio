//! The probe's installation of the contract: its port, by which the data
//! plane's rates are checked, and its transmit gate, open for the run. The
//! radio's life is the session's (`radio`), and the port here is no part of it.
use super::rates::Caps;
use core::marker::PhantomData;
use core::task::Poll;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::data::Sealed;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, AmpduLengthTable, ChainLength, Channel, GateNow, GatePort, Install,
    InterfaceLayout, LongestAmpdu, PhyFormat, PortBase, PortPools, PortRates, RadioLayout, Station,
    TransmitGate,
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
        let mut port = ProbeRadio(PhantomData);
        if let GateNow::Shut(shut) = gate.now() {
            let _open = shut.open(&mut port, &live);
        }
        Self { port, gate }
    }
}

/// The port the rates and the gate are asked of.
pub(super) struct ProbeRadio<'id>(PhantomData<fn(&'id ()) -> &'id ()>);

/// The A-MPDUs the sender makes: HT, up to its longest PSDU (IEEE Std
/// 802.11-2020, 9.4.2.55.3: 2^16 - 1 octets), and HE, up to what the
/// queue's length holds, as many; the rate's longest PPDU bounds both.
pub(super) const AMPDU_LENGTHS: AmpduLengthTable =
    AmpduLengthTable::uniform(Some(LongestAmpdu::constant::<65_535>()));

/// What the port aggregates, at most `max_subframes` frames each.
pub(super) const fn ampdu(max_subframes: ChainLength) -> AmpduCapabilities {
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

impl<'id> PortRates<'id> for ProbeRadio<'id> {
    fn channel(&self) -> Channel {
        crate::channel::CHANNEL.into()
    }
}

impl<'id> GatePort<'id> for ProbeRadio<'id> {
    fn gate_opened(&mut self, _: Sealed) {}

    fn begin_close(&mut self, _: Sealed, _: Instant) {}

    fn poll_close(&mut self, _: Sealed, _: Instant) -> Poll<()> {
        Poll::Ready(())
    }
}
