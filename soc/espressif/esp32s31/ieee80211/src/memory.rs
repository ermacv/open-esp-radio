//! What the memory of the radio follows from: the image's choice of it ([`WINDOW`], [`CHAIN`], [`Gathers`],
//! [`RING`]), whatever its role is, and what it takes of the interrupt table ([`Table`]).
//!
//! The memory itself is each role's own ([`radio_of_a_role`](crate::port)).

use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
use oer_ip_espressif_wifi_mac_block::transmit::longest_mpdu;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_portable_values_bounded::Set;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AmpduCapabilities, ChainLength, FormatWidths, Ieee80211Capabilities, LowerMacCapabilities,
    MpduOctets, PhyFormat, RateSupport, Support, SupportedChannel,
};
use oer_protocols_ieee80211_core_datapath::engine::{FragmentContext, Lending, ReceivePolicy};
use oer_protocols_ieee80211_core_datapath::heard::Shares as HeardShares;
use oer_protocols_ieee80211_core_datapath::network::Stands;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::LEAST_CONTEXTS;
use oer_protocols_ieee80211_runtime::station_alone::chains::Hears;
use oer_protocols_ieee80211_wire::data::DataHeaderTemplate;
use oer_protocols_network_contracts_ethernet::CopyPlace;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::capabilities::CAPS;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::received::{LONG_PLACE, longest_in};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{ClosedLine, units_per_interrupt};
use oer_soc_espressif_family_radio_ieee80211_policy::block_ack::RX_REORDER_GAP_TIMEOUT;

use crate::numbers::{CHAIN, Formats, Gathering, Gathers, Highest, LONG, RING, WINDOW};

/// What the radio takes of the interrupt table of its image.
pub trait Table: 'static {
    /// How a task below it, or beside it, wakes the data's level.
    type Notify: QueueNotify + 'static;
    /// The line of the MAC's handler, closed.
    type Line<'h>: ClosedLine;
    /// Where the network's task runs: below the data's level on its hart, or on the other.
    type Network: Stands;
    /// Where the data's level copies a frame for the network that it cannot lend.
    type Copied: CopyPlace + Send + 'static;
    /// What the image hears of the engine's decisions; `()` nothing.
    type Heard: Hears;
}

/// The staging places: a whole window behind a frame that is missing, the units that each network holds and those
/// of the controller, and one that is free, through which the ring is read. So none that was acknowledged is
/// refused for a missing one of its own TID.
pub const STAGING: usize = WINDOW + NETWORKS * UNITS + HEARD + 1;
/// The networks behind the radio, one a role. Each has units of its own, so one that is slow holds none of the other's.
const NETWORKS: usize = if cfg!(feature = "station-and-access-point") {
    2
} else {
    1
};
/// The receive side's buffers, one MPDU a buffer: the ring's, one for each staging place, and three spares.
pub(crate) const RECEIVED: usize = RING + STAGING + 3;
/// The buffers of the transmit side for the network's frames: a chain on the air, and one that is gathered meanwhile
/// where it is.
pub(crate) const IN_CHAINS: usize = Gathers::CHAINS * CHAIN;
/// The octets of a buffer.
pub(crate) const BUFFER: usize = 1_664;
/// The longest frame that is received, over several buffers: that of a long place, which the station's HT
/// Capabilities announce ([`ASSOCIATION`](crate::station::ASSOCIATION)).
pub const LONGEST_RECEIVED: usize = longest_in(LONG_PLACE);
/// The buffers of the receive side, for what the station announces.
pub const RECEIVE_BUFFERS: usize = RECEIVED;
/// A cell for every buffer beyond the ring's and for each long place.
pub const DOWN: usize = RECEIVED - RING + LONG;
/// The longest MPDU of a buffer, without its MIC and FCS.
pub const MPDU: usize = longest_mpdu(BUFFER);
/// The longest payload behind an Ethernet header.
pub const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;

/// The buffers that the network fills at once: a chain's, so that one way there and back brings the next
/// one, and four for a higher category, which so waits for no chain to be written; no more than there are.
pub const LENT: usize = if CHAIN + 4 < IN_CHAINS {
    CHAIN + 4
} else {
    IN_CHAINS
};
/// How many units of a PPDU come for one interrupt.
pub const TOLD: RxUnitsPerInterrupt = units_per_interrupt::<RING, WINDOW>();
/// The received units that the network has at once: as many as a pass brings, so that hardly any is copied for want
/// of a cell, and four at the least. With four for a pass of eight 12 of a hundred were copied, and with eight none
/// of a hundred.
///
/// SOURCE(esp32s31): `HW_S31_NETWORK_LANE_20261229`.
pub const UNITS: usize = if TOLD as usize > 4 { TOLD as usize } else { 4 };
/// Its places to copy into: of a unit with more MSDUs the rest follows as they are free again.
pub const COPIES: usize = 4;
/// The received units that the controller has at once.
pub const HEARD: usize = 4;
/// How its interfaces share them.
pub const HEARD_SHARES: HeardShares = HeardShares::constant::<2, 3, 4>();

/// The MSDUs that come in fragments, as many as a receiver has at least.
pub type Fragments = [FragmentContext; LEAST_CONTEXTS];

/// How the engine lends its buffers. A section lends half a chain: a grant is some 3 300 cycles and the
/// answer to one 6 700, so with as many answers it holds the data's level for 0.5 ms, while the ring
/// takes 32 full frames in 2.9 ms at HT40.
pub const LENDING: Lending = Lending {
    section: 16,
    left_free: 4,
};

/// The longest turn that the application's level was seen to take with a radio on it: a tracking pass of the PHY's that
/// calibrates, 19.7 ms.
///
/// SOURCE: HW_S31_PHY_STRETCHES_20261222.
const LONGEST_TURN: Duration = Duration::from_millis(20);
/// The turns in which a client's Message 4 may stand before its link opens: the one that is under way as it comes, that of
/// the application's network and radio between, and one more.
const TURNS_TO_A_LINK: u64 = 3;

/// What the receive half goes by.
pub const RECEIVE: ReceivePolicy = ReceivePolicy {
    late: Duration::from_millis(20),
    first: LONGEST_TURN.saturating_mul(TURNS_TO_A_LINK),
    gap: match NonZeroDuration::new(RX_REORDER_GAP_TIMEOUT) {
        Some(gap) => gap,
        None => panic!("a missing MPDU is waited for"),
    },
    reassembly: Duration::from_millis(500),
};

/// What the image takes of the port: HT at 20 and 40 MHz, HE where the image chose it, aggregates of its own
/// buffers.
pub struct Caps;
impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: FormatWidths {
            he: Highest::HE,
            ..CAPS.formats
        },
        rates: RateSupport {
            he_max_mcs: Highest::HE_MAX_MCS,
            // The station's element names no constellation of it, and its control chooses none.
            he_dcm: Support::Unsupported,
            ..CAPS.rates
        },
        ampdu: AmpduCapabilities {
            max_subframes: ChainLength::constant::<CHAIN>(),
            formats: if CHAIN > 1 {
                Highest::IN_CHAINS
            } else {
                Set::EMPTY
            },
            ..CAPS.ampdu
        },
        max_mpdu_length: MpduOctets::constant::<MPDU>(),
        ..CAPS
    };
}

/// The formats of [`Caps`].
pub const FORMATS: Set<PhyFormat> = {
    let without_he = PhyFormat::NonHt.set().union(PhyFormat::Ht.set());
    if Highest::HE.is_empty() {
        without_he
    } else {
        without_he.union(PhyFormat::He.set())
    }
};

/// The channels of the port.
pub(crate) type PortOn = SupportedChannel<Caps>;
