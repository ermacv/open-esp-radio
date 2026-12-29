//! The accelerator's supply over the journal: what it writes, in its order, and what it says of its
//! clock.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, ResetLine as _, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog, Region};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, CryptoClockWords, Reference240,
};
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::{
        CryptoClock, HpSysClkrstBootClock, Reference240 as Reference240Word, crypto_ctrl0,
    },
    hp_system::{EccMemoryPower, ecc_mem_lp_ctrl},
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::*;

type Log = JournalLog<FromFacts>;
type Supplied<'h, 'a> = EccSupply<
    'h,
    Hooked<'a, Log, instances::HpSysClkrst>,
    Hooked<'a, Log, instances::HpSysClkrst>,
    Hooked<'a, Log, instances::HpSys>,
>;

/// Which word a store went to, and the word.
type Store = (Region, u32);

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
    let before = log.accesses().len();
    run(&mut EccSupply::new(clocks.lend().ecc, &mut memories));
    log.accesses()
        .into_iter()
        .skip(before)
        .filter(|access| access.direction == Direction::Write)
        .map(|access| (access.region, access.value))
        .collect()
}

const CLOCKS: Region = regions::hp_sys_clkrst::REGION;
const POWER: Region = regions::hp_sys::REGION;
const GATE: u32 = crypto_ctrl0::REG_CRYPTO_ECC_CLK_EN_MASK;
const RESET: u32 = crypto_ctrl0::REG_CRYPTO_ECC_RST_EN_MASK;
const LOW_POWER: u32 = ecc_mem_lp_ctrl::ECC_MEM_LP_EN_MASK;

/// The memories have their power before the gate opens, and the block leaves its reset last.
#[test]
fn it_goes_on_by_its_power_its_gate_and_its_reset() {
    let on = stores(CryptoSource::Crystal, 0, |supply| supply.switch_on());
    let [low, forced, gate, held, released] = on.as_slice() else {
        panic!("five stores: {on:x?}");
    };
    assert!(
        [low, forced]
            .iter()
            .all(|(word, value)| *word == POWER && value & LOW_POWER == 0)
    );
    assert!(
        [gate, held, released]
            .iter()
            .all(|(word, value)| *word == CLOCKS && value & GATE != 0)
    );
    assert_eq!(
        [gate, held, released].map(|(_, value)| value & RESET),
        [0, RESET, 0]
    );
}

/// The gate closes before the memories lose their power.
#[test]
fn it_goes_off_by_its_gate_and_its_power() {
    let off = stores(CryptoSource::Crystal, u32::MAX, |supply| {
        supply.switch_on();
        supply.switch_off();
    });
    let Some([(first, gate), (second, power)]) = off.last_chunk() else {
        panic!("two stores at least: {off:x?}");
    };
    assert_eq!((*first, gate & GATE), (CLOCKS, 0));
    assert_eq!((*second, power & LOW_POWER), (POWER, LOW_POWER));
}

/// The line it lends is the accelerator's own.
#[test]
fn its_line_holds_the_accelerator_alone() {
    let pulse = stores(CryptoSource::Crystal, 0, |supply| {
        supply.reset_line().assert();
        supply.reset_line().release();
    });
    let [(_, held), (_, released)] = pulse.as_slice() else {
        panic!("two stores: {pulse:x?}");
    };
    assert_eq!((held ^ released, held & RESET), (RESET, RESET));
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
