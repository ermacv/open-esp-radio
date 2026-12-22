use std::vec::Vec;

use super::*;

#[derive(Debug, Eq, PartialEq)]
enum Operation {
    Initialization,
    Calibration,
}

#[derive(Default)]
struct FakePlatform {
    operations: Vec<Operation>,
}

impl PhyPowerDetectorPlatformControl for FakePlatform {
    fn select_power_detector_initialization_mode(&mut self) {
        self.operations.push(Operation::Initialization);
    }

    fn select_power_detector_calibration_mode(&mut self) {
        self.operations.push(Operation::Calibration);
    }
}

#[test]
fn public_api_exposes_only_rom_evidenced_encodings() {
    let mut platform = FakePlatform::default();
    select_initialization_mode(&mut platform);
    select_enabled_mode(&mut platform);
    select_calibration_mode(&mut platform);
    assert_eq!(
        platform.operations,
        [
            Operation::Initialization,
            Operation::Initialization,
            Operation::Calibration,
        ]
    );
}

#[test]
fn each_circuit_mode_is_one_fresh_read_of_its_field() {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR: mode four for initialization,
    // two for TX-calibration debug.
    use oer_portable_values_bounded::bits::U32;

    use crate::{
        phy_blocks_mut,
        radio::phy::on_journal::{quiet, same_accesses},
    };
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                hardware.select_power_detector_initialization_mode();
                hardware.select_power_detector_calibration_mode();
            },
            |hardware| {
                let aon = &mut phy_blocks_mut(hardware).lp_aon_clkrst;
                aon.modify_rtc_sar2_pwdet_cct(|w| {
                    w.set_rtc_sar2_pwdet_cct(U32::constant::<4>());
                });
                aon.modify_rtc_sar2_pwdet_cct(|w| {
                    w.set_rtc_sar2_pwdet_cct(U32::constant::<2>());
                });
            },
        );
    }
}
