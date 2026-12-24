//! The pair of `hal_mac_tx_set_ppdu`: a queue's words of one PPDU, against the
//! unit's (`Mac::program_ppdu`), in each of the three formats.
//!
//! **The frame.** The vendor's function takes its queue's structure and a table
//! of TXOPs, and reads the frame through five structures more. The pair lays
//! them ([`given`]) with what a case needs, and zero elsewhere. SOURCE: Blobray
//! `function-records` of `libpp[hal_mac_tx.o]::hal_mac_tx_set_ppdu` and of
//! `mac_tx_set_plcp0`, `mac_tx_set_plcp1`, `mac_tx_set_htsig`, `mac_tx_set_hesig`,
//! `mac_tx_set_len`, `mac_tx_set_txop_q` and `mac_tx_set_pti` on
//! `pin:esp32s31/libpp`.
//!
//! **The operating system** is `mac-start`'s: the coexistence answers the
//! packet's priority with its event's number, one, and the log's calls return.
//!
//! What the vendor's function cannot be asked for: a control frame's rate apart
//! from the data's (it takes 24 Mb/s for each of these), and a spatial reuse
//! other than zero.
//!
//! What ours cannot be asked for: the 20 MHz part of a 40 MHz aggregate with a
//! count, an end and a length of its own. The vendor takes two of each, and
//! HT's case is an aggregate that fits both widths.
//!
//! **What no case runs**: an HT frame alone, an HE frame alone, a frame that
//! awaits no answer and a BlockAckReq; and the two branches in which ours parts
//! from the vendor by reading alone (2 and 3 of [`expected`]).

use core::num::NonZeroU16;

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Reg, Segment};
use oer_ip_espressif_wifi_mac_block::registers::{
    dictionaries::{FecCoding, GuardInterval, HtChannelWidth, Interface},
    he_su_signal_a1::GiLtf,
    pti::Txop,
};
use oer_ip_espressif_wifi_mac_block::{
    MacAifsn, MacBackoff, MacHeApepLength, MacHeBssColor, MacHeDcm, MacHeMcs, MacHeRate,
    MacHeSpatialReuse, MacHeTxFormat, MacHeTxParameters, MacHeTxProgram, MacHtLength, MacHtMcs,
    MacHtRate, MacHtTxFormat, MacHtTxParameters, MacHtTxProgram, MacKeyEntryIndex, MacLegacyLength,
    MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacMinimumMpduLength, MacTxControlFrame, MacTxDescriptorCount, MacTxKey, MacTxPowerCode,
    MacTxProgram as Program, MacTxProtection, MacTxPtiCount, MacTxQueueIndex, MacTxQueueSettings,
    MacTxTimeout, Pti, TxMic, TxPsdu,
};
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_memory_dma::DmaRef;
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::{U8, U16, U32};
use oer_soc_espressif_esp32s31_hal::layouts::WifiTxDmaDescriptor;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{with_unit, words};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Datum, Devices, Made, Pair, Start, Step, Structures, Unwritten, structure};

/// A PPDU of the pair, all on queue one under key entry 0x11.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Case {
    /// A station's MPDU of 287 octets at 54 Mb/s, answered by an ACK.
    NonHt,
    /// An access point's A-MPDU of four at MCS 5 with the short guard interval
    /// at 40 MHz, inside a TXOP that is held.
    Ht,
    /// A station's HE SU A-MPDU of four at MCS 7 with 3.2 us, LDPC and DCM, in a
    /// BSS of color 0x15, under software's HE Control. `mac_tx_set_hesig` stores
    /// a halfword of its stack, loads its word and keeps ten bits, all of them
    /// the halfword's: the case says what the other octets hold.
    He { unwritten: u8 },
}

/// The pair's cases: HE's twice, so that the same steps show that nothing uses
/// the unwritten octets.
const CASES: [Case; 4] = [
    Case::NonHt,
    Case::Ht,
    Case::He { unwritten: 0 },
    Case::He { unwritten: 0xff },
];

/// What each word reads first: ones, but the BSS color, which is
/// [`COLOR`] where the vendor reads it back.
const FILL: u32 = !(0x3f << 21) | COLOR.get() << 21;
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
        offset: Offset::new(rate.wrapping_mul(2)),
        value: u32::from_le_bytes([a, b, c, d]),
    }
}

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "mac-tx-program",
    vendor: "hal_mac_tx_set_ppdu",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::program_ppdu",
    start: Start::MacInstalled,
    arguments: |_| vec![(Reg::A0, QUEUE.get()), (Reg::A1, TXOPS.get())],
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: OPERATING_SYSTEM,
    data: &[
        powers(8, [0; 2], CONTROL_POWER),
        powers(12, NON_HT_POWER, [0; 2]),
        powers(20, [0; 2], HT_POWER),
        powers(22, [0; 2], HE_POWER),
        // The vendor's certification switch: zero asks for LDPC in HE. The ROM starts
        // it as one, for BCC (its data at 0x2f07fc50), and the certification's call
        // alone writes it.
        Datum {
            object: "esp_wifi_cert_tx_bcc",
            offset: Offset::new(0),
            value: 0,
        },
    ],
    stack: |case| match case {
        Case::NonHt | Case::Ht => Unwritten::Refused,
        Case::He { unwritten } => Unwritten::Holds(unwritten),
    },
    answers: super::Answers::Left,
    cases: &CASES,
    fill: FILL,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "the BSS color is the program's, not read back",
        "nothing is armed for a Trigger (read, not run)",
        "an RTS is asked for after the contention's words (read, not run)",
    ],
    expected: super::Expected::Call(expected),
};

/// Where the vendor's structures lie: the queue's, the frame's, its flags, its
/// peer, the table of TXOPs, the DMA descriptor and the buffer it points to. The
/// descriptor's low twenty bits are [`HEAD`]'s, which CONTROL takes.
const QUEUE: Address<Space> = Address::new(0xfffd_0000);
const FRAME: Address<Space> = Address::new(0xfffd_1000);
const FLAGS: Address<Space> = Address::new(0xfffd_2000);
const PEER: Address<Space> = Address::new(0xfffd_3000);
const TXOPS: Address<Space> = Address::new(0xfffd_4000);
const BUFFER: Address<Space> = Address::new(0xfffd_5000);
const DESCRIPTOR: Address<Space> = Address::new(0xffe1_2344);
const HEAD: u32 = 0x2f01_2344;

/// What a case puts into the vendor's structures.
struct Frame {
    /// The flags' first word: bit 31, HE; 30 and 19, an answer is awaited; 29, a
    /// TXOP is held; 22, an aggregate; 14, a QoS frame.
    flags: u32,
    /// The flags' word at +8: bit 15, 40 MHz.
    width: u32,
    /// The rate by the library's number.
    rate: u8,
    /// The key entry in bits 5:0, the interface in 7:6.
    key: u8,
    /// The GI and the HE-LTF.
    gi: u8,
    /// The flags' word at +48: bit 19, the BSS has a color; 16, software's HE
    /// Control; 15, DCM.
    he: u32,
    /// The buffer's first word: a non-HT PPDU's octets.
    octets: u32,
}

impl Case {
    const fn frame(self) -> Frame {
        const AGGREGATE: u32 = 1 << 22 | 1 << 14;
        match self {
            Self::NonHt => Frame {
                flags: 0,
                width: 0,
                rate: 12,
                key: 0x11,
                gi: 0,
                he: 0,
                octets: 0x123,
            },
            Self::Ht => Frame {
                flags: 1 << 29 | 1 << 19 | AGGREGATE,
                width: 1 << 15,
                rate: 31,
                key: 0x51,
                gi: 0,
                he: 0,
                octets: 0,
            },
            Self::He { .. } => Frame {
                flags: 1 << 31 | 1 << 30 | AGGREGATE,
                width: 0,
                rate: 33,
                key: 0x11,
                gi: 3,
                he: 1 << 19 | 1 << 16 | 1 << 15,
                octets: 0,
            },
        }
    }
}

/// The octets of an aggregate, and the least of one of its MPDUs.
const AGGREGATE_OCTETS: u32 = 0x1234;
const HT_LEAST: u16 = 300;
const HE_LEAST: u16 = 13;
const PRIORITY_COUNT: u16 = 0x789;
const HE_CONTROL: u32 = 0x1234_5678;

/// The vendor's structures for `case`, by the offsets it reads:
///
/// - the queue's: the frame at +0, the queue's number at +4, and at +29 the
///   list of a granted TXOP, 0xff for none;
/// - the frame's: the DMA descriptor at +4, two halves of the PPDU's length at
///   +20 and +22, its marks at +36, whose bit 12 is an aggregate's, the count at
///   +38, the peer at +44, the flags at +52;
/// - the flags': [`Frame`]'s, the packet's priority at +32 and its count at +34,
///   HE's least length at +40, the counts at +42 and +46, HE Control at +60;
/// - the peer's: HT's least length at +130;
/// - the first TXOP's: two counts of an end of frame at +64 and +65, the length
///   at +68.
fn given(case: Case) -> Vec<Segment> {
    let frame = case.frame();
    let [low, high, ..] = AGGREGATE_OCTETS.to_le_bytes();
    let mut segments = operating_system();
    segments.extend([
        structure(
            QUEUE,
            &[(0, &FRAME.get().to_le_bytes()), (4, &[1]), (29, &[0xff])],
        ),
        structure(
            FRAME,
            &[
                (4, &DESCRIPTOR.get().to_le_bytes()),
                (20, &[0, high]),
                (22, &[low, 0]),
                (36, &(1_u16 << 12).to_le_bytes()),
                (38, &[4]),
                (44, &PEER.get().to_le_bytes()),
                (52, &FLAGS.get().to_le_bytes()),
            ],
        ),
        structure(
            FLAGS,
            &[
                (0, &frame.flags.to_le_bytes()),
                (8, &frame.width.to_le_bytes()),
                (12, &[frame.rate]),
                (16, &[frame.key]),
                (32, &[6]),
                (34, &PRIORITY_COUNT.to_le_bytes()),
                (40, &HE_LEAST.to_le_bytes()),
                (42, &[4]),
                (46, &[4, frame.gi]),
                (48, &frame.he.to_le_bytes()),
                (60, &HE_CONTROL.to_le_bytes()),
            ],
        ),
        structure(PEER, &[(130, &HT_LEAST.to_le_bytes())]),
        structure(
            TXOPS,
            &[(64, &[1, 1]), (68, &AGGREGATE_OCTETS.to_le_bytes())],
        ),
        structure(DESCRIPTOR, &[(4, &BUFFER.get().to_le_bytes())]),
        structure(BUFFER, &[(0, &frame.octets.to_le_bytes())]),
    ]);
    segments
}

/// Ours for `case`. The queue's timeout and its contention are other procedures'
/// on both sides, and no case asks for a protection (3 of [`expected`]).
fn program(case: Case) -> Result<Program, String> {
    let queue = |interface| {
        Ok::<_, String>(MacTxQueueSettings {
            timeout: MacTxTimeout::time_units(U16::<11>::constant::<1>()),
            // The lesser of the packet's six and the coexistence's one.
            scheduler_priority: Pti::from_bits(U32::constant::<1>()),
            packet_priority: Pti::from_bits(U32::constant::<6>()),
            priority_count: MacTxPtiCount::new(PRIORITY_COUNT.into()).ok_or("the count")?,
            aifsn: MacAifsn::slots(U8::<4>::constant::<2>()),
            backoff: MacBackoff::slots(U16::<10>::constant::<1>()),
            interface,
            key: MacTxKey::entry(MacKeyEntryIndex::new(0x11).ok_or("the key")?),
        })
    };
    let code = |[primary, alternate]: [u8; 2]| {
        (MacTxPowerCode::new(primary), MacTxPowerCode::new(alternate))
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
        Case::NonHt => Program::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
            control,
            rate: MacLegacyRate::Ofdm54M,
            // 0x123 octets with the FCS.
            length: MacLegacyLength::of_psdu(TxPsdu::of(
                Length::<2304>::constant::<287>(),
                TxMic::None,
            )),
            data_power: code(NON_HT_POWER).0,
            response: MacLegacyTxResponse::Ack,
            queue: queue(Interface::Station)?,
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
        Case::He { .. } => {
            let (data_power_primary, data_power_alternate) = code(HE_POWER);
            Program::He(MacHeTxProgram::new(MacHeTxParameters {
                control,
                rate: MacHeRate {
                    mcs: MacHeMcs::Mcs7,
                    guard_interval_and_ltf: GiLtf::FourLtf3200ns,
                    fec_coding: FecCoding::Ldpc,
                    dcm: MacHeDcm::On,
                },
                format: MacHeTxFormat::Ampdu(four),
                apep_length: MacHeApepLength::octets(octets),
                bss_color: MacHeBssColor::from_bits(COLOR),
                spatial_reuse: MacHeSpatialReuse::code(U32::ZERO),
                software_he_control: Some(HE_CONTROL),
                data_power_primary,
                data_power_alternate,
                minimum_mpdu_length: least(HE_LEAST)?,
                queue: queue(Interface::Station)?,
            }))
        }
    })
}

fn run_ours<'c>(
    case: Case,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let program = program(case)?;
    with_unit(log, memories, |mac| {
        mac.program_ppdu(
            MacTxQueueIndex::One,
            DmaRef::<WifiTxDmaDescriptor>::model(HEAD),
            program,
        );
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// `MULTI_BSSID_CONTROL`, which holds the BSS color.
const BSS_COLOR_WORD: Offset = Offset::new(0x020);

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
///    `mac_tx_set_hesig` goes on into `mac_tx_set_tb`: for a TID of its bitmap it
///    enables the queue's answer to a Trigger, with the MPDUs' lengths and the
///    buffer status. Ours has no such step: the station announces no uplink by a
///    Trigger. Read, not run: HE's case has software's HE Control. SOURCE:
///    `BLOB_LIBPP_MAC_TX_SET_TB`.
/// 3. **An RTS is asked for after the contention's words.** For a frame whose flags
///    `ppCheckTxRTS` marked (bit 8), `mac_tx_set_plcp0` raises
///    `PROTECTION.SOFTWARE_RTS` inside this function. Ours clears it here for every
///    program, and `Mac::start_chain_mac_tx` raises it before the queue starts.
///    Read, not run: no case has the mark. SOURCE:
///    `BLOB_LIBPP_TX_PROTECTION_ARGUMENTS`.
///
/// Of the first, these two reads and no other: a third would stay expected, and the
/// pair parts.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let color = |step: &Step| {
        matches!(step, Step::Access(access)
            if (access.region, access.offset, access.direction)
                == (words::REGION, BSS_COLOR_WORD, Direction::Read))
    };
    let first = vendor
        .windows(2)
        .position(|pair| pair.iter().all(color))
        .map(|at| at..at.saturating_add(2));
    vendor
        .iter()
        .enumerate()
        .filter(|(at, _)| !first.as_ref().is_some_and(|reads| reads.contains(at)))
        .map(|(_, step)| *step)
        .collect()
}

#[cfg(test)]
mod tests;
