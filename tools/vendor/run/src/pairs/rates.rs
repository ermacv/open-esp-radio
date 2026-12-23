//! The contract's rates for our side of a pair: a publication's rate is
//! minted by a port alone, so a pair that publishes one makes the smallest
//! port that mints: one radio, never started, on a channel of 40 MHz.

use core::convert::Infallible;
use core::task::{Context, Poll};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::owner::Station as Role;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, AmpduLengthTable, Band, Channel, FormatWidths, HardwareService,
    Ieee80211Capabilities, InterfaceLayout, LiveRunning, LowerMacCapabilities, PhyFormat, PortBase,
    PortKey, PortPools, RadioLayout, RadioPort, RateSupport, ReceiveRule, Retired, RetuneFailure,
    RetunePoll, Retuning, Running, StartFailed, StartPoll, Starting, StopFrom, StopPoll, StopRight,
    Stopped, Stopping, Support, UnitsHome, Width,
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::security::spp::Association;
use oer_protocols_radio_contracts_installation::Mint;

/// The chip's rates: non-HT, HT to 40 MHz and HE, of one stream.
pub struct Minted;

impl Ieee80211Capabilities for Minted {
    type SppScope = Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: Support::Supported,
            ofdm: Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: HeMcs::new(9),
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Supported,
            spatial_streams: 1,
        },
        services: HardwareService::Fcs.set(),
        tx_queues: 4,
        max_mpdu_length: 2304,
        tx_power_ceiling_min_dbm: None,
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: Tid::constant::<7>(),
        rx_block_ack_max_window: 64,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: 15,
        edca_max_cw_exponent: 10,
        edca_max_txop_limit: TxopLimit::new(u16::MAX),
    };
}

/// The port's layout: one station.
type Station = RadioLayout<(InterfaceLayout<Role, 1, 1, 1>,)>;

/// Channel 1 with 5 above it, on which every rate of [`Minted`] goes.
const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(1, ChannelWidth::Mhz40Above) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 1 with 5 above it is a 2.4-GHz channel"),
};

/// The longest A-MPDU, at every rate: a pair names its own.
static LENGTHS: AmpduLengthTable = AmpduLengthTable::uniform(65_535);

/// The port that mints: its installation's key.
pub struct Minting<'id>(PortKey<'id>);

/// What `body` makes of the port of a fresh installation.
pub fn with_port<R>(body: impl for<'id> FnOnce(&Minting<'id>) -> R) -> Option<R> {
    let made = oer_protocols_radio_contracts_installation::branded(
        async |mint: Mint<'_, PortPools<Station>>, _grant| body(&Minting(mint.into_pools().key)),
    );
    // It waits for nothing.
    crate::ours::to_end(made, 1)
}

impl<'id> PortBase<'id> for Minting<'id> {
    type Caps = Minted;
    type Layout = Station;
}

impl<'id> RadioPort<'id> for Minting<'id> {
    /// The port is never started, so its channel is a constant's.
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
        CHANNEL.into()
    }

    fn ampdu_capabilities(&self) -> AmpduCapabilities {
        AmpduCapabilities {
            max_subframes: 64,
            formats: PhyFormat::Ht.set().union(PhyFormat::He.set()),
            max_length: &LENGTHS,
        }
    }
}
