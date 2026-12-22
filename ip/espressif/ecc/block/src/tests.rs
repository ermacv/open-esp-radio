//! The accelerator's atoms on host memory: each one's stores and reads.

use std::{vec, vec::Vec};

use oer_portable_bounded::Index;
use oer_portable_mmio::Host;

use super::{
    Accelerator, Calculation, Memory, ModBase, Number, SecurityMode, VerificationResult, WorkMode,
    registers::{Engine, SIZE, conf::KeyLength, free::Free, int_ena::CalcDoneIntEna},
};

/// The accelerator's words, each filled with `fill`.
fn words(fill: u32) -> Vec<u32> {
    vec![fill; SIZE / 4]
}

fn accelerator(words: &mut [u32]) -> Accelerator<Host<'_>> {
    Accelerator::new(engine(words))
}

fn engine(words: &mut [u32]) -> Engine<Host<'_>> {
    Engine::host(words).expect("the words")
}

/// A number whose words tell it and themselves apart.
fn number(of: u32) -> Number {
    core::array::from_fn(|index| of << 8 | u32::try_from(index).unwrap())
}

const CHECK: Calculation = Calculation {
    work: WorkMode::PointVerify,
    base: ModBase::Order,
    security: SecurityMode::Plain,
};

#[test]
fn a_calculation_is_configured_whole_and_starts_nothing() {
    for (calculation, before) in [
        (CHECK, 0),
        (
            Calculation {
                work: WorkMode::PointMultiply,
                base: ModBase::Prime,
                security: SecurityMode::ConstantTime,
            },
            0,
        ),
        // What the calculation before it set does not stay.
        (CHECK, 0b11_1111_1100),
    ] {
        let mut words = words(before);
        accelerator(&mut words).configure(calculation);
        let conf = engine(&mut words).read_conf();
        assert_eq!(conf.key_length(), KeyLength::P256);
        assert_eq!(conf.work_mode_variant(), Some(calculation.work));
        assert_eq!(conf.mod_base(), calculation.base);
        assert_eq!(conf.security_mode(), calculation.security);
        assert!(!conf.start());
    }
}

#[test]
fn a_start_keeps_the_configuration_and_stands_until_the_hardware_clears_it() {
    let mut words = words(0);
    let mut accelerator = accelerator(&mut words);
    accelerator.configure(CHECK);
    assert!(!accelerator.is_started());
    accelerator.start();
    assert!(accelerator.is_started());
    let conf = engine(&mut words).read_conf();
    assert_eq!(conf.work_mode_variant(), Some(CHECK.work));
    assert_eq!(conf.key_length(), KeyLength::P256);
}

#[test]
fn a_reset_is_asked_with_the_configuration_in_place_and_starts_nothing() {
    let mut words = words(0);
    let mut accelerator = accelerator(&mut words);
    accelerator.configure(CHECK);
    let configured = words.clone();
    self::accelerator(&mut words).reset();
    assert_ne!(words, configured);
    assert!(!self::accelerator(&mut words).is_started());
    let conf = engine(&mut words).read_conf();
    assert_eq!(conf.work_mode_variant(), Some(CHECK.work));
}

#[test]
fn each_memory_keeps_its_own_number() {
    let mut words = words(0);
    let mut accelerator = accelerator(&mut words);
    for (of, memory) in (1..).zip(Memory::ALL) {
        accelerator.load(memory, &number(of));
    }
    for (of, memory) in (1..).zip(Memory::ALL) {
        assert_eq!(accelerator.number(memory), number(of), "{memory:?}");
    }
    // The least significant word lies first.
    let engine = engine(&mut words);
    assert_eq!(engine.read_px(Index::constant::<0>()).data(), 0x200);
    assert_eq!(engine.read_px(Index::constant::<7>()).data(), 0x207);
}

#[test]
fn an_erasure_leaves_no_word_of_any_memory() {
    let mut words = words(u32::MAX);
    accelerator(&mut words).erase();
    let engine = engine(&mut words);
    for index in Index::every() {
        for word in [
            engine.read_k(index).data(),
            engine.read_px(index).data(),
            engine.read_py(index).data(),
            engine.read_qx(index).data(),
            engine.read_qy(index).data(),
            engine.read_qz(index).data(),
        ] {
            assert_eq!(word, 0);
        }
    }
}

#[test]
fn the_hold_and_the_interrupt_are_a_bit_each() {
    let mut words = words(u32::MAX);
    let mut accelerator = accelerator(&mut words);
    accelerator.hold();
    accelerator.disable_interrupt();
    let engine = engine(&mut words);
    assert_eq!(engine.read_free().free(), Free::Held);
    assert_eq!(
        engine.read_int_ena().calc_done_int_ena(),
        CalcDoneIntEna::Disabled
    );
    let mut words = self::words(0);
    self::accelerator(&mut words).enable_interrupt();
    assert_eq!(
        self::engine(&mut words).read_int_ena().calc_done_int_ena(),
        CalcDoneIntEna::Enabled
    );
}

#[test]
fn the_verdict_is_what_the_hardware_shows() {
    assert_eq!(
        accelerator(&mut words(u32::MAX)).verdict(),
        VerificationResult::OnCurve
    );
    assert_eq!(
        accelerator(&mut words(0)).verdict(),
        VerificationResult::OffCurve
    );
}
