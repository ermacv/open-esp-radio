//! The pair of `mac_rxbuf_init`, the walker's buffer configuration and the ring's head, against ours
//! (`RxRing::publish_cold`).

use core::mem::MaybeUninit;

use oer_analysis_journal_run::planes::Mark;
use oer_ip_espressif_wifi_mac_block::receive::{
    Limits, ReceiveWalker, RxRing, RxRingParts, RxTable,
};
use oer_ip_espressif_wifi_mac_block::registers::{
    rx_descriptor_lower_limit as lower, rx_descriptor_upper_limit as upper,
};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_portable_machine_model::{Direction, JournalLog, offset};
use oer_portable_memory_dma::{arena::Arena, placed::SharedPlaced};
use oer_portable_memory_placement::{OfOneTest as _, Own, own_series};
use oer_portable_values_address_space::{Address, Image as Space};
use oer_soc_espressif_esp32s31_hal::layouts::WifiRxDmaDescriptor;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::{Devices, Made, Pair, Pointee, Start, Step};

/// The pair's one case: a ring at its first publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

/// Where the ring's first descriptor lies: the vendor's pointer to his own (`wDevCtrl`).
const HEAD: u32 = 0x2f01_2344;
/// The image's DMA memory.
const MEMORY: core::ops::Range<usize> = 0x2f00_5100..0x2f01_f300;

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "ring-published",
    vendor: "mac_rxbuf_init",
    ours: "oer_ip_espressif_wifi_mac_block::receive::RxRing::publish_cold",
    start: Start::Mac,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[("wDevCtrl", Pointee::Given(Address::<Space>::new(HEAD)))],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Cold],
    fill: u32::MAX,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["the MAC's two limits are round the image's DMA memory"],
    expected: super::Expected::Call(expected),
};

const DESCRIPTORS: usize = 3;
const SIZE: usize = 128;
const PLACE: usize = DESCRIPTORS * SIZE;

own_series! { Buffers; }
oer_portable_memory_dma::arena! {
    Rx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 3, size 128, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "ring_published",
        for Own<Buffers>;
}

fn run_ours<'c>(
    _case: Cold,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let (arena, fresh) = Arena::<Rx, PLACE>::claim(Own::right());
    let ring: Vec<_> = fresh.into_iter().collect();
    let table = Box::leak(Box::new(
        [const { WifiRxDmaDescriptor::zeroed() }; DESCRIPTORS],
    ));
    let (table, _device) = SharedPlaced::host_beside(table, HEAD);
    let walker = ReceiveWalker::hooked(log, memories.wifi_mac(), Limits::round(MEMORY))
        .map_err(|error| format!("{error:?}"))?;
    let parts = RxRingParts {
        table: RxTable::new(table),
        walker,
        arena,
        ring: ring.try_into().map_err(|_| "a buffer a descriptor")?,
    };
    let mut place = MaybeUninit::uninit();
    with_open(log, memories.wifi_mac(), |mac| {
        let _published = RxRing::publish_cold::<SIZE>(&mut place, parts, mac);
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's `mac_rxbuf_init`, computed from the vendor's steps:
///
/// **The MAC's two limits are round the image's DMA memory**, where the vendor's are round the whole of
/// the chip's internal SRAM, from its fifth octet. So an address of the MAC's outside that memory moves
/// nothing. SOURCE: the owner's word, 2026-12-26; `HW_WIFIMAC_RX_LIMITS_HOLD_THE_WALKER_20261225`,
/// `HW_WIFIMAC_LIMITS_ROUND_THE_DMA_MEMORY_20261226`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let limits = [
        (
            offset!(upper::OFFSET),
            upper::OFFSET_MASK,
            MEMORY.end.wrapping_sub(1),
        ),
        (offset!(lower::OFFSET), lower::OFFSET_MASK, MEMORY.start),
    ];
    vendor
        .iter()
        .map(|step| match *step {
            Step::Access(mut access) if access.direction == Direction::Write => {
                for (offset, mask, limit) in limits {
                    if access.offset == offset {
                        let [a, b, c, d, ..] = limit.to_le_bytes();
                        access.value =
                            access.value & !mask | u32::from_le_bytes([a, b, c, d]) & mask;
                    }
                }
                Step::Access(access)
            }
            step => step,
        })
        .collect()
}
