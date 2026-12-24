//! The PSRAM supply's atoms over host memory: each writes its own fields.

use std::vec;

use super::*;

#[test]
fn the_psram_supply_s_atoms_each_write_their_own_fields() {
    let mut words = vec![0; instances::pmu::SIZE / 4];
    let mut view = PmuBootClock::host(&mut words).expect("host memory holds it");
    view.modify_ext_ldo_ctrl(|w| {
        w.set_ext_ldo_tie_high();
    });
    drop(view);
    let mut power = BootPower::new(PmuBootClock::host(&mut words).expect("host memory holds it"));
    power.limit_psram_supply_current(CurrentLimit::Limited);
    power.set_psram_supply_level(PsramSupplyLevel {
        dref: U32::constant::<9>(),
        mul: U32::constant::<2>(),
    });
    power.enable_psram_supply_detector();
    drop(power);
    let view = PmuBootClock::host(&mut words).expect("host memory holds it");
    let ldo = view.read_ext_ldo_ctrl();
    assert!(ldo.ext_cur_lim());
    assert!(!ldo.ext_ldo_tie_high());
    assert!(ldo.ext_ldo_en_vdet());
    assert_eq!(ldo.ext_ldo_dref(), U32::constant::<9>());
    assert_eq!(ldo.ext_ldo_mul(), U32::constant::<2>());
    assert!(!view.read_psram_cfg().psram_xpd());
    drop(view);
    let mut power = BootPower::new(PmuBootClock::host(&mut words).expect("host memory holds it"));
    power.power_psram_supply();
    power.limit_psram_supply_current(CurrentLimit::Unlimited);
    drop(power);
    let view = PmuBootClock::host(&mut words).expect("host memory holds it");
    assert!(view.read_psram_cfg().psram_xpd());
    assert!(!view.read_ext_ldo_ctrl().ext_cur_lim());
}

#[test]
fn a_supply_s_voltage_is_the_vendor_s_formula_on_both_sides_of_its_knee() {
    // SOURCE: ESP-IDF 4d80c1b2 `ldo_ll.h:61-94`, by hand: vref in twentieths of a volt,
    // times (4 + mul) / 4.
    for (dref, mul, microvolts) in [
        (0, 0, 500_000),
        (8, 0, 900_000),
        (9, 0, 1_000_000),
        (15, 0, 1_600_000),
        (1, 1, 687_500),
        (7, 4, 1_700_000),
        (6, 5, 1_800_000),
        (15, 7, 4_400_000),
    ] {
        let level = PsramSupplyLevel {
            dref: U32::new(dref).unwrap(),
            mul: U32::new(mul).unwrap(),
        };
        assert_eq!(level.voltage().get(), microvolts, "{dref} {mul}");
    }
}
