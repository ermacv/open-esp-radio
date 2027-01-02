//! What a CPU exception inside an interrupt leaves of its stack: the addresses of the image's own
//! code that lay above `sp`, each with its place. The host, which has the image's ELF, tells the
//! chain of calls from them: which of them are of a live frame no chip knows without the frames'
//! sizes.
//!
//! **No other word of a stack is kept**: a stack may hold a key. A word that happens to be the
//! address of code is kept whatever it was.
//!
//! They lie in a retained cell of their own, beside the exception's record and not in it: the
//! start that finds them says the record and clears it before a host asks. They carry the number
//! of the start they are of and a sum, so an older start's, or half of them, are nobody's.
//!
//! Only an interrupt stack is read, which lies in SRAM: a task's lies where a fatal path may not
//! read.

use crate::fault_record::{SUM, fold};
#[cfg(any(test, target_arch = "riscv32"))]
use crate::stacks::Stretch;
use crate::starts::Start;
use oer_portable_memory_placement::retained::RetainedGuard;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_portable_values_address_space::Address;
#[cfg(all(target_arch = "riscv32", chip_vectors))]
use oer_portable_values_address_space::Image;
use oer_protocols_host_link_wire as wire;

/// How many addresses are kept, from `sp` up.
///
/// SOURCE: HW_S31_ADDRESSES_ON_AN_INTERRUPT_STACK_20261228: seven of the first forty are of live
/// frames, by the median, and the chain is whole to the interrupt's entry in four of five.
pub const ADDRESSES: usize = 40;
const _: () = const {
    if ADDRESSES > wire::CRASH_ADDRESSES {
        panic!("a frame takes every address that is kept");
    }
};

/// An address of code that lay on the stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Found {
    /// The words between `sp` and it.
    pub words: u16,
    pub address: u32,
}

/// The addresses as retained memory holds them; every bit pattern is one, which only
/// [`of`](Self::of) reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq, bytemuck::AnyBitPattern)]
#[repr(C)]
pub struct CrashStack {
    /// The number of the start that ended; zero while they are written.
    made_in: u32,
    /// From `sp` up; zero behind the last.
    addresses: [u32; ADDRESSES],
    /// The words between `sp` and each.
    words: [u16; ADDRESSES],
    /// The sum of all before it.
    check: u32,
}

impl CrashStack {
    /// Keep the addresses among `stack`, the words from `sp` up, that lie in one of the
    /// spans of `code`.
    #[cfg(any(test, target_arch = "riscv32"))]
    #[optimize(size)]
    fn keep(&mut self, start: Start, stack: impl Iterator<Item = u32>, code: &[Option<Stretch>]) {
        self.made_in = 0;
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        self.addresses = [0; ADDRESSES];
        let mut places = self.addresses.iter_mut().zip(&mut self.words);
        for (words, word) in (0..=u16::MAX).zip(stack) {
            // An instruction lies on an even address.
            let is_code = word.is_multiple_of(2)
                && code
                    .iter()
                    .flatten()
                    .any(|span| span.contains(Address::new(word)));
            if !is_code {
                continue;
            }
            let Some((address, place)) = places.next() else {
                break;
            };
            *address = word;
            *place = words;
        }
        self.made_in = start.get();
        self.check = self.sum();
    }

    fn sum(&self) -> u32 {
        let Self {
            made_in,
            addresses,
            words,
            check: _,
        } = self;
        let sum = fold(SUM, bytemuck::bytes_of(made_in));
        let sum = fold(sum, bytemuck::cast_slice(addresses));
        fold(sum, bytemuck::cast_slice(words))
    }

    /// Whether these are whole and of the start `last`.
    fn is_of(&self, last: Start) -> bool {
        self.made_in == last.get() && self.check == self.sum()
    }

    /// The frame that tells them, of an exception that found `mepc`, `ra` and `sp`.
    pub(crate) fn said(&self, registers: [u32; 3]) -> wire::CrashStack<'_> {
        let count = self.addresses.iter().take_while(|address| **address != 0);
        let addresses = self
            .addresses
            .get(..count.count())
            .unwrap_or(&self.addresses);
        wire::CrashStack::new(
            self.made_in,
            registers,
            bytemuck::cast_slice(addresses),
            bytemuck::cast_slice(&self.words),
        )
    }

    /// The addresses of the start `last`, from `sp` up; none where these are of another one, or
    /// were cut off.
    fn of(&self, last: Start) -> Option<impl Iterator<Item = Found> + '_> {
        self.is_of(last).then(|| {
            self.addresses
                .iter()
                .zip(&self.words)
                .map(|(address, words)| Found {
                    words: *words,
                    address: *address,
                })
                .take_while(|found| found.address != 0)
        })
    }
}

oer_soc_espressif_family_contracts_layout::retained_static! {
    static KEPT: CrashStack;
}

/// Give `read` what the exception left that ended `start`; none where it left nothing.
pub(crate) fn of<T>(start: u32, read: impl FnOnce(Option<&CrashStack>) -> T) -> T {
    let kept = KEPT.try_lock();
    let of_it = |kept: &&CrashStack| Start::new(start).is_some_and(|start| kept.is_of(start));
    read(kept.as_deref().filter(of_it))
}

/// What the exception that ended the last start left, where it lies: nobody else has it as long as this lives.
pub struct Last(Option<(RetainedGuard<'static, CrashStack>, Start)>);

impl Last {
    /// The addresses that it found on its stack, from `sp` up. None where the start ended otherwise, or on
    /// the stack of a task.
    pub fn found(&self) -> impl Iterator<Item = Found> + '_ {
        self.0.iter().filter_map(|held| held.0.of(held.1)).flatten()
    }
}

/// What ended the last start left.
pub fn last() -> Last {
    let last = crate::starts::this().and_then(Start::before);
    Last(KEPT.try_lock().zip(last))
}

/// Keep what lies on `hart`'s interrupt stack above `sp`, where the start has a number and
/// `sp` lies there.
#[cfg(all(target_arch = "riscv32", chip_vectors))]
#[optimize(size)]
pub(crate) fn keep(
    hart: oer_soc_espressif_family_contracts_platform::Hart,
    sp: Address<Image>,
    start: Option<Start>,
) {
    if let (Some(start), Some(stack), Some(mut kept)) =
        (start, crate::stacks::above(hart, sp), KEPT.try_lock())
    {
        kept.keep(start, stack, &crate::stacks::code());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: [Option<Stretch>; 3] = [
        Stretch::new(Address::new(0x5001_0000), Address::new(0x5001_1000)),
        // A span that an image has nothing in.
        None,
        Stretch::new(Address::new(0x2f00_0000), Address::new(0x2f00_0100)),
    ];

    fn start(number: u32) -> Start {
        Start::new(number).unwrap()
    }

    fn empty() -> CrashStack {
        bytemuck::Zeroable::zeroed()
    }

    fn kept(stack: &[u32]) -> Vec<(u16, u32)> {
        let mut held = empty();
        held.keep(start(7), stack.iter().copied(), &CODE);
        let found = held.of(start(7)).unwrap();
        found.map(|found| (found.words, found.address)).collect()
    }

    #[test]
    fn only_addresses_of_the_code_are_kept_each_with_its_place() {
        let stack = [
            0x1234_5678,
            0x5001_0000,
            0x5001_0fff,
            0x5001_0ffe,
            0x5001_1000,
            0,
            0x2f00_00fe,
            0x2eff_fffe,
        ];
        assert_eq!(
            kept(&stack),
            [(1, 0x5001_0000), (3, 0x5001_0ffe), (6, 0x2f00_00fe)]
        );
        assert_eq!(kept(&[]), []);
    }

    #[test]
    fn the_first_from_sp_up_are_kept_where_more_lie_there() {
        let stack: Vec<u32> = (0..100).map(|at| 0x5001_0000 + at * 2).collect();
        let found = kept(&stack);
        assert_eq!(found.len(), ADDRESSES);
        assert_eq!(found.first(), Some(&(0, 0x5001_0000)));
        assert_eq!(found.last(), Some(&(39, 0x5001_0000 + 39 * 2)));
    }

    /// The frame has what was kept, and nothing behind it.
    #[test]
    fn what_is_said_is_what_was_kept() {
        let mut held = empty();
        held.keep(
            start(7),
            [1, 0x5001_0000, 0, 0x2f00_00fe].into_iter(),
            &CODE,
        );
        let said = held.said([2, 3, 4]);
        assert_eq!((said.start, said.mepc, said.ra, said.sp), (7, 2, 3, 4));
        let found: Vec<_> = said.found().collect();
        assert_eq!(found, [(1, 0x5001_0000), (3, 0x2f00_00fe)]);
    }

    /// An older start's, another's and half of them are nobody's; a later crash leaves nothing of
    /// a longer one before it.
    #[test]
    fn they_are_of_one_start_whole() {
        let mut held = empty();
        let of = |held: &CrashStack, number| held.of(start(number)).map(Iterator::count);
        assert_eq!(of(&held, 1), None);
        held.keep(start(7), [0x5001_0000, 0x5001_0002].into_iter(), &CODE);
        assert_eq!(
            (of(&held, 6), of(&held, 7), of(&held, 8)),
            (None, Some(2), None)
        );
        let (mut address, mut place, mut number, mut check) = (held, held, held, held);
        address.addresses[1] ^= 2;
        place.words[0] ^= 1;
        number.made_in ^= 1;
        check.check ^= 1;
        for torn in [address, place, number, check] {
            assert_eq!(of(&torn, torn.made_in), None, "{torn:?}");
        }
        held.keep(start(8), [0x5001_0004].into_iter(), &CODE);
        assert_eq!((of(&held, 7), of(&held, 8)), (None, Some(1)));
    }
}
