//! The contract's rates for our side of a pair: a publication's rate is minted by a port's channel
//! for the call it is published in. A pair that publishes one has the mint of a channel of 40 MHz,
//! of no installation.
use core::marker::PhantomData;

use oer_protocols_ieee80211_contracts_lower_mac::owner::Station as Role;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, AmpduLengthTable, Band, ChainLength, Channel, FormatWidths,
    Ieee80211Capabilities, InterfaceLayout, LongestAmpdu, LowerMacCapabilities, OnChannel,
    PhyFormat, PortBase, PortRates, RadioLayout, RateSupport, ReceiveRule, Support, Width,
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
use oer_protocols_ieee80211_wire::qos::Tid;

/// The chip's rates: non-HT, HT to 40 MHz and HE, of one stream.
pub struct Minted;

impl Ieee80211Capabilities for Minted {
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
            ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
            he_max_mcs: HeMcs::new(9),
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Supported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<64>(),
            formats: PhyFormat::Ht.set().union(PhyFormat::He.set()),
            max_length: &LENGTHS,
        },
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(
        ),
        station_receive_filters: ReceiveRule::BSS_MEMBER
            .union(ReceiveRule::OtherBssManagement.set()),
        access_point_receive_filters: ReceiveRule::BSS_MEMBER.union(ReceiveRule::Keyless.set()),
        rx_block_ack_max_tid: Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: oer_soc_espressif_esp32s31_drivers_radio_ieee80211::RX_AMSDU_IN_AMPDU,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: TxopLimit::new(u16::MAX),
    };
}

/// Channel 1 with 5 above it, on which every rate of [`Minted`] goes.
const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(1, ChannelWidth::Mhz40Above) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 1 with 5 above it is a 2.4-GHz channel"),
};

/// The longest A-MPDU, at every rate: a pair names its own.
static LENGTHS: AmpduLengthTable =
    AmpduLengthTable::uniform(Some(LongestAmpdu::constant::<65_535>()));

/// The port's layout: one station.
type Station = RadioLayout<(InterfaceLayout<Role, 1, 1, 1>,)>;

/// What mints the rates, a marker: it has no installation and no radio.
struct Minting<'id>(PhantomData<fn(&'id ()) -> &'id ()>);

/// What `body` makes of the rates that the channel mints.
pub fn minting<R>(body: impl for<'c> FnOnce(&OnChannel<'c, Minted>) -> R) -> R {
    Minting(PhantomData).on_channel(|_, on| body(on))
}

impl<'id> PortBase<'id> for Minting<'id> {
    type Caps = Minted;
    type Layout = Station;
}

impl<'id> PortRates<'id> for Minting<'id> {
    fn channel(&self) -> Channel {
        CHANNEL.into()
    }
}
