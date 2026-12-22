//! The pair of `ppProcTxSecFrame`'s HT branch: the empty delimiters the
//! ROM counts for one subframe of an HT A-MPDU against the ones our device
//! counts when it links the frame ([`Free::link_aggregate`]).
//!
//! Both sides work over memory alone. The vendor's function takes the frame
//! as its descriptor block, which names the frame's flags, its peer, its
//! DMA descriptor and through that its TX metadata entry, whose two octets
//! `DELI_NUM` and `CBW40_DELI_NUM` it writes. SOURCE: Blobray
//! `function-records` of `ppProcTxSecFrame` on `pin:esp32s31/rom` for every
//! offset below.

use core::mem::MaybeUninit;

use oer_chips_esp32s31_hal::layouts::WifiTxMetadataEntryMut;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::HostDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TxInstallation, TxMic, TxPlace, TxPsdu,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MAC_TX_POWER_RATE_COUNT, MacLegacyLength, MacLegacyRate, MacLegacyTxParameters,
    MacLegacyTxProgram, MacLegacyTxResponse, MacMinimumMpduLength, MacTxControlFrame,
    MacTxPowerCode, MacTxPowerPair, MacTxPowerTable, MacTxProgram, MacTxProtection,
    MacTxQueueSettings,
};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxQueues;
use oer_chips_esp32s31_hal::system::memory::dma_static::Placed;
use oer_chips_esp32s31_radio_ieee80211_port::transmit::{
    Programmed, ProgrammedAggregate, QueueProgram, Solicits, TX_QUEUES, TxAir, TxAmpdu, TxDevice,
    TxFrame, TxIndication, TxLink,
};
use oer_chips_esp32s31_testing_models::host_idle::HostIdle;
use oer_chips_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_chips_esp32s31_testing_models::phy::pbus::{PbusScript, WifiBaseband};
use oer_chips_family_radio_ieee80211_transmit_book::{Device as _, Free as _};
use oer_portable_address_space::{Address, Image as Space, Offset};
use oer_portable_bounded::bits::U32;
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_protocols_ieee80211_contracts_port::PhyRate;
use oer_protocols_ieee80211_contracts_port::owner::Station;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_tools_analysis_journal_run::planes::Mark;
use oer_tools_analysis_riscv_execute::{Contents, Memory, Reg, Segment};
use oer_tools_test_journal::{AsWritten, JournalLog};

use super::{Devices, Made, Pair, Start, Step, Structures};

/// One case: the rate the aggregate is sent at, the recipient's minimum
/// start spacing, and the octets of the frame's PSDU, its FCS among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub rate: Rate,
    pub spacing: Spacing,
    pub psdu: u16,
}

/// A rate, by what a symbol of it carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rate {
    /// 6.5 Mb/s: 26 bits a symbol of 4 us.
    Ht20Mcs0,
    /// 72.2 Mb/s: 260 bits a symbol of 3.6 us.
    Ht20Mcs7ShortGi,
    /// 150 Mb/s: 540 bits a symbol of 3.6 us.
    Ht40Mcs7ShortGi,
}

impl Rate {
    /// The bits of a symbol and its length in tenths of a microsecond
    /// (IEEE Std 802.11-2020, Tables 19-27 and 19-31).
    const fn symbol(self) -> (u32, u32) {
        match self {
            Self::Ht20Mcs0 => (26, 40),
            Self::Ht20Mcs7ShortGi => (260, 36),
            Self::Ht40Mcs7ShortGi => (540, 36),
        }
    }

    /// The rate as the product names it.
    fn wire(self) -> Option<HtRate> {
        let (mcs, bandwidth, guard_interval) = match self {
            Self::Ht20Mcs0 => (0, PpduBandwidth::Mhz20, HtGuardInterval::Normal),
            Self::Ht20Mcs7ShortGi => (7, PpduBandwidth::Mhz20, HtGuardInterval::Short),
            Self::Ht40Mcs7ShortGi => (7, PpduBandwidth::Mhz40, HtGuardInterval::Short),
        };
        HtRate::new(HtMcs::new(mcs)?, bandwidth, guard_interval)
    }
}

/// A recipient's Minimum MPDU Start Spacing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Spacing {
    None,
    Us4,
    Us8,
    Us16,
}

impl Spacing {
    const fn micros(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Us4 => 4,
            Self::Us8 => 8,
            Self::Us16 => 16,
        }
    }

    /// The octets the vendor holds for it in its peer, at every rate:
    /// `rcUpdateAMPDUParam` maps the spacing's codes 0 to 4, 5, 6 and 7 to
    /// 20, 40, 76 and 148. SOURCE: `BLOB_LIBPP_TRC_AMPDU_PARAM`.
    const fn vendor(self) -> u16 {
        match self {
            Self::None => 20,
            Self::Us4 => 40,
            Self::Us8 => 76,
            Self::Us16 => 148,
        }
    }

    const fn wire(self) -> MinimumMpduStartSpacing {
        match self {
            Self::None => MinimumMpduStartSpacing::NoRestriction,
            Self::Us4 => MinimumMpduStartSpacing::Us4,
            Self::Us8 => MinimumMpduStartSpacing::Us8,
            Self::Us16 => MinimumMpduStartSpacing::Us16,
        }
    }
}

/// Every rate at every spacing, with a frame every minimum of those rates
/// is longer than, one of whole words and one not, one between them and one
/// past every one.
const CASES: [Case; 48] = {
    let mut cases = [case(0); 48];
    let mut at = 0_usize;
    let mut rest: &mut [Case] = &mut cases;
    while let Some((next, left)) = rest.split_first_mut() {
        *next = case(at);
        at = at.saturating_add(1);
        rest = left;
    }
    cases
};

/// The case at `at`: its frame the fastest to change, its rate the slowest.
const fn case(at: usize) -> Case {
    Case {
        rate: match at / 16 {
            0 => Rate::Ht20Mcs0,
            1 => Rate::Ht20Mcs7ShortGi,
            _ => Rate::Ht40Mcs7ShortGi,
        },
        spacing: match at / 4 % 4 {
            0 => Spacing::None,
            1 => Spacing::Us4,
            2 => Spacing::Us8,
            _ => Spacing::Us16,
        },
        psdu: match at % 4 {
            0 => 32,
            1 => 38,
            2 => 121,
            _ => 400,
        },
    }
}

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "ampdu-delimiters",
    vendor: "ppProcTxSecFrame",
    ours: "oer_chips_esp32s31_radio_ieee80211_port::transmit::TxFree::link_aggregate",
    start: Start::RomInLibrary,
    arguments: |_| vec![(Reg::A0, FRAME.get())],
    structures: Some(Structures { given, left }),
    cases: &CASES,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "the minimum is what the aggregate's rate sends in the spacing",
        "the count is rounded up",
    ],
    expected,
};

/// Where the vendor's structures lie, outside every segment of the image:
/// the frame's descriptor block, its flags, its peer, its DMA descriptor
/// and its buffer, whose first eight octets are the entry.
const FRAME: Address<Space> = Address::new(0xfffd_1000);
const FLAGS: Address<Space> = Address::new(0xfffd_2000);
const PEER: Address<Space> = Address::new(0xfffd_3000);
const DESCRIPTOR: Address<Space> = Address::new(0xfffd_4000);
const BUFFER: Address<Space> = Address::new(0xfffd_5000);
/// The length of each.
const BYTES: usize = 256;

/// `DELI_NUM` and `CBW40_DELI_NUM` in the entry: the octets stored at
/// `+0x124` and `+0x128`.
const DELI_NUM: usize = 4;
const CBW40_DELI_NUM: usize = 5;

/// The segment at `base`, zero but each of `written`, an offset and its
/// octets.
fn structure(base: Address<Space>, written: &[(usize, &[u8])]) -> Segment {
    let mut bytes = vec![0; BYTES];
    for &(offset, octets) in written {
        for (to, from) in bytes.iter_mut().skip(offset).zip(octets) {
            *to = *from;
        }
    }
    Segment::new(base, Contents::Data(bytes))
}

/// The frame of `case` as the library hands it to the ROM:
///
/// - its descriptor block: its DMA descriptor at +4 and +8, the octets
///   before its body at +20, the entry's eight among them, its body's at
///   +22 (the function adds the FCS), its marks at +36 with bit 13, the
///   entry before the MPDU, its peer at +44 and its flags at +52;
/// - its flags: bit 18 alone, a subframe of an aggregate whose delimiters
///   are counted here: with bit 31 or bit 24 the count is skipped, and bit
///   14 takes the frame out of the branch. No cipher (+16, bits 11:8);
/// - its peer: the minimum's halfword at +0x82;
/// - its DMA descriptor: its buffer at +4.
fn given(case: Case) -> Vec<Segment> {
    const HEADER: u16 = 24;
    const FCS: u16 = 4;
    let body = case.psdu.saturating_sub(HEADER + FCS);
    vec![
        structure(
            FRAME,
            &[
                (4, &DESCRIPTOR.get().to_le_bytes()),
                (8, &DESCRIPTOR.get().to_le_bytes()),
                (20, &(8 + HEADER).to_le_bytes()),
                (22, &body.to_le_bytes()),
                (36, &(1_u32 << 13).to_le_bytes()),
                (44, &PEER.get().to_le_bytes()),
                (52, &FLAGS.get().to_le_bytes()),
            ],
        ),
        structure(FLAGS, &[(0, &(1_u32 << 18).to_le_bytes())]),
        structure(PEER, &[(0x82, &case.spacing.vendor().to_le_bytes())]),
        structure(DESCRIPTOR, &[(4, &BUFFER.get().to_le_bytes())]),
        structure(BUFFER, &[]),
    ]
}

/// The entry's two counts, as steps.
fn counts(entry: &[u8]) -> Vec<Step> {
    [("DELI_NUM", DELI_NUM), ("CBW40_DELI_NUM", CBW40_DELI_NUM)]
        .into_iter()
        .filter_map(|(of, at)| entry.get(at).map(|octet| Step::Left { of, octet: *octet }))
        .collect()
}

fn left(memory: &Memory) -> Vec<Step> {
    counts(&memory.read(BUFFER, Offset::new(8)).unwrap_or_default())
}

/// The models: neither side asks a device anything.
fn models(_case: Case) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    )
}

/// The buffers of our side's installation: the frame and the one after it.
const FRAMES: usize = 2;
const ROOM: usize = 512;

/// Our side's program: the minimum the plan carries, as the product's
/// engine counts it once a publication. Neither chain starts, so neither
/// program is asked.
struct Program;

impl QueueProgram<(), MacMinimumMpduLength> for Program {
    fn single<const BYTES: usize>(
        &self,
        (): &(),
        frame: TxFrame<BYTES>,
        settings: MacTxQueueSettings,
        _powers: &MacTxPowerTable,
    ) -> Programmed {
        Programmed {
            program: program(MacLegacyLength::of_psdu(frame.psdu), settings),
            rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
            solicits: Solicits::Ack,
        }
    }

    fn minimum(&self, plan: &MacMinimumMpduLength) -> MacMinimumMpduLength {
        *plan
    }

    fn aggregate(
        &self,
        _plan: &MacMinimumMpduLength,
        _ampdu: TxAmpdu,
        settings: MacTxQueueSettings,
        _powers: &MacTxPowerTable,
    ) -> ProgrammedAggregate {
        ProgrammedAggregate {
            program: program(
                MacLegacyLength::of_psdu(TxPsdu::<0>::of(Length::ZERO, TxMic::None)),
                settings,
            ),
            rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
        }
    }
}

fn program(length: MacLegacyLength, queue: MacTxQueueSettings) -> MacTxProgram {
    let power = MacTxPowerCode::new(0);
    MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
        control: MacTxControlFrame {
            protection: MacTxProtection::None,
            rate: MacLegacyRate::Ofdm6M,
            power_primary: power,
            power_alternate: power,
        },
        rate: MacLegacyRate::Ofdm6M,
        length,
        data_power: power,
        response: MacLegacyTxResponse::Ack,
        queue,
    }))
}

struct Unraised;

impl TxIndication for Unraised {
    fn raise(&mut self) {}
}

/// Ours: the frame and one after it laid through the device and linked as
/// one aggregate, then the frame's entry read.
fn run_ours<'c>(
    case: Case,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: oer_chips_esp32s31_hal::radio::phy::registers::journal::RadioMemories,
) -> Result<Made, String> {
    let octets = case
        .rate
        .wire()
        .ok_or("no such rate")?
        .minimum_subframe(case.spacing.wire());
    let minimum = MacMinimumMpduLength::octets(
        U32::new(octets).map_err(|_| format!("{octets} octets do not fit the field"))?,
    );
    let place: &'static ZeroedStatic<TxPlace<FRAMES, ROOM>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let place = Placed::host(place.try_take().ok_or("the place is taken")?);
    let into: &'static mut MaybeUninit<TxInstallation<FRAMES, ROOM>> =
        Box::leak(Box::new(MaybeUninit::uninit()));
    let Ok(mut installation) = TxInstallation::claim::<HostDma>(into, place) else {
        return Err("the installation is not placed".to_owned());
    };
    let mut air = MaybeUninit::uninit();
    let mut air =
        TxAir::<u8, (), MacMinimumMpduLength>::build(&mut air, TxQueues::for_host_model());
    let powers = MacTxPowerTable::new(
        [MacTxPowerPair {
            primary: 0,
            alternate: 0,
        }; MAC_TX_POWER_RATE_COUNT],
    );
    let mpdu = usize::from(case.psdu)
        .checked_sub(4)
        .and_then(|octets| Length::<ROOM>::new(octets).ok())
        .ok_or("the case's PSDU is no frame of the buffer")?;
    let entry = with_mac(log, memories, |registers| {
        let mut mac = WifiMacHal::over(registers);
        let mut device = TxDevice {
            mac: &mut mac,
            installation: &mut installation,
            air: &mut air,
            program: &Program,
            powers: &powers,
            counter,
            indication: &mut Unraised,
        };
        let (first, second) = (Index::constant::<0>(), Index::constant::<1>());
        let [first, second] =
            [first, second].map(|at| (at, device.lay(at, &TxLink::<Station>::OPEN, |_| mpdu)));
        let queue = Index::<TX_QUEUES>::constant::<0>();
        let free = device.free(queue).ok_or("the queue is not free")?;
        let _linked = free.link_aggregate(first, core::iter::once(second), &minimum);
        Ok::<_, String>(*device.installation.bytes(first.0).entry)
    })
    .map_err(|error| format!("{error:?}"))??;
    // The model's names of the two octets and the vendor's offsets agree.
    let mut fields = entry;
    let fields = WifiTxMetadataEntryMut::new(&mut fields).delimiters();
    if [Some(&fields.deli_num()), Some(&fields.cbw40_deli_num())]
        != [entry.get(DELI_NUM), entry.get(CBW40_DELI_NUM)]
    {
        return Err("the entry's fields lie elsewhere than the vendor stores".to_owned());
    }
    Ok(Made {
        entries: log.entries().len(),
        left: counts(&entry),
    })
}

/// The octets of `psdu` with its own delimiter, padded to four.
const fn subframe(psdu: u16) -> u32 {
    (psdu as u32).saturating_add(4).next_multiple_of(4)
}

/// How ours differs from the vendor's `ppProcTxSecFrame`, computed from the
/// vendor's steps, the two counts. The vendor's is
/// `(minimum - round4(PSDU + 4)) / 4` of its peer's halfword, rounded down
/// (`srai` by 2 at `+0x11e`), none where the subframe is as long.
///
/// 1. **The minimum is what the aggregate's rate sends in the spacing.** The
///    vendor's HT aggregate goes by one minimum a spacing at every rate, its
///    peer's halfword: 148 octets at 16 us, which HT40 at MCS 7 with the
///    short guard interval sends in 7.9 us. The standard asks for the
///    spacing at the rate sent (IEEE Std 802.11-2020, 10.12.3): 300 octets
///    there, and 13 at HT20's MCS 0. The vendor's own table for its HE
///    aggregates' HT recipients holds the same 300: `ppCalDeliNum`, `+0x8e`
///    and `+0x9c`, calls `ht_get_min_subframe_len`, whose answers include
///    73, 146, 150 and 300. SOURCE: Blobray `function-records` of both on
///    `pin:esp32s31/libpp`, `BLOB_LIBPP_TRC_AMPDU_PARAM`; the owner's word,
///    2026-12-22 (oer-notes `tasks/712`).
/// 2. **The count is rounded up.** Rounded down, a minimum that is no
///    multiple of four starts the next MPDU up to three octets early; the
///    vendor's own minimums in this branch are multiples of four, where the
///    two are the same. `ppCalDeliNum` rounds up. SOURCE: as 1.
///
/// Where the vendor's counts are not that reading of its halfword, ours is
/// expected to be the vendor's and the pair parts on it.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let subframe = subframe(case.psdu);
    let read = u32::from(case.spacing.vendor()).saturating_sub(subframe) / 4;
    let (bits, tenths) = case.rate.symbol();
    let minimum = (case
        .spacing
        .micros()
        .saturating_mul(10)
        .saturating_mul(bits))
    .div_ceil(tenths.saturating_mul(8));
    let count = minimum.saturating_sub(subframe).div_ceil(4);
    vendor
        .iter()
        .map(|step| match *step {
            Step::Left { of, octet } if u32::from(octet) == read => Step::Left {
                of,
                octet: u8::try_from(count).unwrap_or(octet),
            },
            step => step,
        })
        .collect()
}

#[cfg(test)]
mod tests;
