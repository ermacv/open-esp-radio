//! The RFPLL capacitor's thermal gate: when a tracking pass corrects the
//! capacitor. The correction itself is `target_port::tracking::rfpll`, its
//! search `analog::rfpll::track_cap`, its memory update
//! `analog::frequency::cap_memory`.
//!
//! Reference: `phy_rfpll_cap_track_new` of the pinned esp-phy-lib `libphy.a`
//! (`soc/espressif/esp32s31/vendor/artifacts.toml`). See the
//! [module contract](rfpll/README.md).

/// What a correction starts from: the temperature, the RFPLL's
/// reference, and the channel the frequency memory is restored to. Whether
/// it runs is the policy's ([`crate::tracking::decision::TrackingDecision`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub current_temperature:
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature,
    pub reference_temperature:
        oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Temperature,
    pub current: crate::analog::rfpll::TableFrequency,
}
