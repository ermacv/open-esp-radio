use oer_protocols_ieee80211_contracts_lower_mac::*;
use oer_protocols_ieee80211_core_arbiter::{AbsencePlace, LeasePlace};
use oer_protocols_ieee80211_core_datapath::engine::{STATION_COMMANDS, StationTickets};
use oer_protocols_ieee80211_core_roles_sta::machine::{
    StaConfig, StaTypes, Station, StationResources, StationRoom,
};
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: HeMcs::new(9),

            he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(
        ),
        tx_power_ceiling_min_dbm: None,
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER
            .union(ReceiveRule::OtherBssManagement.set()),
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(),
        rx_block_ack_max_window: None,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}
/// A frame's room, of no port.
struct Block([u8; 512]);

impl oer_protocols_ieee80211_contracts_lower_mac::FrameRoom for Block {
    fn front(&self) -> oer_protocols_ieee80211_contracts_lower_mac::FrontLength {
        oer_portable_values_bounded::Length::ZERO
    }

    fn octets(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// The metadata of a port that measures every frame's signal.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Measured(RxMeta);

impl oer_protocols_ieee80211_contracts_lower_mac::RxMetadata for Measured {
    fn common(&self) -> &RxMeta {
        &self.0
    }
}

impl oer_protocols_ieee80211_contracts_lower_mac::SignalMetadata for Measured {
    fn link_metric(&self) -> oer_protocols_ieee80211_contracts_lower_mac::LinkMetric {
        METRIC
    }
}

/// The signal of every frame over the noise floor.
const METRIC: oer_protocols_ieee80211_contracts_lower_mac::LinkMetric =
    oer_protocols_ieee80211_contracts_lower_mac::LinkMetric::new(
        oer_protocols_ieee80211_wire::power::Dbm::new(-40),
        oer_protocols_ieee80211_wire::power::Dbm::new(-95),
    );

struct Types<'id>(core::marker::PhantomData<fn(&'id ()) -> &'id ()>);
impl<'id> StaTypes for Types<'id> {
    type ArbiterPath = oer_protocols_radio_contracts_installation::Root<
        oer_protocols_radio_contracts_installation::LocalId<'id>,
    >;
    type ConfigurationPath = oer_protocols_radio_contracts_installation::Root<
        oer_protocols_radio_contracts_installation::LocalId<'id>,
    >;
    type Ticket = ();
    type Block = Block;
    type RxMeta = Measured;
}
fn construct<'p, 'id, const G: usize>(
    room: &'p mut core::mem::MaybeUninit<StationRoom<'p, 'id, Types<'id>, Caps, Callbacks>>,
    config: StaConfig<Caps, Callbacks>,
    place: LeasePlace<'id>,
    absence: AbsencePlace<'id>,
) -> (
    oer_portable_memory_placement::Occupied<'p, Station<'p, 'id, Types<'id>, Caps, Callbacks>>,
    oer_protocols_ieee80211_core_roles_sta::machine::StaCommandCredits<'id>,
) {
    Station::build::<G>(
        room,
        config,
        StationResources {
            place,
            absence_place: absence,
            permits: oer_protocols_ieee80211_core_roles_sta::machine::StationPermits {
                tickets: StationTickets::of([(); STATION_COMMANDS]),
                block: Block([0; 512]),
                link: std::boxed::Box::leak(std::boxed::Box::new(core::mem::MaybeUninit::uninit())),
                pairwise: std::boxed::Box::leak(std::boxed::Box::new(
                    core::mem::MaybeUninit::uninit(),
                )),
                group: std::boxed::Box::leak(
                    std::boxed::Box::new(core::mem::MaybeUninit::uninit()),
                ),
            },
        },
        oer_protocols_ieee80211_core_roles_sta::machine::GroupCapacity::new(),
    )
}

struct Callbacks(oer_portable_crypto_software_aes::SoftwareAes128);
impl oer_protocols_ieee80211_core_roles_sta::machine::StaCallbacks for Callbacks {
    type AesEngine = oer_portable_crypto_software_aes::SoftwareAes128;
    fn nonce(&mut self) -> [u8; 32] {
        [0; 32]
    }
    fn aes_engine(&mut self) -> &mut Self::AesEngine {
        &mut self.0
    }
}

#[test]
fn a_station_builds_from_its_places_and_one_group_key() {
    let constructor: fn(_, _, _, _) -> _ = construct::<1>;
    core::hint::black_box(constructor);
}
