//! MEASURE, not for main: the words and the analog bytes that the host names, read right after a
//! registration, before anything else of the bring-up. The image judges each address itself.

use crate::phy::Phy;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use oer_hil_services_radio_pair::{
    KEEP_PAGE, KEEP_PLACES, KeepWords, Refusal, RegisterPlace, WordsKept, WordsToKeep,
};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{PhyObserver, Rf};
use oer_soc_espressif_esp32s31_pac::instances;

/// The blocks of the radio that a registration writes: base and bytes.
const BLOCKS: [(usize, usize); 8] = [
    (instances::fe::BASE, instances::fe::SIZE),
    (instances::wifi_bb::BASE, instances::wifi_bb::SIZE),
    (instances::wifi_bb_brx::BASE, instances::wifi_bb_brx::SIZE),
    (instances::i2c_ana_mst::BASE, instances::i2c_ana_mst::SIZE),
    (
        instances::i2c_ana_mst_mem::BASE,
        instances::i2c_ana_mst_mem::SIZE,
    ),
    (instances::modem_lpcon::BASE, instances::modem_lpcon::SIZE),
    (instances::modem_syscon::BASE, instances::modem_syscon::SIZE),
    (instances::wifi_mac::BASE, instances::wifi_mac::SIZE),
];

/// The words of these blocks that the facts give a reading an effect (`read-observed` of
/// `ip/espressif/wifi-mac/facts/type.toml`: `WORD_00F0_OPAQUE`, `INTERRUPT_1_RAW`, `RAW`).
const NEVER: [usize; 3] = [
    instances::wifi_mac::BASE + 0xf0,
    instances::wifi_mac::BASE + 0xc30,
    instances::wifi_mac::BASE + 0xc44,
];

/// The address of a word that the image reads: aligned, of the radio's blocks, and none that a
/// read changes.
#[derive(Clone, Copy)]
struct Readable(usize);

impl Readable {
    fn of(address: u32) -> Option<Self> {
        let address = usize::try_from(address).ok()?;
        let placed = BLOCKS
            .iter()
            .any(|(base, bytes)| address.checked_sub(*base).is_some_and(|at| at < *bytes));
        (placed && address.is_multiple_of(4) && !NEVER.contains(&address)).then_some(Self(address))
    }

    #[expect(
        unsafe_code,
        reason = "MEASURE: a word at an address that the host names"
    )]
    fn read(self) -> u32 {
        // SAFETY: `of` alone makes the value: an aligned word of a register block of the radio,
        // no memory a reference stands over, whose read has no effect by the facts. The PHY is
        // registered where it is called, so the blocks are clocked.
        unsafe { core::ptr::with_exposed_provenance::<u32>(self.0).read_volatile() }
    }
}

/// A place the host named: `NONE`, `WORD` with its address, or `ANALOG` with its block and index;
/// the rounds it was read in, a bit each; and what they read. The session's task alone writes it.
struct Slot {
    kind: AtomicU32,
    place: AtomicU32,
    rounds: AtomicU32,
    read: [AtomicU32; 2],
}

const NONE: u32 = 0;
const WORD: u32 = 1;
const ANALOG: u32 = 2;

static SLOTS: [Slot; KEEP_PLACES] = [const {
    Slot {
        kind: AtomicU32::new(NONE),
        place: AtomicU32::new(0),
        rounds: AtomicU32::new(0),
        read: [AtomicU32::new(0), AtomicU32::new(0)],
    }
}; KEEP_PLACES];

pub(crate) fn keep(request: &KeepWords) -> WordsToKeep {
    let mut refused = 0_u16;
    let slots = SLOTS.iter().skip(usize::from(request.first));
    for ((at, place), slot) in (0..16_u32).zip(request.places).zip(slots) {
        let (kind, value) = match place {
            Some(RegisterPlace::Word(address)) if Readable::of(address).is_some() => {
                (WORD, address)
            }
            Some(RegisterPlace::Word(_)) => {
                refused |= 1_u16.unbounded_shl(at);
                (NONE, 0)
            }
            Some(RegisterPlace::Analog { block, index }) => {
                (ANALOG, u32::from_le_bytes([block, index, 0, 0]))
            }
            None => (NONE, 0),
        };
        slot.kind.store(kind, Relaxed);
        slot.place.store(value, Relaxed);
        slot.rounds.store(0, Relaxed);
    }
    WordsToKeep::Taken { refused }
}

/// Whether the words are read once the calibration's clocks are released, and not before.
static AFTER: AtomicU32 = AtomicU32::new(0);

pub(crate) fn after_the_release() {
    AFTER.store(1, Relaxed);
}

/// The registration's observer: reads the places at its end.
pub(crate) struct Words;

impl PhyObserver for Words {
    fn registration_ended(&mut self, mut analog: impl FnMut(u8, u8) -> Option<u8>) {
        if AFTER.load(Relaxed) == 0 {
            read(&mut analog);
        }
    }
}

/// The places read behind the release of the calibration's clocks, where the host asked so.
pub(crate) fn released(phy: &mut Phy<'_, '_, '_>) {
    if AFTER.load(Relaxed) == 1
        && let Rf::Open(mut open) = phy.rf()
    {
        read(&mut |block, index| open.measured_analog(block, index));
    }
}

/// Every word twice, the whole list in between, then every analog byte so: a transaction of the
/// bus writes words of its master.
fn read(analog: &mut impl FnMut(u8, u8) -> Option<u8>) {
    for kind in [WORD, ANALOG] {
        for round in 0..2 {
            for slot in SLOTS.iter().filter(|slot| slot.kind.load(Relaxed) == kind) {
                let place = slot.place.load(Relaxed);
                let value = if kind == WORD {
                    Readable::of(place).map(Readable::read)
                } else {
                    let [block, index, ..] = place.to_le_bytes();
                    analog(block, index).map(u32::from)
                };
                if let (Some(value), Some(kept)) = (value, slot.read.get(round)) {
                    kept.store(value, Relaxed);
                    slot.rounds
                        .store(slot.rounds.load(Relaxed).wrapping_add(1), Relaxed);
                }
            }
        }
    }
}

pub(crate) fn page(first: u16) -> WordsKept {
    let mut page = [None; KEEP_PAGE];
    let Some(slots) = SLOTS.get(usize::from(first)..) else {
        return WordsKept::Refused(Refusal::NoSuchPage);
    };
    for (value, slot) in page.iter_mut().zip(slots) {
        if slot.rounds.load(Relaxed) == 2 {
            *value = Some(slot.read.each_ref().map(|read| read.load(Relaxed)));
        }
    }
    WordsKept::Page(page)
}
