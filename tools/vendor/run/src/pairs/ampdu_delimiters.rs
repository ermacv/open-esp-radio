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

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::with_open;
use std::sync::{LazyLock, Mutex, PoisonError};

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Memory, Reg, Segment};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_wifi_mac_block::transmit::{
    TX_ENTRY_BYTES, TxInstallation, TxRoom, TxTable, longest_mpdu,
};
use oer_ip_espressif_wifi_mac_block::{
    TX_POWER_ENTRY_COUNT, TxPowerIndex, TxPowerPair, TxPowerTable,
};
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_memory_dma::{
    arena::{Arena, Brand as _},
    placed::Placed,
};
use oer_portable_memory_placement::{OfOneTest as _, Own, own_series, zeroed::ZeroedStatic};
use oer_portable_values_address_space::{Address, Image as Space};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::owner::Station;
use oer_protocols_ieee80211_contracts_lower_mac::{AggregatePpdu, PhyRate, Seal};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, Nanoseconds, PpduBandwidth,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{
    TX_QUEUES, TxAir, TxAnomalyRecord, TxDevice, TxIndication, TxMac, TxParts,
};
use oer_soc_espressif_esp32s31_hal::layouts::WifiTxMetadataEntryMut;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Device as _, Laid, Links as _};

use super::rates::{Minted, minting};
use super::{Devices, Made, Pair, Start, Step, Structures, structure, unused};
use crate::within;

/// One case: the rate the aggregate is sent at, the recipient's minimum
/// start spacing, and the octets of the frame's PSDU, its FCS among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub rate: Rate,
    pub spacing: Spacing,
    pub psdu: PsduOctets,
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
    /// The bits of a symbol and its length
    /// (IEEE Std 802.11-2024, Tables 19-27 and 19-31).
    const fn symbol(self) -> (u32, Nanoseconds) {
        match self {
            Self::Ht20Mcs0 => (26, Nanoseconds::from_nanos(4_000)),
            Self::Ht20Mcs7ShortGi => (260, Nanoseconds::from_nanos(3_600)),
            Self::Ht40Mcs7ShortGi => (540, Nanoseconds::from_nanos(3_600)),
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
    /// How long it is.
    const fn time(self) -> Nanoseconds {
        Nanoseconds::from_nanos(match self {
            Self::None => 0,
            Self::Us4 => 4_000,
            Self::Us8 => 8_000,
            Self::Us16 => 16_000,
        })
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
        psdu: PsduOctets::new(match at % 4 {
            0 => 32,
            1 => 38,
            2 => 121,
            _ => 400,
        }),
    }
}

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "ampdu-delimiters",
    vendor: "ppProcTxSecFrame",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::TxFree::link_aggregate",
    start: Start::RomInLibrary,
    first: None,
    arguments: |_| vec![(Reg::A0, FRAME.get())],
    structures: Some(Structures { given, left }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "the minimum is what the aggregate's rate sends in the spacing",
        "the count is rounded up",
    ],
    expected: super::Expected::Case(expected),
};

/// Where the vendor's structures lie, outside every segment of the image:
/// the frame's descriptor block, its flags, its peer, its DMA descriptor
/// and its buffer, whose first eight octets are the entry.
const FRAME: Address<Space> = Address::new(0xfffd_1000);
const FLAGS: Address<Space> = Address::new(0xfffd_2000);
const PEER: Address<Space> = Address::new(0xfffd_3000);
const DESCRIPTOR: Address<Space> = Address::new(0xfffd_4000);
const BUFFER: Address<Space> = Address::new(0xfffd_5000);
/// `DELI_NUM` and `CBW40_DELI_NUM` in the entry: the octets stored at
/// `+0x124` and `+0x128`.
const DELI_NUM: usize = 4;
const CBW40_DELI_NUM: usize = 5;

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
    const HEADER: u32 = 24;
    const FCS: u32 = 4;
    let body = case.psdu.get().saturating_sub(HEADER + FCS);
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
        structure(FLAGS, &[(0, &(1_u32 << 18).to_le_bytes()), (16, &[0; 4])]),
        structure(PEER, &[(0x82, &case.spacing.vendor().to_le_bytes())]),
        structure(
            DESCRIPTOR,
            &[(0, unused(4)), (4, &BUFFER.get().to_le_bytes())],
        ),
        structure(BUFFER, &[(30, unused(2))]),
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
    counts(&within::read(memory, BUFFER, 8).unwrap_or_default())
}

/// The models: neither side asks a device anything.
fn models(_case: Case) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    )
}

/// The buffers of our side's installation: the frame and the one after it.
const FRAMES: usize = 2;
const PLACE: usize = FRAMES * Tx::SIZE;
const ROOM: usize = longest_mpdu(Tx::SIZE);

own_series! { Buffers; }
oer_portable_memory_dma::arena! {
    Tx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 2, size 640, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "ampdu_delimiters",
        for Own<Buffers>;
}

/// The two buffers, claimed once for the program: a case has them for its run, one at a time.
type Rooms = (Arena<Tx, PLACE>, Vec<TxRoom<Tx, PLACE, ROOM>>);
static ROOMS: LazyLock<Mutex<Rooms>> = LazyLock::new(|| {
    let (arena, fresh) = Arena::claim(Own::right());
    let rooms = fresh
        .into_iter()
        .map(|handle| TxRoom::of(arena.whole(handle)));
    Mutex::new((arena, rooms.collect()))
});

struct Unraised;

impl TxIndication for Unraised {
    fn raise(&mut self, _: TxAnomalyRecord) {}
}

/// Ours: the frame and one after it laid through the device and linked as
/// one aggregate at the case's rate, as the contract's port mints it, then
/// the frame's entry read. The chain does not start.
fn run_ours<'c>(
    case: Case,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let entry = minting(|on| {
        let rate = case.rate.wire().ok_or("no such rate")?;
        let rate = on
            .rate(PhyRate::Ht(rate))
            .and_then(|rate| on.ampdu_rate(rate))
            .ok_or("the port does not aggregate at the rate")?;
        let ppdu = AggregatePpdu {
            rate: rate.in_bss(BssColor::ZERO),
            minimum: rate.minimum_subframe(case.spacing.wire()),
        };
        link(case.psdu, &ppdu, counter, log)
    })?;
    // The model's names of the two octets and the vendor's offsets agree.
    let mut fields = entry;
    let fields = WifiTxMetadataEntryMut::new(&mut fields).delimiters();
    if [Some(&fields.deli_num()), Some(&fields.cbw40_deli_num())]
        != [entry.get(DELI_NUM), entry.get(CBW40_DELI_NUM)]
    {
        return Err("the entry's fields lie elsewhere than the vendor stores".to_owned());
    }
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: counts(&entry),
    })
}

/// The entry of a frame of `psdu` octets linked as the first of the two of
/// `ppdu`.
fn link<'c>(
    psdu: PsduOctets,
    ppdu: &AggregatePpdu<'_, Minted>,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<[u8; TX_ENTRY_BYTES], String> {
    let mut rooms = ROOMS.lock().unwrap_or_else(PoisonError::into_inner);
    let (arena, rooms) = &mut *rooms;
    let [first, second] = &mut rooms[..] else {
        return Err("a room a frame".to_owned());
    };
    let table: &'static ZeroedStatic<
        TxTable<oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, FRAMES>,
    > = Box::leak(Box::new(ZeroedStatic::new()));
    let table = Placed::host(table.try_take().ok_or("the place is taken")?);
    let mut installation = MaybeUninit::uninit();
    let mut installation = TxInstallation::claim(&mut installation, *arena, table);
    let mut air = MaybeUninit::uninit();
    let mut air = TxAir::<u8, _>::build(&mut air);
    let powers = TxPowerTable::new(
        [TxPowerPair {
            primary: TxPowerIndex::new(0),
            alternate: TxPowerIndex::new(0),
        }; TX_POWER_ENTRY_COUNT],
    );
    let mpdu = usize::try_from(psdu.get())
        .ok()
        .and_then(|octets| octets.checked_sub(4))
        .and_then(|octets| Length::<ROOM>::new(octets).ok())
        .ok_or("the case's PSDU is no frame of the buffer")?;
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            let mut mac = mac.transmit();
            let mut device = TxDevice {
                mac: TxMac::<JournalPlaces<'_, Devices, Mark>>::Runs(&mut mac, &powers),
                parts: TxParts {
                    installation: &mut installation,
                    air: &mut air,
                    counter,
                    indication: &mut Unraised,
                },
                sends: PhantomData::<fn() -> Minted>,
            };
            let [head, next] = [Index::<FRAMES>::constant::<0>(), Index::constant::<1>()];
            let laid = device.lay::<Station>(head, first, Seal::Open, mpdu);
            let _behind = device.lay::<Station>(next, second, Seal::Open, mpdu);
            let queue = Index::<TX_QUEUES>::constant::<0>();
            let free = device.free(queue).ok_or("the queue is not free")?;
            let frame = Laid {
                at: head,
                laid,
                memory: first,
            };
            let _linking = free.link_aggregate(frame, Some(next), ppdu);
            first
                .entry()
                .try_into()
                .map_err(|_| "an entry has its octets".to_owned())
        },
    )
}

/// The octets of `psdu` with its own delimiter, padded to four.
const fn subframe(psdu: PsduOctets) -> PsduOctets {
    PsduOctets::new(psdu.get().saturating_add(4).next_multiple_of(4))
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
///    spacing at the rate sent (IEEE Std 802.11-2024, 10.12.3): 300 octets
///    there, and 13 at HT20's MCS 0. The vendor's own table for its HE
///    aggregates' HT recipients holds the same 300: `ppCalDeliNum`, `+0x8e`
///    and `+0x9c`, calls `ht_get_min_subframe_len`, whose answers include
///    73, 146, 150 and 300. SOURCE: Blobray `function-records` of both on
///    `pin:esp32s31/libpp`, `BLOB_LIBPP_TRC_AMPDU_PARAM`; the owner's word,
///    2026-12-22.
/// 2. **The count is rounded up.** Rounded down, a minimum that is no
///    multiple of four starts the next MPDU up to three octets early; the
///    vendor's own minimums in this branch are multiples of four, where the
///    two are the same. `ppCalDeliNum` rounds up. SOURCE: as 1.
///
/// Where the vendor's counts are not that reading of its halfword, ours is
/// expected to be the vendor's and the pair parts on it.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let subframe = subframe(case.psdu).get();
    let read = u32::from(case.spacing.vendor()).saturating_sub(subframe) / 4;
    let (bits, symbol) = case.rate.symbol();
    let minimum = case
        .spacing
        .time()
        .get()
        .saturating_mul(u64::from(bits))
        .div_ceil(symbol.get().saturating_mul(8));
    let minimum = u32::try_from(minimum).unwrap_or(u32::MAX);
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
