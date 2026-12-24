//! A caller above the HAL names every generated value its API takes through
//! the HAL alone: this crate names no PAC path.

use oer_soc_espressif_esp32s31_hal::types::{
    MacHeBeamformingReportDcm, MacHeBeamformingReportErsu, MacHeBeamformingReportProfile,
};

#[test]
fn a_beamforming_profile_takes_and_returns_the_published_names() {
    let profile = MacHeBeamformingReportProfile::from_hal_arguments(
        0,
        3,
        MacHeBeamformingReportDcm::Enabled,
        MacHeBeamformingReportErsu::Disabled,
    )
    .expect("mode zero takes the rate code as it is");
    assert_eq!(profile.dcm(), MacHeBeamformingReportDcm::Enabled);
    assert_eq!(
        profile.extended_range_single_user(),
        MacHeBeamformingReportErsu::Disabled
    );
}
