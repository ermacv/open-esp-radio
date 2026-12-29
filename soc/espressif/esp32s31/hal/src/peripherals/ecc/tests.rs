//! The accelerator's supply over the journal: what it writes, in its order, and what it says of its
//! clock.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, ResetLine as _, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe};
use oer_portable_values_bounded::Index;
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
type Wired<'h, 'a> = EccSupply<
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
fn stores(source: CryptoSource, fill: u32, run: impl FnOnce(Wired<'_, '_>)) -> Vec<Store> {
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
    run(EccSupply::new(clocks.lend().ecc, &mut memories));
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
            Store::LowPower(word.ecc_mem_lp_en() == EccMemLpEn::Off)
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

/// The memories have their power before the gate opens, and the block leaves its reset last; the gate closes
/// before the memories lose their power.
#[test]
fn it_goes_on_by_its_power_its_gate_and_its_reset_and_off_by_its_gate_and_its_power() {
    let made = stores(CryptoSource::Crystal, 0, |supply| drop(supply.on()));
    assert_eq!(
        made,
        [
            Store::LowPower(false),
            Store::LowPower(false),
            Store::Clocks(Enabled, Released),
            Store::Clocks(Enabled, Asserted),
            Store::Clocks(Enabled, Released),
            Store::Clocks(Disabled, Released),
            Store::LowPower(true),
        ]
    );
}

/// The accelerator's operands over the chip's facts: a number is loaded and read by `run`'s supply, or behind it.
fn loaded(run: impl FnOnce(&mut EccMemories<Hooked<'_, Log, instances::HpSys>>)) {
    let log = &JournalLog::new(FromFacts);
    let mut operands = Operands::new(Block::hooked_at(log, instances::Ecc));
    let mut memories =
        EccMemories::new(EccMemoryPower::new(Block::hooked_at(log, instances::HpSys)));
    memories.power_up();
    operands.modify_k(Index::constant::<0>(), |word| {
        word.set_data(7);
    });
    run(&mut memories);
    assert_eq!(operands.read_k(Index::constant::<0>()).data(), 7);
}

/// The chip's facts say that the memories stand behind their power, so a journal over them judges it.
#[test]
#[should_panic(
    expected = "ECC is reached at 0x100 with its power off: HP_SYS.ECC_MEM_LP_CTRL.ECC_MEM_LP_EN is 1"
)]
fn its_memories_are_not_reached_without_their_power() {
    loaded(|memories| memories.power_down());
}

#[test]
fn its_memories_are_reached_with_their_power() {
    loaded(|_| {});
}

/// The line it lends is the accelerator's own.
#[test]
fn its_line_holds_the_accelerator_alone() {
    let switched = stores(CryptoSource::Crystal, 0, |supply| drop(supply.on())).len();
    let pulsed = stores(CryptoSource::Crystal, 0, |supply| {
        let on = supply.on();
        on.reset_line().assert();
        on.reset_line().release();
    });
    assert_eq!(pulsed.len(), switched + 2);
    assert_eq!(
        pulsed[5..7],
        [
            Store::Clocks(Enabled, Asserted),
            Store::Clocks(Enabled, Released)
        ]
    );
}

#[test]
fn its_rate_is_its_source_s_and_none_is_below_the_slowest() {
    for (source, rate) in [
        (CryptoSource::Crystal, 40_000_000),
        (CryptoSource::Reference240, 240_000_000),
    ] {
        stores(source, 0, |supply| {
            assert_eq!(supply.on().rate().get(), rate);
            assert!(rate >= <Wired<'_, '_> as Supply>::SLOWEST.get());
        });
    }
}
