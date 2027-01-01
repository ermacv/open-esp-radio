//! The banks over host memory: a route writes its own word's line and no more, and a source that stands is read at its
//! own bit of its own hart's bank.

use oer_portable_machine_mmio::Host;
use std::vec::Vec;

use super::*;
use oer_soc_espressif_esp32s31_pac::interrupt_core::{int_status_reg_2, int_status_reg_5};

const WORDS: usize = instances::interrupt_core0::SIZE / 4;

fn filled(word: u32) -> Vec<u32> {
    std::vec![word; WORDS]
}

fn bank(words: &mut [u32]) -> InterruptCore0<Host<'_>> {
    InterruptCore0::host(words).expect("the memory holds the bank")
}

const SOURCE: Source = Source(Index::constant::<12>());

#[test]
fn a_route_writes_its_source_s_line_alone_and_is_silenced_again() {
    let mut words = filled(u32::MAX);
    Hart0Routes::new(bank(&mut words)).route(SOURCE, U32::constant::<20>());
    let routed = bank(&mut words).read_route(SOURCE.0);
    assert_eq!(routed.map().get(), 20);
    assert_eq!(routed.pass_level().get(), 3, "the source's own field stays");
    let changed = |words: &[u32]| words.iter().filter(|&&word| word != u32::MAX).count();
    assert_eq!(changed(&words), 1, "no other word");
    Hart0Routes::new(bank(&mut words)).silence(SOURCE);
    assert_eq!(bank(&mut words).read_route(SOURCE.0).map().get(), 0);
    assert_eq!(changed(&words), 1);
}

#[test]
fn every_source_is_silenced_at_once_and_the_rest_of_the_bank_stays() {
    let mut words = filled(u32::MAX);
    Hart0Routes::new(bank(&mut words)).silence_all();
    let bank = bank(&mut words);
    for source in SOURCES {
        let route = bank.read_route(source.0);
        assert_eq!((route.map().get(), route.pass_level().get()), (0, 3));
    }
    drop(bank);
    assert!(words[route::COUNT..].iter().all(|&word| word == u32::MAX));
}

#[test]
fn a_bank_says_its_hart() {
    assert_eq!(<Hart0Routes as RouteBank>::HART.get(), 0);
    assert_eq!(<Hart1Routes as RouteBank>::HART.get(), 1);
}

/// Status word n holds the sources 32n to 32n + 31, of the hart that is asked about alone.
#[test]
fn a_source_stands_at_its_bit_of_its_hart_s_bank_alone() {
    for active in Hart::ALL {
        let mut banks = [filled(0), filled(0)];
        let words = active.at_mut(&mut banks);
        words[int_status_reg_2::OFFSET / 4] = 1 << (68 % 32);
        words[int_status_reg_5::OFFSET / 4] = 1 << (168 % 32);
        let [hart0, hart1] = &mut banks;
        let pending = Pending::new(
            InterruptCore0Status::host(hart0).expect("hart 0's bank"),
            InterruptCore1Status::host(hart1).expect("hart 1's bank"),
        );
        for asked in Hart::ALL {
            let expected = if asked == active {
                [0, 0, 1 << 4, 0, 0, 1 << 8]
            } else {
                [0; SOURCE_WORDS]
            };
            assert_eq!(pending.of(asked), expected);
        }
    }
}
