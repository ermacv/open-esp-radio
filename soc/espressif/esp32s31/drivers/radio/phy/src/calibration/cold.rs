//! What the cold calibration measured, kept for the wake and the
//! diagnostic snapshot. The procedure that measures it is
//! `target_port::rf_init`.

use crate::analog::{crystal_duty::CrystalDuties, i2c::PhyRfInitParameterSnapshot};

/// What the cold calibration measured and the wake and the diagnostic
/// snapshot read: the RC calibration, the I2C command memory's parameter
/// 0x18e and the three crystal duties. `rf_init` writes them into the
/// state's place when it ends done; every registration first writes
/// [`ColdResults::UNMEASURED`] there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColdResults {
    parameter: PhyRfInitParameterSnapshot,
    xtal_duty: CrystalDuties,
}

impl ColdResults {
    /// The place's value before its registration's cold calibration: the
    /// vendor's initial data (all zero).
    pub(crate) const UNMEASURED: Self = Self {
        parameter: PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::UNMEASURED,
            crate::analog::i2c::ChargePumpByte::ZERO,
        ),
        xtal_duty: CrystalDuties::ZERO,
    };

    /// Results made of their parts: the parameters and the initial duty
    /// with the low and high passes' best candidates.
    pub(crate) const fn new(
        parameter: PhyRfInitParameterSnapshot,
        xtal_duty: CrystalDuties,
    ) -> Self {
        Self {
            parameter,
            xtal_duty,
        }
    }

    /// The parameters the wake's I2C and frequency children take.
    pub const fn parameter(&self) -> PhyRfInitParameterSnapshot {
        self.parameter
    }

    /// The initial duty and the low and high passes' best candidates.
    pub const fn xtal_duty(&self) -> CrystalDuties {
        self.xtal_duty
    }
}
