//! The pair of `lmacTxFrame`, the start of a queue's chain whole, against ours
//! (`TxQueues::start_chain_tx`): the queue's timeout, the PPDU's words, the contention, and
//! `ENABLE` with `VALID`.
//!
//! The frames are the pair `mac-tx-program`'s, and so are its differences in the PPDU's words. Beside them
//! the vendor's function needs the queue's instance ([`INSTANCE`]). What it asks of the
//! rest of the firmware is answered: that the slot is the frame's, that nothing is away from the channel, that no
//! frame is long, the random number of the backoff, and the lifetime as the firmware's table has it.
//! SOURCE: Blobray `function-records` of `libpp[lmac.o]::lmacTxFrame` and `lmacSetTxFrame` on
//! `pin:esp32s31/libpp`.

use core::mem::MaybeUninit;
use std::sync::{LazyLock, Mutex, PoisonError};

use oer_analysis_journal_run::{planes::Mark, run::Answered};
use oer_analysis_riscv_execute::{Reg, Segment};
use oer_ip_espressif_wifi_mac_block::registers::protection;
use oer_ip_espressif_wifi_mac_block::transmit::{TxInstallation, TxTable, longest_mpdu};
use oer_ip_espressif_wifi_mac_block::{MacTxQueueIndex, with_open};
use oer_portable_machine_model::{Access, Direction, JournalLog};
use oer_portable_memory_dma::{
    arena::{Arena, Brand as _},
    placed::{Placed, host_base},
};
use oer_portable_memory_placement::{OfOneTest as _, Own, own_series, zeroed::ZeroedStatic};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::{Index, bits::U16};
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::dis_hw_set_freq::MAC_LOCAL_TIME;
use super::mac_start::OPERATING_SYSTEM;
use super::mac_tx_program::{self as program, Case};
use super::{Datum, Devices, Made, Pair, Start, Step, Structures, structure};

/// The queue of every case, the pair `mac-tx-program`'s.
const QUEUE: MacTxQueueIndex = MacTxQueueIndex::One;
/// The time units that a frame may wait: the firmware's limit is one more, and one went by.
const LIMIT: u32 = 5;
const LEFT: U16<11> = U16::constant::<4>();
/// The vendor's descriptor: its low twenty bits are those of ours.
const DESCRIPTOR: Address<Space> = Address::new(0xffe0_0000 | host_base::<DmaWindow>() & 0xf_ffff);

/// The word at `offset` of the queue's instance, of 56 octets each.
const fn instance(offset: u32, value: u32) -> Datum {
    Datum {
        object: "our_instances",
        offset: Offset::new((QUEUE as u32).wrapping_mul(56).wrapping_add(offset)),
        value,
    }
}

/// The queue's number and its AIFSN, two; the exponent of its window, one; no list of a granted TXOP.
/// The limits of a frame's life. The program's own data.
const INSTANCE: [Datum; 5] = [
    instance(4, QUEUE as u32 | 2 << 8),
    instance(8, 1),
    instance(28, 0xff << 8),
    limit(0),
    limit(8),
];

/// The firmware's limit of a frame's life, an aggregate's and another's.
const fn limit(offset: u32) -> Datum {
    Datum {
        object: "lmacConfMib",
        offset: Offset::new(offset),
        value: LIMIT,
    }
}

/// The word at `offset` of the lane `lane` of the firmware's own table, of 52 octets each: his installer
/// points `pTxRx` at it, and the frame's flags name the lane.
const fn lane(lane: u32, offset: u32, value: u32) -> Datum {
    Datum {
        object: "TxRxCxt",
        offset: Offset::new(lane.wrapping_mul(52).wrapping_add(offset)),
        value,
    }
}

/// Two lanes of an aggregate's length: the first has no end of a frame, the second one at each width.
const LANES: [Datum; 3] = [
    lane(0, 68, program::AGGREGATE_OCTETS),
    lane(1, 64, 1 | 1 << 8),
    lane(1, 68, program::AGGREGATE_OCTETS),
];

const DATA: &[Datum] = &{
    let [a, b, c, d, e] = INSTANCE;
    let [k, l, m] = LANES;
    let [f, g, h, i, j] = *program::DATA else {
        panic!("the program's data are five");
    };
    [a, b, c, d, e, f, g, h, i, j, k, l, m]
};

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "chain-started",
    vendor: "lmacTxFrame",
    ours: "oer_ip_espressif_wifi_mac_block::transmit::TxQueues::start_chain_tx",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| vec![(Reg::A0, program::FRAME.get()), (Reg::A1, QUEUE as u32)],
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    data: DATA,
    stack: program::unwritten,
    answers: super::Answers::Left,
    cases: &program::CASES,
    fill: program::FILL,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[
        ("wDev_isNANPktInValidSlot", Answered::By(1)),
        ("lmacIsLongFrame", Answered::By(0)),
        ("ppProcessLifeTime", Answered::By(0)),
        ("hal_random", Answered::By(1)),
        ("wifi_assert", Answered::By(0)),
        ("wifi_gpio_debug", Answered::By(0)),
    ],
    differences: &[
        "the PPDU's words are `mac-tx-program`'s",
        "both of software's requests, RTS and CTS, are written in one change right before the start, \
         for a frame without protection too",
        "the MAC's time is not read: the engine says how long a frame may wait",
    ],
    expected: super::Expected::Call(expected),
};

/// The program's structures, with the interface in bits 19:18 of the flags' word at +16, where the
/// contention reads it, the lane ([`LANES`]) in bits 23:20, and when the frame was born, one time unit before now, at +24.
fn given(case: Case) -> Vec<Segment> {
    let mut segments = program::given_with(case, DESCRIPTOR);
    for segment in &mut segments {
        if segment.base() == program::FLAGS {
            *segment = flags(segment, case);
        }
    }
    segments
}

fn flags(segment: &Segment, case: Case) -> Segment {
    let mut octets = match segment.contents() {
        oer_analysis_riscv_execute::Contents::Data(octets) => octets.clone(),
        _ => Vec::new(),
    };
    let interface = match case {
        Case::Ht => 1 << 2,
        _ => 0,
    };
    let lane = case.frame().ends << 4;
    let born = program::FILL.wrapping_sub(1024).to_le_bytes();
    let written = [(18, interface | lane)].into_iter().chain((24..).zip(born));
    for (at, value) in written {
        if let Some(octet) = octets.get_mut(at) {
            *octet = value;
        }
    }
    structure(segment.base(), &[(0, &octets)])
}

const FRAMES: usize = 1;
const PLACE: usize = FRAMES * Tx::SIZE;
const ROOM: usize = longest_mpdu(Tx::SIZE);

own_series! { Buffers; }
oer_portable_memory_dma::arena! {
    Tx: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 1, size 640, floor 56,
        placed by oer_soc_espressif_esp32s31_hal::dma_static in block "chain_started",
        for Own<Buffers>;
}

/// The arena, claimed once for the program: the chain's words name its descriptor alone.
static ARENA: LazyLock<Mutex<Arena<Tx, PLACE>>> =
    LazyLock::new(|| Mutex::new(Arena::claim(Own::right()).0));

fn run_ours<'c>(
    case: Case,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let program = program::program_within(case, LEFT)?;
    let arena = ARENA.lock().unwrap_or_else(PoisonError::into_inner);
    let table: &'static ZeroedStatic<TxTable<DmaWindow, FRAMES>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let table = Placed::host(table.try_take().ok_or("the place is taken")?);
    let mut installation = MaybeUninit::uninit();
    let installation =
        TxInstallation::<Tx, PLACE, FRAMES, ROOM>::claim(&mut installation, *arena, table);
    with_open(log, memories.wifi_mac(), |mac| {
        mac.transmit()
            .start_chain_tx(QUEUE, &installation, Index::FIRST, program);
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's start, computed from the vendor's steps:
///
/// 1. **The PPDU's words are `mac-tx-program`'s**, with its three differences ([`program::expected`]).
/// 2. **Both of software's requests are written in one change right before the start**, RTS and CTS, for
///    a frame without protection too. The vendor raises an RTS with the PPDU's words, and no chain of his asks
///    for a CTS: he clears that bit at his start alone. Our engine asks for a CTS to itself, so a
///    chain has to take the last one's request off. SOURCE: `BLOB_LIBPP_TX_PROTECTION_ARGUMENTS`.
/// 3. **The MAC's time is not read.** The vendor takes what is left of the frame's life from it here; ours is
///    told how long the frame may wait. SOURCE: `lmacSetTxFrame`, its read of `0x2010_d800`. One
///    read and no other: a second would stay expected, and the pair parts.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut untimed: Vec<Step> = vendor.to_vec();
    if let Some(time) = untimed.iter().position(|step| {
        matches!(step, Step::Access(access) if access.region == regions::modem_pwr::REGION
            && (access.offset, access.direction) == (MAC_LOCAL_TIME, Direction::Read))
    }) {
        untimed.remove(time);
    }
    let protection_of = |steps: &[Step]| -> Vec<Access> {
        steps
            .iter()
            .filter_map(|step| match step {
                Step::Access(access)
                    if access.offset == program::PROTECTION
                        && access.direction == Direction::Write =>
                {
                    Some(*access)
                }
                _ => None,
            })
            .collect()
    };
    let rts = protection_of(&untimed)
        .first()
        .map_or(0, |first| first.value & program::SOFTWARE_RTS);
    let mut steps = program::expected(&untimed);
    // The start is the last read and the last store, of the control word.
    let start = steps.split_off(steps.len().saturating_sub(2));
    if let Some(last) = protection_of(&steps).last() {
        steps.push(Step::Access(Access {
            direction: Direction::Read,
            ..*last
        }));
        let requests = protection::SOFTWARE_RTS_MASK | protection::SOFTWARE_CTS_MASK;
        steps.push(Step::Access(Access {
            value: last.value & !requests | rts,
            ..*last
        }));
    }
    steps.extend(start);
    steps
}
