//! What the chip's sensor stands on, over the journal: each operation's words. The order in which the sensor's driver
//! asks for them is that driver's.

use std::vec::Vec;

use super::{SensorSupply, Supplied, Supply, parts};
use oer_portable_machine_model::{JournalLog, JournalPlaces, Probe, Unmarked};
use oer_soc_espressif_esp32s31_pac::ownership::TemperatureSensorPeripherals;
use oer_soc_espressif_esp32s31_testing_models::{facts::FromFacts, words};

type Stands<'l> = SensorSupply<JournalPlaces<'l, FromFacts, Unmarked>>;

/// What a store of the supply's left in its word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// The analog side powered, and out of its reset.
    Side(bool, bool),
    /// The sensor's clock open, and its reset held.
    Sensor(bool, bool),
}

/// The stores of `run`, each by its word.
fn stores(run: impl for<'l> FnOnce(&mut Stands<'l>)) -> Vec<Step> {
    use oer_portable_machine_mmio::{Block, hook::Hooked};
    use oer_soc_espressif_esp32s31_pac::{
        dictionaries::Reset, instances, lp_peri_clkrst, lp_peri_clkrst::tsens_ctrl::LpTsensClkEn,
        pmu,
    };
    let log = JournalLog::<FromFacts, Unmarked>::new(FromFacts);
    let (_sensor, mut supply) = parts(TemperatureSensorPeripherals::hooked(&log));
    run(&mut supply);
    let told = log.told(&[
        |at| {
            let word = pmu::PmuSarI2c::<Hooked<'_, Probe, instances::Pmu>>::new(Block::hooked(at))
                .read_ana_peri_pwr_ctrl();
            Step::Side(word.xpd_perif_i2c(), word.rstb_perif_i2c())
        },
        |at| {
            let word =
                lp_peri_clkrst::LpPericlkrst::<Hooked<'_, Probe, instances::LpPericlkrst>>::new(
                    Block::hooked(at),
                )
                .read_tsens_ctrl();
            Step::Sensor(
                word.lp_tsens_clk_en() == LpTsensClkEn::Enabled,
                word.lp_tsens_rst_en() == Reset::Asserted,
            )
        },
    ]);
    told.into_iter().map(|(_, step)| step).collect()
}

/// The clock's end, then the analog side's.
const OFF: [Step; 3] = [
    Step::Sensor(false, false),
    Step::Side(false, true),
    Step::Side(false, false),
];

/// The analog side's reset is held across the settle, its power on before its reset's release; then
/// the sensor's clock, and its reset set and released. The
/// chip's reset leaves the side's power on; off, it has none, and goes on again by the same steps.
#[test]
fn the_supply_goes_on_and_off_in_one_order_from_the_reset_and_from_off() {
    const ON: u32 = words::SAR_POWERED | words::SAR_RESET_RELEASED;
    let mut settled = 0;
    let made = stores(|supply| {
        for _ in 0..2 {
            let on = supply.on(|| settled += 1);
            assert_eq!(on.supply().observe_power_word(), ON);
            drop(on);
            assert_eq!(supply.observe_power_word(), 0);
        }
    });
    assert_eq!(settled, 2);
    let on = |held| {
        [
            held,
            Step::Side(true, false),
            Step::Side(true, true),
            Step::Sensor(true, false),
            Step::Sensor(true, true),
            Step::Sensor(true, false),
        ]
    };
    assert_eq!(
        made,
        [
            &on(Step::Side(true, false))[..],
            &OFF,
            &on(Step::Side(false, false)),
            &OFF,
        ]
        .concat()
    );
}

#[test]
fn the_clock_alone_is_opened_and_its_end_is_the_whole_supply_s() {
    let made = stores(|supply| drop(supply.with_clock()));
    // The side's power is on and its reset held behind the chip's own.
    assert_eq!(
        made,
        [
            Step::Sensor(true, false),
            Step::Sensor(false, false),
            Step::Side(false, false),
            Step::Side(false, false),
        ]
    );
}
