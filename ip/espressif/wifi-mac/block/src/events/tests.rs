//! One sample of the bank: what it says, and what its acknowledgement clears.

use std::vec::Vec;

use super::*;
use crate::registers::{SIZE, clear, status};

const WORD: usize = size_of::<u32>();

/// The bank's words, each `fill`.
fn words(fill: u32) -> Vec<u32> {
    std::vec![fill; SIZE / WORD]
}

/// The handler's part over `words`.
fn bank(words: &mut [u32]) -> MacInterruptEventRegisters<oer_portable_machine_mmio::Host<'_>> {
    MacInterruptEventRegisters::new(InterruptEvents::host(words).expect("the block's words"))
}

#[test]
fn an_empty_sample_acknowledges_nothing() {
    let mut memory = words(0);
    {
        let mut bank = bank(&mut memory);
        let sample = bank.mac_interrupt_status();
        assert!(sample.is_empty() && sample.observation().is_empty());
        bank.acknowledge_mac_interrupts(sample);
    }
    assert_eq!(memory, words(0));
}

/// What was sampled is stored into the clear word, no lane more.
#[test]
fn an_acknowledgement_stores_its_sample_alone() {
    const SAMPLED: u32 = status::TX_COMPLETE_MASK | status::RX_ASSOCIATED_AUXILIARY_24_MASK;
    let mut memory = words(0);
    memory[status::OFFSET / WORD] = SAMPLED;
    let mut expected = memory.clone();
    expected[clear::OFFSET / WORD] = SAMPLED;
    {
        let mut bank = bank(&mut memory);
        let sample = bank.mac_interrupt_status();
        bank.acknowledge_mac_interrupts(sample);
    }
    assert_eq!(memory, expected);
}

#[test]
fn a_full_status_reads_every_cause() {
    let mut memory = words(u32::MAX);
    let bank = bank(&mut memory);
    let observation = bank.mac_interrupt_status().observation();
    assert_eq!(observation.work_events(), MacInterruptEvents::all());
    assert!(observation.has_unhandled_event());
    assert!(
        observation
            .seen()
            .contains(MacInterruptSeen::FatalAssertion)
    );
    assert_eq!(bank.mac_interrupt_raw_word(), u32::MAX);
}

#[test]
fn the_seen_set_names_each_observed_cause_and_side_event() {
    let mut memory = words(u32::MAX);
    let seen = bank(&mut memory)
        .mac_interrupt_status()
        .observation()
        .seen();
    let handlers = MacInterruptSeen::FatalWordNotKept
        .set()
        .union(MacInterruptSeen::Standing.set())
        .union(MacInterruptSeen::Nothing.set());
    assert_eq!(
        seen,
        MacInterruptSeenSet::all().without(handlers),
        "every cause and side event; the others are the handler's"
    );
    let one = MacInterruptObservation::from_semantic_events(
        MacInterruptCause::Received.set(),
        MacInterruptSideEvent::Unhandled.set(),
    );
    assert_eq!(
        one.seen(),
        MacInterruptSeen::Received
            .set()
            .union(MacInterruptSeen::Unhandled.set())
    );
}

/// Each cause is compared by its own bit, also those that an observation gives one name.
#[test]
fn a_cause_is_up_again_by_its_bit_alone() {
    let status = status::OFFSET / WORD;
    for cleared_bit in 0..32 {
        for bit in 0..32 {
            let mut memory = words(0);
            memory[status] = 1 << cleared_bit;
            let cleared = {
                let mut bank = bank(&mut memory);
                let sample = bank.mac_interrupt_status();
                bank.acknowledge_mac_interrupts(sample)
            };
            memory[status] = 1 << bit;
            let sample = bank(&mut memory).mac_interrupt_status();
            assert!(!sample.is_empty());
            assert_eq!(sample.holds_again(cleared), bit == cleared_bit);
        }
    }
}

/// Each of the two causes of a receive is one by itself, and its success, which is closed, is none.
#[test]
fn a_receive_is_told_of_by_its_two_causes_alone() {
    let seen = |causes: u32| {
        let mut memory = words(0);
        memory[status::OFFSET / WORD] = causes;
        bank(&mut memory)
            .mac_interrupt_status()
            .observation()
            .seen()
    };
    for cause in [
        status::RX_ASSOCIATED_AUXILIARY_5_MASK,
        status::RX_ASSOCIATED_AUXILIARY_24_MASK,
    ] {
        assert_eq!(seen(cause), MacInterruptSeen::Received.set());
    }
    assert_eq!(
        seen(status::RX_SUCCESS_MASK),
        MacInterruptSeen::Unhandled.set()
    );
}
