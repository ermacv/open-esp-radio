//! The causes, each by one write. The console's task makes it, below the radio's level and its handlers, which may come
//! between any two accesses here; nothing else runs beside them, for the image has one hart.

use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering, fence};

use oer_hil_services_station_fails::{Cause, Provoked};
use oer_ip_espressif_wifi_mac_block::registers;
use oer_portable_machine_mmio::Instance;
use oer_portable_machine_riscv::interrupt_free;
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_root::instances::WifiMac;

/// The queues of the network's frames.
const QUEUES: usize = 4;

/// The MAC's words that are read and written here. None of them is an address that the MAC reads or writes memory by, and
/// a read changes none.
#[derive(Clone, Copy)]
enum Word {
    /// Of the first bank.
    Raw,
    Enable,
    /// Of the second, whose cause raises the same line.
    SecondEnable,
    SecondRaw,
    CcaControl,
    /// The queues whose chain has ended, a bit each.
    Complete,
    /// How the chain of a queue ended, 0 to 3, whose element is 7 less the queue.
    Completion(Index<QUEUES>),
}

impl Word {
    const fn offset(self) -> usize {
        match self {
            Self::Raw => registers::raw::OFFSET,
            Self::Enable => registers::enable::OFFSET,
            Self::SecondEnable => registers::interrupt_1_enable::OFFSET,
            Self::SecondRaw => registers::interrupt_1_raw::OFFSET,
            Self::CcaControl => registers::cca_control::OFFSET,
            Self::Complete => registers::complete_state::OFFSET,
            Self::Completion(queue) => registers::primary::OFFSET
                .wrapping_add(7_usize.wrapping_sub(queue.get()).wrapping_mul(0x7c)),
        }
    }

    const fn at(self) -> *mut u32 {
        ptr::with_exposed_provenance_mut(<WifiMac as Instance>::BASE.wrapping_add(self.offset()))
    }

    fn read(self) -> u32 {
        // SAFETY: a word of the MAC's block, aligned to four octets, which a read does not change; a closed block's reads
        // are zeros.
        unsafe { self.at().read_volatile() }
    }

    /// The word is the port's, and `word` is not what it wrote.
    fn write(self, word: u32) {
        // SAFETY: a word of the MAC's block, aligned to four octets, by which the MAC reaches no memory. Its owner, the
        // port, takes no value of these words for an address, a length or an index: a cause in RAW closes the handler's
        // line, `CCA_CONTROL` is changed by its fields, and a completion's status is matched with each that has a name.
        unsafe { self.at().write_volatile(word) }
    }
}

/// The memory that the walker is led to: four descriptors in a round, each of its control, its buffer and its link, and the
/// buffers. The hardware alone writes it from then on, and nobody reads it.
const FOREIGN: usize = 4;
const WORDS: usize = 416;
/// Of one buffer.
const OCTETS: u32 = 1_664;

#[repr(C, align(64))]
struct Foreign {
    descriptors: [[AtomicU32; 3]; FOREIGN],
    buffers: [[AtomicU32; WORDS]; FOREIGN],
}

// The section is sound: its name is of the closed set, and the value is zero octets, as the boot leaves them.
#[unsafe(link_section = oer_soc_espressif_esp32s31_root::section!(".dma.bss", "station_fails"))]
static PLACE: Foreign = Foreign {
    descriptors: [const { [const { AtomicU32::new(0) }; 3] }; FOREIGN],
    buffers: [const { [const { AtomicU32::new(0) }; WORDS] }; FOREIGN],
};

fn address<T>(of: &T) -> u32 {
    u32::try_from(ptr::from_ref(of).expose_provenance()).unwrap_or(0)
}

/// The descriptors armed, each linked to the next and the last to the first: the address of the first.
fn foreign() -> u32 {
    /// The walker may fill it, and the octets of its buffer.
    const CONTROL: u32 = (1 << 31) | OCTETS;
    let next = PLACE.descriptors.iter().cycle().skip(1);
    for ((own, buffer), next) in PLACE.descriptors.iter().zip(&PLACE.buffers).zip(next) {
        let words = [CONTROL, address(buffer), address(next)];
        for (at, word) in own.iter().zip(words) {
            at.store(word, Ordering::SeqCst);
        }
    }
    fence(Ordering::SeqCst);
    address(&PLACE)
}

pub(crate) fn provoke(cause: Cause) -> Provoked {
    // The bank is closed while no radio runs.
    if Word::Enable.read() == 0 {
        return Provoked::NoRadio;
    }
    let (at, word) = match cause {
        // The store is the word: it raises the bit, and a cause that stood beside it is lost (HW_WIFIMAC_INTERRUPT_RAW_IS_WRITTEN_20261225).
        Cause::Fatal => (Word::Raw, registers::raw::FATAL_ASSERTION_MASK),
        // The second bank's collision of BSS colors, whose enable no image of a station opens: it raises the line of the
        // first, whose STATUS says nothing (HW_WIFIMAC_SECOND_BANK_RAISES_THE_FIRST_S_SOURCE_20261225), and stands.
        Cause::Nothing => {
            Word::SecondEnable
                .write(registers::interrupt_1_enable::BSS_COLOR_COLLISION_ENABLE_MASK);
            (
                Word::SecondRaw,
                registers::interrupt_1_clear::BSS_COLOR_MASK,
            )
        }
        // 2 in bits 15:14, until the MAC's reset (HW_WIFIMAC_CCA_PAIR_OF_A_CHAIN_ON_THE_AIR_20270101).
        Cause::NoEnd => (
            Word::CcaControl,
            Word::CcaControl.read() & !(3 << 14) | 2 << 14,
        ),
        Cause::Ends => (Word::CcaControl, Word::CcaControl.read() & !(3 << 14)),
        Cause::Completion => return interrupt_free(ends_without_a_name),
        Cause::Walker => return leads_away(),
    };
    let before = at.read();
    at.write(word);
    Provoked::Written {
        before,
        behind: at.read(),
    }
}

/// The next chain that ends gets status 3, which the model does not name. No interrupt comes between its end and the store,
/// so the port reads the status behind it: the word takes a store (HW_WIFIMAC_TX_COMPLETION_IS_WRITTEN_20270101).
///
/// It holds every level off for 10 ms at the most: the probe's own, in an image whose radio is made to fail.
fn ends_without_a_name() -> Provoked {
    /// A read of the MAC takes some tens of the hart's cycles: 10 ms by the least of them.
    const LOOKS: u32 = 100_000;
    for _ in 0..LOOKS {
        let ended = Word::Complete.read();
        let Some(queue) = Index::every().find(|queue| ended >> queue.get() & 1 == 1) else {
            continue;
        };
        let at = Word::Completion(queue);
        let before = at.read();
        at.write(before & !registers::primary::STATUS_MASK | 3 << registers::primary::STATUS_START);
        return Provoked::Written {
            before,
            behind: at.read(),
        };
    }
    Provoked::NoChain
}

/// The links of the descriptor that the walker is at and of the next ones, turned to memory of this probe: it may have read the
/// first ones already, and the port writes a link again as it gives a descriptor back. It answers with where the first lies.
fn leads_away() -> Provoked {
    const TURNED: usize = 8;
    let word = |offset: usize| {
        let at = <WifiMac as Instance>::BASE.wrapping_add(offset);
        // SAFETY: a word of the MAC's block, aligned to four octets, which a read does not change.
        unsafe { ptr::with_exposed_provenance::<u32>(at).read_volatile() }
    };
    let low = word(registers::rx_next_descriptor::OFFSET)
        & registers::rx_next_descriptor::ADDRESS_LOW_MASK;
    let high = word(registers::rx_descriptor_high_window::OFFSET)
        & registers::rx_descriptor_high_window::ADDRESS_HIGH_MASK;
    let Ok(at) = usize::try_from(high | low) else {
        return Provoked::NoRadio;
    };
    if low == 0 {
        return Provoked::NoRadio;
    }
    let foreign = foreign();
    let (first, mut at) = (at, at);
    for _ in 0..TURNED {
        let link = link_of(at);
        // SAFETY: a link, as `link_of` says.
        let before = unsafe { link.read_volatile() };
        // SAFETY: the same word. It is the port's: its ring writes the links and reaches no memory by what it reads of one.
        // From here on the walker writes what comes into the static above, which is nobody's; the port sees it outside its
        // list and asks for the stop, whose reset ends the walk.
        unsafe { link.write_volatile(foreign) };
        match usize::try_from(before) {
            Ok(next) if before != 0 && before != foreign => at = next,
            Ok(_) | Err(_) => break,
        }
    }
    Provoked::Written {
        before: u32::try_from(first).unwrap_or(0),
        // SAFETY: a link, as `link_of` says.
        behind: unsafe { link_of(first).read_volatile() },
    }
}

/// The link of the descriptor at `at`, which the walker or another link names: one of the port's ring, which lies in the
/// image's DMA memory for the program's life and is three words long.
fn link_of(at: usize) -> *mut u32 {
    ptr::with_exposed_provenance_mut::<u32>(at).wrapping_add(2)
}
