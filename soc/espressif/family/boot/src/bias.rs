//! Where the bias reference's code comes from, as the boot reports it. The reference is each
//! chip's driver's (on the S31, `oer-soc-espressif-esp32s31-drivers-bias-reference`).

/// The code that the bias reference has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BiasTaken {
    /// The one that the chip's maker measured, forced.
    Maker {
        /// The code.
        code: u8,
    },
    /// The one that the reference's own calibration came to: this chip carries none.
    Own {
        /// The code.
        code: u8,
        /// How many calibrations this start made: none where the one of the power-on stood.
        calibrations: u8,
    },
}
