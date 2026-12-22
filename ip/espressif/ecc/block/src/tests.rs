//! The accelerator's atoms over the journal of their accesses and over host
//! memory: each one's stores, in their order, and what it reads.

use std::{vec, vec::Vec};

use oer_portable_address_space::{Address, Offset};
use oer_portable_bounded::Index;
use oer_portable_mmio::{Block, Host, hook::Hooked};
use oer_tools_test_journal::{AsWritten, Direction, JournalLog, Region};

use super::{
    Accelerator, Calculation, Done, Memory, ModBase, Number, SecurityMode, VerificationResult,
    WorkMode,
    registers::{
        Engine, SIZE, Status,
        conf::{self, KeyLength},
        free::{self, Free},
        int_clr,
        int_ena::{self, CalcDoneIntEna},
    },
    split,
};

/// The accelerator's words, each filled with `fill`.
fn words(fill: u32) -> Vec<u32> {
    vec![fill; SIZE / 4]
}

fn engine(words: &mut [u32]) -> Engine<Host<'_>> {
    Engine::host(words).expect("the words")
}

type Log = JournalLog<AsWritten>;

/// `body` with the block's two parts over one memory filled with `fill`; the
/// stores it makes after the split's own, in their order.
fn stores(
    fill: u32,
    body: impl for<'a, 's> FnOnce(Accelerator<'s, Hooked<'a, Log>>, Done<'s, Hooked<'a, Log>>),
) -> Vec<(Offset, u32)> {
    let region = Region::new("ECC", Address::new(0x1000), SIZE).expect("the block's region");
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(region, fill);
    let status = Status::new(Block::hooked(&log, memory).expect("the status"));
    let engine = Engine::new(Block::hooked(&log, memory).expect("the engine"));
    let (accelerator, done) = split(engine, &status);
    body(accelerator, done);
    let mut stores: Vec<_> = log
        .accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| (access.offset, access.value))
        .collect();
    // The split turns the interrupt off.
    assert_eq!(
        stores.remove(0),
        (at(int_ena::OFFSET), fill & !int_ena::CALC_DONE_INT_ENA_MASK)
    );
    stores
}

fn at(offset: usize) -> Offset {
    Offset::of_usize(offset).expect("an offset of the block")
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
const PRODUCT: Calculation = Calculation {
    work: WorkMode::PointMultiply,
    base: ModBase::Prime,
    security: SecurityMode::ConstantTime,
};

/// The stores of a start: the configuration without it, then with it.
fn started(calculation: Calculation) -> [(Offset, u32); 2] {
    // The word of `calculation`, by the block's own store of it.
    let mut words = words(0);
    engine(&mut words).store_conf(calculation.word(super::Start::Idle));
    let word = words[conf::OFFSET / 4];
    let stored = engine(&mut words).read_conf();
    assert_eq!(stored.key_length(), KeyLength::P256);
    assert_eq!(stored.work_mode_variant(), Some(calculation.work));
    assert_eq!(stored.mod_base(), calculation.base);
    assert_eq!(stored.security_mode(), calculation.security);
    [
        (at(conf::OFFSET), word),
        (at(conf::OFFSET), word | conf::START_MASK),
    ]
}

const CLEARED: u32 = int_clr::CALC_DONE_INT_CLR_MASK;

#[test]
fn a_raising_calculation_clears_the_status_before_its_enable_and_disables_at_its_end() {
    let stores = stores(0, |mut accelerator, _done| {
        let raising = accelerator.raise(PRODUCT);
        drop(raising);
    });
    let [configured, begun] = started(PRODUCT);
    assert_eq!(
        stores,
        [
            (at(int_clr::OFFSET), CLEARED),
            (at(int_ena::OFFSET), int_ena::CALC_DONE_INT_ENA_MASK),
            configured,
            begun,
            (at(int_ena::OFFSET), 0),
        ]
    );
}

#[test]
fn a_polled_calculation_clears_the_status_and_enables_nothing() {
    let stores = stores(0, |mut accelerator, _done| {
        let polled = accelerator.poll(CHECK);
        assert!(!polled.is_ended());
    });
    let [configured, begun] = started(CHECK);
    assert_eq!(stores, [(at(int_clr::OFFSET), CLEARED), configured, begun]);
}

#[test]
fn a_start_takes_nothing_from_the_word_before_it() {
    // Every bit stands: a start by a read-modify-write would keep the clock's
    // forced gates, the block's own reset and another curve.
    let stores = stores(u32::MAX, |mut accelerator, _done| {
        let _polled = accelerator.poll(CHECK);
    });
    let mut words = words(0);
    for (offset, value) in stores {
        if offset == at(conf::OFFSET) {
            words[conf::OFFSET / 4] = value;
            assert_eq!(value & conf::RESET_MASK, 0);
            let conf = engine(&mut words).read_conf();
            assert_eq!(conf.work_mode_variant(), Some(CHECK.work));
            assert_eq!(conf.key_length(), KeyLength::P256);
            assert_eq!(conf.security_mode(), SecurityMode::Plain);
        }
    }
}

#[test]
fn the_handler_clears_the_status_and_nothing_else() {
    assert_eq!(
        stores(u32::MAX, |_accelerator, mut done| done.acknowledge()),
        [(at(int_clr::OFFSET), CLEARED)]
    );
}

#[test]
fn an_end_is_the_raw_status() {
    let mut ended = false;
    stores(u32::MAX, |mut accelerator, _done| {
        ended = accelerator.poll(CHECK).is_ended();
    });
    assert!(ended);
}

#[test]
fn each_memory_keeps_its_own_number() {
    stores(0, |mut accelerator, _done| {
        for (of, memory) in (1..).zip(Memory::ALL) {
            accelerator.load(memory, &number(of));
        }
        for (of, memory) in (1..).zip(Memory::ALL) {
            let mut read = Number::default();
            accelerator.read(memory, &mut read);
            assert_eq!(read, number(of), "{memory:?}");
        }
    });
}

#[test]
fn an_erasure_leaves_no_word_of_any_memory() {
    let mut words = words(u32::MAX);
    let mut status = self::words(0);
    let status = Status::host(&mut status).expect("the words");
    split(engine(&mut words), &status).0.erase();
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
fn the_hold_is_its_bit_alone() {
    assert_eq!(
        stores(u32::MAX, |mut accelerator, _done| accelerator.hold()),
        [(at(free::OFFSET), !free::FREE_MASK)]
    );
    assert_eq!(Free::Held.bits().get(), 0);
    assert_eq!(CalcDoneIntEna::Disabled.bits().get(), 0);
}

#[test]
fn the_verdict_is_what_the_hardware_shows() {
    for (fill, verdict) in [
        (u32::MAX, VerificationResult::OnCurve),
        (0, VerificationResult::OffCurve),
    ] {
        stores(fill, |accelerator, _done| {
            assert_eq!(accelerator.verdict(), verdict);
        });
    }
}
