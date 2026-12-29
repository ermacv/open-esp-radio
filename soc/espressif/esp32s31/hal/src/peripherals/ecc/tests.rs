//! The accelerator's supply over the journal: what it writes, in its order, and what it says of its
//! clock.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, ResetLine as _, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, CryptoClockWords, Reference240,
};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{
        ClockGate::{self, Disabled, Enabled},
        Reset::{self, Asserted, Released},
    },
    hp_sys_clkrst::{CryptoClock, HpSysClkrstBootClock, Reference240 as Reference240Word},
    hp_system::EccMemoryPower,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

type Log = JournalLog<FromFacts>;
type Supplied<'h, 'a> = EccSupply<
    'h,
    Hooked<'a, Log, instances::HpSysClkrst>,
    Hooked<'a, Log, instances::HpSysClkrst>,
    Hooked<'a, Log, instances::HpSys>,
>;

/// What a store left in its word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Store {
    /// The memories' low power.
    LowPower(bool),
    /// The accelerator's gate and its reset.
    Clocks(ClockGate, Reset),
    /// The gate of the reference that is the source of all.
    Reference(ClockGate),
}

/// The stores of `run` over a supply from `source`, the words `fill` before.
fn stores(source: CryptoSource, fill: u32, run: impl FnOnce(&mut Supplied<'_, '_>)) -> Vec<Store> {
    let log = JournalLog::new(FromFacts);
    log.fill(fill);
    let log = &log;
    let word = CryptoClock::new(Block::hooked_at(log, instances::HpSysClkrst));
    let reference = Reference240Word::new(Block::hooked_at(log, instances::HpSysClkrst));
    let mut memories =
        EccMemories::new(EccMemoryPower::new(Block::hooked_at(log, instances::HpSys)));
    let (_trunk, shares) = BootClocks::new(HpSysClkrstBootClock::new(Block::hooked_at(
        log,
        instances::HpSysClkrst,
    )))
    .share_out();
    let mut group =
        CryptoClockWords::new(word, Reference240::new(reference)).sharing(shares.crypto);
    let mut clocks = group.on(source);
    let before = log.entries().len();
    run(&mut EccSupply::new(clocks.lend().ecc, &mut memories));
    let told = log.told(&[
        |at| {
            let word = Reference240Word::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(
                Block::hooked(at),
            )
            .read_ref_240m_ctrl0();
            Store::Reference(word.reg_ref_240m_clk_en())
        },
        |at| {
            let word =
                EccMemoryPower::<Hooked<'_, Probe, instances::HpSys>>::new(Block::hooked(at))
                    .read_ecc_mem_lp_ctrl();
            Store::LowPower(word.ecc_mem_lp_en())
        },
        |at| {
            let word =
                CryptoClock::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(Block::hooked(at))
                    .read_crypto_ctrl0();
            Store::Clocks(word.reg_crypto_ecc_clk_en(), word.reg_crypto_ecc_rst_en())
        },
    ]);
    told.into_iter()
        .filter(|(at, _)| at.get() >= before)
        .map(|(_, store)| store)
        .collect()
}

/// The memories have their power before the gate opens, and the block leaves its reset last.
#[test]
fn it_goes_on_by_its_power_its_gate_and_its_reset() {
    let on = stores(CryptoSource::Crystal, 0, |supply| supply.switch_on());
    assert_eq!(
        on,
        [
            Store::LowPower(false),
            Store::LowPower(false),
            Store::Clocks(Enabled, Released),
            Store::Clocks(Enabled, Asserted),
            Store::Clocks(Enabled, Released),
        ]
    );
}

/// The gate closes before the memories lose their power.
#[test]
fn it_goes_off_by_its_gate_and_its_power() {
    let off = stores(CryptoSource::Crystal, u32::MAX, |supply| {
        supply.switch_on();
        supply.switch_off();
    });
    let Some([Store::Clocks(gate, _), power]) = off.last_chunk() else {
        panic!("the gate, then the power: {off:x?}");
    };
    assert_eq!((*gate, *power), (Disabled, Store::LowPower(true)));
}

/// The line it lends is the accelerator's own.
#[test]
fn its_line_holds_the_accelerator_alone() {
    let pulse = stores(CryptoSource::Crystal, 0, |supply| {
        supply.reset_line().assert();
        supply.reset_line().release();
    });
    let [Store::Clocks(gate, held), Store::Clocks(after, released)] = pulse[..] else {
        panic!("two stores: {pulse:x?}");
    };
    assert_eq!((held, released, gate), (Asserted, Released, after));
}

#[test]
fn its_rate_is_its_source_s_and_none_is_below_the_slowest() {
    for (source, rate) in [
        (CryptoSource::Crystal, 40_000_000),
        (CryptoSource::Reference240, 240_000_000),
    ] {
        stores(source, 0, |supply| {
            assert_eq!(supply.rate().get(), rate);
            assert!(rate >= <Supplied<'_, '_> as Supply>::SLOWEST.get());
        });
    }
}
