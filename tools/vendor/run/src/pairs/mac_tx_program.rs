//! The two pairs of `hal_mac_tx_set_ppdu`: a queue's words of one PPDU, against the
//! unit's (`TxQueues::program_ppdu`), in each of the three formats, and a beacon's
//! by the queue it goes on.
//!
//! **The frame.** The vendor's function takes its queue's structure and a table
//! of TXOPs, and reads the frame through five structures more. The pair lays
//! them ([`given`]) with what a case needs; at an octet that is not stated the function would stop. SOURCE: Blobray
//! `function-records` of `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu` and of
//! `mac_tx_set_plcp0`, `mac_tx_set_plcp1`, `mac_tx_set_htsig`, `mac_tx_set_hesig`,
//! `mac_tx_set_len`, `mac_tx_set_txop_q` and `mac_tx_set_pti` on
//! `pin:esp32s31/libpp`.
//!
//! **The operating system** is `mac-start`'s: the coexistence answers with the vendor's table, and
//! the log's calls return. The scheduler's priority is the lesser of the packet's, six here, and of
//! event one's, which is five.
//!
//! What the vendor's function cannot be asked for: a control frame's rate apart
//! from the data's (it takes 24 Mb/s for each of these), and a spatial reuse
//! other than zero.
//!
//! What ours cannot be asked for: the 20 MHz part of a 40 MHz aggregate with a
//! count, an end and a length of its own. The vendor takes two of each, and
//! HT's case is an aggregate that fits both widths.
//!
//! **What no case runs**: a chain of several frames that the vendor arms for a
//! Trigger, whose further entries of the table of lengths follow the first.

use core::num::NonZeroU16;
use oer_ip_espressif_wifi_mac_block::registers::{
    he_buffer_status_control, he_mpdu_length_tail, he_scratch, multi_bssid_control,
    multi_bssid_control_interface_1, protection, queue_control, software_bsr, timer,
};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_soc_espressif_esp32s31_testing_models::regions;

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Reg, Segment};
use oer_ip_espressif_wifi_mac_block::registers as words_of;
use oer_ip_espressif_wifi_mac_block::registers::{
    dictionaries::{FecCoding, GuardInterval, HtChannelWidth, Interface},
    he_su_signal_a1::GiLtf,
    pti::Txop,
};
use oer_ip_espressif_wifi_mac_block::{
    MacAifsn, MacBackoff, MacHeApepLength, MacHeBssColor, MacHeControl, MacHeDcm, MacHeMcs,
    MacHeRate, MacHeSpatialReuse, MacHeTxFormat, MacHeTxParameters, MacHeTxProgram, MacHtLength,
    MacHtMcs, MacHtRate, MacHtTxFormat, MacHtTxParameters, MacHtTxProgram, MacKeyEntryIndex,
    MacLegacyLength, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacMinimumMpduLength, MacTxControlFrame, MacTxDescriptorCount, MacTxKey,
    MacTxProgram as Program, MacTxProtection, MacTxPtiCount, MacTxQueueIndex, MacTxQueueSettings,
    MacTxTimeout, Pti, TxMic, TxPowerIndex, TxPsdu,
};
use oer_portable_machine_model::{Direction, JournalLog, offset};
use oer_portable_memory_dma::DmaRef;
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::{U8, U16, U32};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::CONTENDER_QUEUES;
use oer_soc_espressif_esp32s31_root::layouts::WifiTxDmaDescriptor;

use super::left_out::{Gone, left_out};
use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Datum, Devices, Made, Pair, Start, Step, Structures, Unwritten, structure, unused};
use crate::within::Within;

/// What answers a non-HT frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Ack,
    /// Nothing: the frame is a group's.
    None,
    /// A BlockAck: the frame is a BlockAckReq.
    BlockAck,
}

/// A PPDU of the pair under key entry 0x11, all on queue one but the beacon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Case {
    /// A station's MPDU of 287 octets at 54 Mb/s.
    NonHt(Answer),
    /// An access point's beacon of 287 octets at 54 Mb/s: a group's frame, on voice's queue
    /// with the vendor and on queue four with us.
    Beacon,
    /// An access point's A-MPDU of four at MCS 5 with the short guard interval
    /// at 40 MHz, inside a TXOP that is held.
    Ht,
    /// A station's MPDU of 287 octets at MCS 5 with the short guard interval at 20
    /// MHz.
    HtAlone,
    /// The same, for which an RTS is asked.
    HtUnderRts,
    /// A station's HE SU A-MPDU of four at MCS 7 with 3.2 us, LDPC and DCM, in a
    /// BSS of color 0x15, under software's HE Control. `mac_tx_set_hesig` stores
    /// a halfword of its stack, loads its word and keeps ten bits, all of them
    /// the halfword's: the case says what the other octets hold.
    He { unwritten: u8 },
    /// An HE SU PPDU of one MPDU, else as [`Self::He`].
    HeAlone,
    /// The same of an access point's interface.
    HeOfAnAccessPoint,
    /// The same without software's HE Control, of a traffic identifier. The vendor
    /// arms the queue for a Trigger where the identifier is among those of its
    /// limit, which is three here: 0, 5 and 7.
    HeWithoutControl { tid: u8 },
}

/// The pair's cases: HE's twice, so that the same steps show that nothing uses
/// the unwritten octets.
pub(super) const CASES: [Case; 12] = [
    Case::NonHt(Answer::Ack),
    Case::NonHt(Answer::None),
    Case::NonHt(Answer::BlockAck),
    Case::Ht,
    Case::HtAlone,
    Case::HtUnderRts,
    Case::He { unwritten: 0 },
    Case::He { unwritten: 0xff },
    Case::HeAlone,
    Case::HeOfAnAccessPoint,
    Case::HeWithoutControl { tid: 1 },
    Case::HeWithoutControl { tid: 0 },
];

/// What each word reads first: ones, but the BSS color, which is
/// [`COLOR`] where the vendor reads it back.
pub(super) const FILL: u32 =
    !multi_bssid_control::BSS_COLOR_MASK | COLOR.get() << multi_bssid_control::BSS_COLOR_START;
const COLOR: U32<6> = U32::constant::<0x15>();

/// The PHY's powers, two octets a rate, in the vendor's table: at 54 Mb/s, at
/// 24 Mb/s, which its control frame takes, and at the MCSs 5 and 7. Another
/// number each.
const POWERS: &str = "s_phy_get_max_pwr";
const NON_HT_POWER: [u8; 2] = [0x33, 0x34];
const CONTROL_POWER: [u8; 2] = [0x21, 0x22];
const HT_POWER: [u8; 2] = [0x31, 0x32];
const HE_POWER: [u8; 2] = [0x35, 0x36];

/// The word of the table that holds `first`, a rate of an even number, and the
/// rate after it.
const fn powers(rate: u32, first: [u8; 2], second: [u8; 2]) -> Datum {
    let ([a, b], [c, d]) = (first, second);
    Datum {
        object: POWERS,
        offset: Within::START.of_element(rate, 2),
        value: u32::from_le_bytes([a, b, c, d]),
    }
}

/// The vendor's data: his powers and his switch of the certification.
pub(super) const DATA: &[Datum] = &[
    powers(8, [0; 2], CONTROL_POWER),
    powers(12, NON_HT_POWER, [0; 2]),
    powers(20, [0; 2], HT_POWER),
    powers(22, [0; 2], HE_POWER),
    // The vendor's certification switch: zero asks for LDPC in HE. The ROM starts
    // it as one, for BCC (its data at 0x2f07fc50), and the certification's call
    // alone writes it.
    Datum {
        object: "esp_wifi_cert_tx_bcc",
        offset: Within::START,
        value: 0,
    },
];

/// What the vendor's stack holds where nothing wrote it.
pub(super) fn unwritten(case: Case) -> Unwritten {
    match case {
        Case::NonHt(_) | Case::Beacon | Case::Ht | Case::HtAlone | Case::HtUnderRts => {
            Unwritten::Refused
        }
        Case::He { unwritten } => Unwritten::Holds(unwritten),
        Case::HeAlone | Case::HeOfAnAccessPoint | Case::HeWithoutControl { .. } => {
            Unwritten::Holds(0)
        }
    }
}

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "mac-tx-program",
    vendor: "hal_mac_tx_set_ppdu",
    ours: "oer_ip_espressif_wifi_mac_block::transmit::TxQueues::program_ppdu",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| vec![(Reg::A0, QUEUE.get()), (Reg::A1, TXOPS.get())],
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    data: DATA,
    stack: unwritten,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::Its {
        fills: &[FILL],
        why: "the vendor reads the BSS color and its enable back, and there they are the program's: ones but for the color",
    },
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the BSS color is the program's, not read back",
        "nothing is armed for a Trigger",
        "an RTS is asked for after the contention's words",
    ],
    expected: super::Expected::Case(expected),
};

/// The pair of a beacon, which the vendor's function is given for voice's queue and ours for queue
/// four. A whole run does not say of a call whether the frame was a beacon.
pub const BEACON: Pair<Case> = Pair {
    name: "beacon-queue",
    cases: &[Case::Beacon],
    starts: super::Starts::ZerosAndOnes,
    differences: &["a beacon goes on queue four, not on voice's"],
    expected: super::Expected::Case(expected_of),
    ..PAIR
};

/// Where the vendor's structures lie: the queue's, the frame's, its flags, its
/// peer, the table of TXOPs, the DMA descriptor and the buffer it points to. The
/// descriptor's low twenty bits are [`HEAD`]'s, which CONTROL takes.
const QUEUE: Address<Space> = Address::new(0xfffd_0000);
pub(super) const FRAME: Address<Space> = Address::new(0xfffd_1000);
pub(super) const FLAGS: Address<Space> = Address::new(0xfffd_2000);
const PEER: Address<Space> = Address::new(0xfffd_3000);
const TXOPS: Address<Space> = Address::new(0xfffd_4000);
const BUFFER: Address<Space> = Address::new(0xfffd_5000);
const DESCRIPTOR: Address<Space> = Address::new(0xffe1_2344);
const HEAD: u32 = 0x2f01_2344;
/// The firmware's configuration, which the vendor reads through a pointer that the
/// installation leaves at zero.
const CONFIGURATION: Address<Space> = Address::new(0);

/// The bits of the vendor's own structures, which are no register's.
mod flag {
    // The flags' first word.
    /// An HE frame.
    pub const HE: u32 = 1 << 31;
    /// An HE frame is answered by an ACK or, an aggregate, by a BlockAck.
    pub const HE_ANSWERED: u32 = 1 << 30;
    /// A TXOP is held.
    pub const TXOP: u32 = 1 << 29;
    /// An aggregate.
    pub const AGGREGATE: u32 = 1 << 22;
    /// A BlockAck answers a frame without HE.
    pub const BLOCK_ACK: u32 = 1 << 19;
    /// A QoS frame.
    pub const QOS: u32 = 1 << 14;
    /// An RTS goes first.
    pub const RTS: u32 = 1 << 8;
    /// The frame is a group's.
    pub const GROUP: u32 = 1 << 1;

    /// The frame's marks: an A-MPDU.
    pub const A_MPDU: u16 = 1 << 12;
    /// The flags' word at +8: 40 MHz.
    pub const MHZ_40: u32 = 1 << 15;

    // The flags' word at +48.
    /// The BSS has a color.
    pub const COLOR: u32 = 1 << 19;
    /// Software's HE Control.
    pub const SOFTWARE_HE_CONTROL: u32 = 1 << 16;
    /// DCM.
    pub const DCM: u32 = 1 << 15;
}

/// What a case puts into the vendor's structures.
pub(super) struct Frame {
    /// The flags' first word, of [`flag`]. A frame without HE awaits an ACK with
    /// [`flag::HE_ANSWERED`], [`flag::BLOCK_ACK`] and [`flag::GROUP`] clear.
    flags: u32,
    /// The frame's marks: [`flag::A_MPDU`].
    marks: u16,
    /// The PPDU's MPDUs.
    count: u8,
    /// The traffic identifier.
    tid: u8,
    /// The ends of a frame that the TXOP's entry counts: one for an aggregate and
    /// for HE's MPDU alone, none for HT's. SOURCE: the vendor's own firmware,
    /// `HIL_VENDOR_HT20_MCS0_SINGLE_PPDU_2026_07_29`, `HIL_VENDOR_HT_AMPDU_PPDU` and
    /// `HIL_VENDOR_HE20_MCS0_DCM_RAW_2026_07_29`. A frame without HT has no use of it.
    pub(super) ends: u8,
    /// The flags' word at +8: [`flag::MHZ_40`].
    width: u32,
    /// The rate by the library's number.
    rate: u8,
    /// The key entry in bits 5:0, the interface in 7:6.
    key: u8,
    /// The GI and the HE-LTF.
    gi: u8,
    /// The flags' word at +48: [`flag::COLOR`], [`flag::SOFTWARE_HE_CONTROL`], [`flag::DCM`].
    he: u32,
    /// Software's HE Control.
    he_control: u32,
    /// The buffer's first word: the octets of a frame that is no aggregate's.
    octets: u32,
}

impl Frame {
    /// The interface of the key's octet, in the octet at +18 of the flags: bits 19:18 of the word at +16.
    pub(super) const fn interface(&self) -> u8 {
        self.key >> 6 << 2
    }
}

impl Case {
    /// The queue that the vendor gives the frame. A beacon has the TID 7, whose queue is voice's.
    ///
    /// SOURCE: complete `libnet80211[ieee80211_output.o]::ieee80211_set_tx_desc` +0x96..0xa6 and
    /// `libnet80211[ieee80211_output.o]::ieee80211_beacon_alloc` +0x260 on `pin:esp32s31/libnet80211`.
    const fn vendor_queue(self) -> MacTxQueueIndex {
        match self {
            Self::Beacon => MacTxQueueIndex::Zero,
            _ => MacTxQueueIndex::One,
        }
    }

    /// The queue that the port gives it: a beacon's is the driver's own.
    fn our_queue(self) -> MacTxQueueIndex {
        match self {
            Self::Beacon => CONTENDER_QUEUES.beacon.read(&MacTxQueueIndex::ALL),
            _ => MacTxQueueIndex::One,
        }
    }

    pub(super) const fn frame(self) -> Frame {
        const AGGREGATE: u32 = flag::AGGREGATE | flag::QOS;
        const ANSWERED_HE: u32 = flag::HE | flag::HE_ANSWERED;
        /// A station's MPDU alone, at 54 Mb/s.
        const ALONE: Frame = Frame {
            flags: 0,
            marks: 0,
            count: 1,
            tid: 0,
            ends: 0,
            width: 0,
            rate: 12,
            key: 0x11,
            gi: 0,
            he: 0,
            he_control: 0,
            octets: ONE_OCTETS,
        };
        /// An HE one under software's HE Control.
        const HE_ALONE: Frame = Frame {
            flags: ANSWERED_HE | flag::QOS,
            ends: 1,
            rate: 33,
            gi: 3,
            he: flag::COLOR | flag::SOFTWARE_HE_CONTROL | flag::DCM,
            he_control: HE_CONTROL,
            ..ALONE
        };
        match self {
            Self::NonHt(answer) => Frame {
                flags: match answer {
                    Answer::Ack => 0,
                    Answer::None => flag::GROUP,
                    Answer::BlockAck => flag::BLOCK_ACK,
                },
                ..ALONE
            },
            Self::Beacon => Frame {
                flags: flag::GROUP,
                key: 0x51,
                ..ALONE
            },
            Self::Ht => Frame {
                flags: flag::TXOP | flag::BLOCK_ACK | AGGREGATE,
                marks: flag::A_MPDU,
                count: 4,
                ends: 1,
                width: flag::MHZ_40,
                rate: 31,
                key: 0x51,
                octets: 0,
                ..ALONE
            },
            Self::HtAlone => Frame {
                flags: flag::QOS,
                rate: 31,
                ..ALONE
            },
            Self::HtUnderRts => Frame {
                flags: flag::QOS | flag::RTS,
                rate: 31,
                ..ALONE
            },
            Self::He { .. } => Frame {
                flags: ANSWERED_HE | AGGREGATE,
                marks: flag::A_MPDU,
                count: 4,
                octets: 0,
                ..HE_ALONE
            },
            Self::HeAlone => HE_ALONE,
            Self::HeOfAnAccessPoint => Frame {
                key: 0x51,
                ..HE_ALONE
            },
            Self::HeWithoutControl { tid } => Frame {
                tid,
                he: flag::COLOR | flag::DCM,
                he_control: 0,
                ..HE_ALONE
            },
        }
    }
}

/// The octets of an aggregate, and the least of one of its MPDUs.
pub(super) const AGGREGATE_OCTETS: u32 = 0x1234;
/// Those of a frame alone, its FCS among them.
const ONE_OCTETS: u32 = 291;
const HT_LEAST: u16 = 300;
const HE_LEAST: u16 = 13;
const MSDU_OCTETS: u16 = 257;
const PRIORITY_COUNT: u16 = 0x789;
const HE_CONTROL: u32 = 0x1234_5678;

/// The vendor's structures for `case`, by the offsets it reads:
///
/// - the queue's: the frame at +0, the queue's number at +4, and at +29 the
///   list of a granted TXOP, 0xff for none;
/// - the frame's: the first and the last DMA descriptor at +4 and +8, two halves of
///   the PPDU's length at +20 and +22, its MSDU's octets at +34, its marks at +36,
///   the count at +38, the peer at +44, the next frame at +48, none, the flags at
///   +52;
/// - the flags': [`Frame`]'s, no cipher or lane behind the key at +16, the identifier at +4, the packet's priority at +32 and its count at +34,
///   HE's least length at +40, the counts at +42 and +46, HE Control at +60;
/// - the peer's: HT's least length at +130;
/// - the first TXOP's: two counts of an end of frame at +64 and +65, the length
///   at +68;
/// - the last descriptor's end of a frame, bit 30 of its first word;
/// - the buffer's: the frame's octets in the first word, and no delimiters in the second;
/// - the configuration's: how many traffic identifiers an answer to a Trigger may
///   hold, at +92.
fn given(case: Case) -> Vec<Segment> {
    given_with(case, DESCRIPTOR)
}

/// The same with the frame's DMA descriptor at `descriptor`.
pub(super) fn given_with(case: Case, descriptor: Address<Space>) -> Vec<Segment> {
    let frame = case.frame();
    let [low, high, ..] = AGGREGATE_OCTETS.to_le_bytes();
    let mut segments = operating_system();
    segments.extend([
        structure(
            QUEUE,
            &[
                (0, &FRAME.get().to_le_bytes()),
                (4, &[case.vendor_queue() as u8]),
                (29, &[0xff]),
            ],
        ),
        structure(
            FRAME,
            &[
                (4, &descriptor.get().to_le_bytes()),
                (8, &descriptor.get().to_le_bytes()),
                (20, &[0, high]),
                (22, &[low, 0]),
                (27, unused(1)),
                (34, &MSDU_OCTETS.to_le_bytes()),
                (36, &frame.marks.to_le_bytes()),
                (38, &[frame.count]),
                (39, unused(1)),
                (44, &PEER.get().to_le_bytes()),
                (48, &[0; 4]),
                (52, &FLAGS.get().to_le_bytes()),
            ],
        ),
        structure(
            FLAGS,
            &[
                (0, &frame.flags.to_le_bytes()),
                (4, &[frame.tid]),
                (5, unused(3)),
                (8, &frame.width.to_le_bytes()),
                (12, &[frame.rate]),
                // The interface in bits 19:18 too, by which HE's direction and color go.
                (16, &[frame.key, 0, frame.interface(), 0]),
                (32, &[6]),
                (34, &PRIORITY_COUNT.to_le_bytes()),
                (40, &HE_LEAST.to_le_bytes()),
                (42, &[frame.count]),
                (46, &[frame.count, frame.gi]),
                (48, &frame.he.to_le_bytes()),
                (52, unused(4)),
                (60, &frame.he_control.to_le_bytes()),
            ],
        ),
        structure(
            PEER,
            &[
                (130, &HT_LEAST.to_le_bytes()),
                (134, unused(1)),
                (148, unused(4)),
            ],
        ),
        structure(
            TXOPS,
            &[
                (64, &[frame.ends; 2]),
                (68, &AGGREGATE_OCTETS.to_le_bytes()),
            ],
        ),
        structure(
            descriptor,
            &[
                (0, &(1_u32 << 30).to_le_bytes()),
                (4, &BUFFER.get().to_le_bytes()),
            ],
        ),
        structure(CONFIGURATION, &[(0, unused(1)), (92, &[3])]),
        structure(BUFFER, &[(0, &frame.octets.to_le_bytes()), (4, &[0; 4])]),
    ]);
    segments
}

/// The frame alone: 287 octets and its FCS.
const ONE: TxPsdu<2304> = TxPsdu::of(Length::<2304>::constant::<287>(), TxMic::None);

/// Ours for `case`. The queue's timeout and its contention are other procedures'
/// on both sides, and ours leaves a protection to the start (3 of [`expected`]).
fn program(case: Case) -> Result<Program, String> {
    program_within(case, U16::constant::<1>())
}

/// The same with `timeout` for the queue's, in time units.
pub(super) fn program_within(case: Case, timeout: U16<11>) -> Result<Program, String> {
    let queue = |interface| {
        Ok::<_, String>(MacTxQueueSettings {
            timeout: MacTxTimeout::time_units(timeout),
            // The lesser of the packet's six and the coexistence's one.
            scheduler_priority: Pti::from_bits(U32::constant::<5>()),
            packet_priority: Pti::from_bits(U32::constant::<6>()),
            priority_count: MacTxPtiCount::from_bits(
                U32::new(PRIORITY_COUNT.into()).map_err(|_| "the count")?,
            ),
            aifsn: MacAifsn::slots(U8::<4>::constant::<2>()),
            backoff: MacBackoff::slots(U16::<10>::constant::<1>()),
            interface,
            key: MacTxKey::entry(MacKeyEntryIndex::constant::<0x11>()),
        })
    };
    let code = |[primary, alternate]: [u8; 2]| {
        (
            TxPowerIndex::of_code(primary),
            TxPowerIndex::of_code(alternate),
        )
    };
    let (power_primary, power_alternate) = code(CONTROL_POWER);
    let control = MacTxControlFrame {
        protection: MacTxProtection::None,
        rate: MacLegacyRate::Ofdm24M,
        power_primary,
        power_alternate,
    };
    let four = MacTxDescriptorCount::of_head_and(Length::<31>::constant::<3>());
    let octets = u16::try_from(AGGREGATE_OCTETS)
        .ok()
        .and_then(NonZeroU16::new)
        .ok_or("the aggregate's length")?;
    let least = |least: u16| {
        U32::new(least.into())
            .map(MacMinimumMpduLength::octets)
            .map_err(|_| "the least length")
    };
    Ok(match case {
        Case::NonHt(answer) => Program::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
            control,
            rate: MacLegacyRate::Ofdm54M,
            length: MacLegacyLength::of_psdu(ONE),
            data_power: code(NON_HT_POWER).0,
            response: match answer {
                Answer::Ack => MacLegacyTxResponse::Ack,
                Answer::None => MacLegacyTxResponse::None,
                Answer::BlockAck => MacLegacyTxResponse::BlockAck,
            },
            queue: queue(Interface::Station)?,
        })),
        Case::Beacon => Program::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
            control,
            rate: MacLegacyRate::Ofdm54M,
            length: MacLegacyLength::of_psdu(ONE),
            data_power: code(NON_HT_POWER).0,
            response: MacLegacyTxResponse::None,
            queue: queue(Interface::AccessPoint)?,
        })),
        Case::Ht => {
            let (data_power_primary, data_power_alternate) = code(HT_POWER);
            Program::Ht(MacHtTxProgram::new(MacHtTxParameters {
                control,
                rate: MacHtRate {
                    mcs: MacHtMcs::Mcs5,
                    guard_interval: GuardInterval::Short,
                    channel_width: HtChannelWidth::Mhz40,
                },
                format: MacHtTxFormat::Ampdu(four),
                length: MacHtLength::octets(octets),
                data_power_primary,
                data_power_alternate,
                minimum_mpdu_length: least(HT_LEAST)?,
                txop: Txop::Held,
                queue: queue(Interface::AccessPoint)?,
            }))
        }
        Case::HtAlone | Case::HtUnderRts => {
            let (data_power_primary, data_power_alternate) = code(HT_POWER);
            Program::Ht(MacHtTxProgram::new(MacHtTxParameters {
                control: MacTxControlFrame {
                    protection: match case {
                        Case::HtUnderRts => MacTxProtection::RtsCts,
                        _ => MacTxProtection::None,
                    },
                    ..control
                },
                rate: MacHtRate {
                    mcs: MacHtMcs::Mcs5,
                    guard_interval: GuardInterval::Short,
                    channel_width: HtChannelWidth::Mhz20,
                },
                format: MacHtTxFormat::SingleMpdu,
                length: MacHtLength::of_psdu(ONE),
                data_power_primary,
                data_power_alternate,
                minimum_mpdu_length: least(HT_LEAST)?,
                txop: Txop::None,
                queue: queue(Interface::Station)?,
            }))
        }
        Case::He { .. }
        | Case::HeAlone
        | Case::HeOfAnAccessPoint
        | Case::HeWithoutControl { .. } => {
            let (data_power_primary, data_power_alternate) = code(HE_POWER);
            Program::He(MacHeTxProgram::new(MacHeTxParameters {
                control,
                rate: MacHeRate {
                    mcs: MacHeMcs::Mcs7,
                    guard_interval_and_ltf: GiLtf::FourLtf3200ns,
                    fec_coding: FecCoding::Ldpc,
                    dcm: MacHeDcm::On,
                },
                format: match case {
                    Case::He { .. } => MacHeTxFormat::Ampdu(four),
                    _ => MacHeTxFormat::Smpdu,
                },
                apep_length: MacHeApepLength::octets(octets),
                bss_color: MacHeBssColor::from_bits(COLOR),
                spatial_reuse: MacHeSpatialReuse::code(U32::ZERO),
                software_he_control: match case {
                    Case::HeWithoutControl { .. } => None,
                    _ => Some(MacHeControl(HE_CONTROL)),
                },
                data_power_primary,
                data_power_alternate,
                minimum_mpdu_length: least(HE_LEAST)?,
                queue: queue(match case {
                    Case::HeOfAnAccessPoint => Interface::AccessPoint,
                    _ => Interface::Station,
                })?,
            }))
        }
    })
}

fn run_ours<'c>(
    case: Case,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let program = program(case)?;
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            mac.transmit().program_ppdu(
                case.our_queue(),
                DmaRef::<WifiTxDmaDescriptor>::model(HEAD),
                program,
            );
        },
    );
    Ok(Made::accesses(log))
}

/// `MULTI_BSSID_CONTROL`, which holds the BSS color.
const BSS_COLOR_WORD: Offset = offset!(multi_bssid_control::OFFSET);
/// The same of interface one.
const ACCESS_POINT_COLOR_WORD: Offset = offset!(multi_bssid_control_interface_1::OFFSET);
/// Queue one's `PROTECTION`, and in it the RTS that software asks for.
pub(super) const PROTECTION: Offset = offset!(protection::OFFSET + 6 * protection::STRIDE);
pub(super) const SOFTWARE_RTS: u32 = protection::SOFTWARE_RTS_MASK;

/// The vendor's steps that ours leaves out for `case`, by the items of [`expected`]: an HE PPDU has the color's two
/// reads, and one of a traffic identifier of the vendor's limit is armed for a Trigger.
pub(super) fn gone(case: Case) -> Vec<Gone> {
    let color = Gone::Read((regions::wifi_mac::REGION, BSS_COLOR_WORD));
    match case {
        Case::NonHt(_) | Case::Beacon | Case::Ht | Case::HtAlone | Case::HtUnderRts => Vec::new(),
        Case::He { .. } | Case::HeAlone => vec![color; 2],
        Case::HeOfAnAccessPoint => {
            vec![Gone::Read((regions::wifi_mac::REGION, ACCESS_POINT_COLOR_WORD)); 2]
        }
        Case::HeWithoutControl { tid } => {
            let mut gone = vec![color; 2];
            if LIMIT.contains(&tid) {
                gone.extend(ARMED);
            }
            gone
        }
    }
}

/// The traffic identifiers of the vendor's limit, three, for which he arms a queue.
/// SOURCE: `BLOB_LIBPP_MAC_TX_SET_TB`.
const LIMIT: [u8; 3] = [0, 5, 7];

/// What the vendor does to queue one for a Trigger, with one frame: its
/// `QUEUE_CONTROL` read, the MU EDCA timer enabled, the tail and the entry of the
/// table of lengths, `QUEUE_CONTROL` stored, the software's BSR, its validity.
/// SOURCE: `BLOB_LIBPP_MAC_TX_SET_TB`.
const ARMED: [Gone; 7] = {
    const fn at(offset: Offset) -> super::left_out::Place {
        (regions::wifi_mac::REGION, offset)
    }
    // The words of the queues go down from queue seven's, so queue one's is the last but one.
    const CONTROL: Offset = offset!(queue_control::OFFSET + 6 * queue_control::STRIDE);
    [
        Gone::Read(at(CONTROL)),
        Gone::Change {
            place: at(offset!(timer::OFFSET + timer::STRIDE)),
            clears: 0,
            sets: TIMER_ENABLE,
        },
        // The list's end is its first entry.
        Gone::Change {
            place: at(offset!(
                he_mpdu_length_tail::OFFSET + 6 * he_mpdu_length_tail::STRIDE
            )),
            clears: 0x3f,
            sets: 0,
        },
        // The first entry of queue one's part, and the queue's configuration, as the vendor builds them for this frame.
        Gone::Store {
            place: at(offset!(he_scratch::OFFSET + 64 * he_scratch::STRIDE)),
            value: he_scratch::NEXT_LINK_MASK | ONE_OCTETS,
        },
        Gone::Store {
            place: at(CONTROL),
            value: 0x101c,
        },
        // The octets that wait, twenty bits: the frame's own.
        Gone::Change {
            place: at(offset!(software_bsr::OFFSET + software_bsr::STRIDE)),
            clears: software_bsr::VALUE_MASK,
            sets: MSDU_OCTETS as u32,
        },
        Gone::Change {
            place: at(offset!(he_buffer_status_control::OFFSET)),
            clears: 0,
            sets: QUEUE_ONE,
        },
    ]
};

/// The enable of a queue's MU EDCA timer, and queue one's bit of the software's BSRs that are valid.
const TIMER_ENABLE: u32 = timer::ENABLE_MASK;
const QUEUE_ONE: u32 = he_buffer_status_control::VALID_1_MASK;

/// The PPDU that is armed for a Trigger, from words in which neither [`TIMER_ENABLE`] nor [`QUEUE_ONE`] stands: from
/// [`FILL`] both do, and that the vendor sets them would not show.
pub const TRIGGER: Pair<Case> = Pair {
    name: "mac-tx-program-trigger",
    cases: &[Case::HeWithoutControl { tid: 0 }],
    starts: super::Starts::Its {
        fills: &[FILL & !(TIMER_ENABLE | QUEUE_ONE)],
        why: "as `mac-tx-program`, with the bits clear that the vendor arms a Trigger by",
    },
    ..PAIR
};

/// The words of a hardware queue: a group of the contention's and one of the vector's, each by the
/// first queue's first word and the octets from a queue's group to the next one's. Queue seven has
/// the first group, so queue `n` has the one that is `7 - n` further.
const CONTENTION: (Offset, Offset) = (
    offset!(words_of::protection::OFFSET),
    offset!(words_of::protection::STRIDE),
);
const VECTOR: (Offset, Offset) = (
    offset!(words_of::plcp1::OFFSET),
    offset!(words_of::plcp1::STRIDE),
);

/// Where a word of queue `from` lies for queue `to`; none where it is no word of `from`'s.
fn moved(offset: Offset, from: MacTxQueueIndex, to: MacTxQueueIndex) -> Option<Offset> {
    let bank = |queue: MacTxQueueIndex| 7_u32.wrapping_sub(queue as u32);
    [CONTENTION, VECTOR]
        .into_iter()
        .find_map(|(first, stride)| {
            let group = |queue| {
                first
                    .get()
                    .wrapping_add(bank(queue).wrapping_mul(stride.get()))
            };
            let within = offset.get().wrapping_sub(group(from));
            (within < stride.get()).then(|| Offset::new(group(to).wrapping_add(within)))
        })
}

/// [`expected`], and one difference more, [`BEACON`]'s: **a beacon goes on queue four, not on
/// voice's**, so that it waits for no chain of voice's. Each step on a word of voice's queue is on
/// the same word of queue four's, and none of voice's is touched. SOURCE:
/// `HW_WIFIMAC_EIGHT_TX_QUEUES_ALIKE_20261227`.
fn expected_of(case: Case, vendor: &[Step]) -> Vec<Step> {
    let mut steps = expected(case, vendor);
    for step in &mut steps {
        if let Step::Access(access) = step
            && access.region == regions::wifi_mac::REGION
            && let Some(offset) = moved(access.offset, case.vendor_queue(), case.our_queue())
        {
            access.offset = offset;
        }
    }
    steps
}

/// How ours differs from the vendor's:
///
/// 1. **The BSS color is the program's, not read back.** `mac_tx_set_hesig` asks
///    `hal_he_get_bss_color`, which reads the word twice, the enable and then the
///    color. Ours is told the color with the program, by the association that
///    wrote the word: a register the code wrote is not read again to learn what
///    it was told. The word the color goes into is the same. SOURCE: Blobray
///    `function-records` of both on `pin:esp32s31/libpp`.
/// 2. **Nothing is armed for a Trigger.** Without software's HE Control (bit 16 of
///    the flags' +48 clear), which is each HE PPDU the port sends,
///    `mac_tx_set_hesig` goes on into `mac_tx_set_tb`: for a TID of its limit it
///    lets the chain go as the answer to a Trigger ([`ARMED`]). Ours has no such
///    step: no chain of the port goes as the answer to a Trigger. SOURCE: `BLOB_LIBPP_MAC_TX_SET_TB`.
/// 3. **An RTS is asked for after the contention's words.** For a frame whose flags
///    `ppCheckTxRTS` marked (bit 8), `mac_tx_set_plcp0` raises
///    `PROTECTION.SOFTWARE_RTS` inside this function. Ours clears it here for every
///    program, and `Mac::start_chain_mac_tx` raises it before the queue starts. So
///    the word holds zero in that bit from its first store on. SOURCE:
///    `BLOB_LIBPP_TX_PROTECTION_ARGUMENTS`.
pub(super) fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let mut asked = None;
    left_out(vendor, &gone(case))
        .into_iter()
        .map(|step| match step {
            Step::Access(mut access)
                if access.region == regions::wifi_mac::REGION && access.offset == PROTECTION =>
            {
                if access.direction == Direction::Write && asked.is_none() {
                    asked = Some(access.value & SOFTWARE_RTS != 0);
                }
                if asked == Some(true) {
                    access.value &= !SOFTWARE_RTS;
                }
                Step::Access(access)
            }
            step => step,
        })
        .collect()
}

#[cfg(test)]
mod tests;
