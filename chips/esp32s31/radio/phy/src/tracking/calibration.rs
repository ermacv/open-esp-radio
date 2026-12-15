//! The calibration tracking's values: how it fails. Its program is `target_port::tracking`.
//!
//! The current S31 vendor graph has one RX reference and one shared TX
//! reference; each branch is bracketed by a grant-protect request, as
//! `phy_cal_param_track` does.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyCalibrationTrackingFailure {
    /// A force test of the PBUS clear ran out; the record keeps which.
    PbusClearTimedOut,
    /// The D-code; the record keeps [`crate::record::WaitSite::TrackingDcode`].
    Dcode(crate::fault::PhyFault),
    /// The RX gain's recalibration; the record keeps the site (see
    /// [`crate::rx::gain`]).
    RxGain(crate::fault::PhyFault),
    Channel(crate::channel::PhyChipChannelFailure),
    /// The TX DC through the power detector; the record keeps
    /// [`crate::record::WaitSite::TxDcPowerDetector`] or its search's.
    TxDcPwdet(crate::fault::PhyFault),
}

/// A level that cannot fail ends no pass.
impl From<core::convert::Infallible> for PhyCalibrationTrackingFailure {
    fn from(never: core::convert::Infallible) -> Self {
        match never {}
    }
}
