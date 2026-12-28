use std::vec::Vec;

use super::{AnalogI2cPowerAccess, complete_open_i2c_power, prepare_open_i2c_pre_delay};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    SetRfCircuitPower(bool),
    SetBbI2cPowerTie(bool),
}

#[derive(Default)]
struct FakePmu {
    operations: Vec<Operation>,
}

impl AnalogI2cPowerAccess for FakePmu {
    fn power_on_rf_circuits(&mut self) {
        self.operations.push(Operation::SetRfCircuitPower(true));
    }

    fn power_off_rf_circuits(&mut self) {
        self.operations.push(Operation::SetRfCircuitPower(false));
    }

    fn tie_bb_i2c_power(&mut self) {
        self.operations.push(Operation::SetBbI2cPowerTie(true));
    }

    fn release_bb_i2c_power(&mut self) {
        self.operations.push(Operation::SetBbI2cPowerTie(false));
    }
}

#[test]
fn pre_delay_retains_both_blob_operations() {
    let mut pmu = FakePmu::default();
    prepare_open_i2c_pre_delay(&mut pmu);
    assert_eq!(
        pmu.operations,
        [
            Operation::SetRfCircuitPower(false),
            Operation::SetBbI2cPowerTie(false),
        ]
    );
}

#[test]
fn the_power_powers_the_rf_circuits_then_sets_the_tie_and_nothing_else() {
    let mut pmu = FakePmu::default();
    complete_open_i2c_power(&mut pmu);
    assert_eq!(
        pmu.operations,
        [
            Operation::SetRfCircuitPower(true),
            Operation::SetBbI2cPowerTie(true),
        ]
    );
}
