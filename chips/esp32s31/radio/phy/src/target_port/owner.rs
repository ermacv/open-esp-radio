//! The owner's operations on the target: registration, close, wake, the
//! channel and a tracking pass, each lent the radio domain and the handle
//! of the PHY's place, each taking the proof of RF its life is in and
//! giving the next.
//!
//! An operation is a plain `async fn`. Letting its future go ends its
//! borrows: the domain and the handle are the owner's at once, and the
//! proof it took is gone with it ([`crate::owner`]).

use oer_chips_esp32s31_hal::radio::domain::RadioDomain;
use oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal;

use super::domain::{PhyRegisterFailed, register_state};
use super::*;
use crate::owner::{ChipPhy, PhyHandle, RfClosed, RfCold, RfOpen, Vacate};

/// A completed registration: RF open, and what the registration produced.
#[must_use = "RF stays open until a close takes this proof"]
pub struct Registered {
    /// RF is open.
    pub open: RfOpen<ChipPhy>,
    /// The calibration cache the registration made, when it made one.
    pub calibration_cache: Option<PhyCalibrationCache>,
    /// The registration's outcome.
    pub outcome: PhyRegisterOutcome,
    /// The port's counters.
    pub counters: PhyTargetPortCounters,
}

/// A registration that did not complete: the PHY module's clocks were
/// released after it, the proof is gone, and the right to empty the place
/// is left.
#[derive(Debug)]
pub struct RegistrationFailure {
    /// The registration's failure.
    pub failure: PhyRegisterFailed,
    /// The right to empty the place.
    pub vacate: Vacate<ChipPhy>,
}

/// A close that did not complete.
#[derive(Debug)]
pub enum CloseFailure {
    /// The temperature observation before the first RF edge failed and
    /// left TSENS as the wake set it: RF is still open, and its proof comes
    /// back.
    StillOpen(RfOpen<ChipPhy>, PhyTargetPortError),
    /// An edge of the close failed: the proof is gone, and the right to
    /// empty the place is left, with the PHY module's clocks still held.
    Failed(PhyTargetPortError, Vacate<ChipPhy>),
}

/// A wake that did not complete: its cause, and the right to empty the
/// place, with the PHY module's clocks still held.
#[derive(Debug)]
pub struct WakeFailure {
    /// Why.
    pub error: PhyTargetPortError,
    /// The right to empty the place.
    pub vacate: Vacate<ChipPhy>,
}

/// A tracking pass that did not complete: its cause, and the right to
/// empty the place.
#[derive(Debug)]
pub struct TrackingFailure {
    /// Why.
    pub error: TargetPhyParamTrackingError,
    /// The right to empty the place.
    pub vacate: Vacate<ChipPhy>,
}

/// A channel selection or switch that did not complete: its cause, and the
/// right to empty the place.
#[derive(Debug)]
pub struct ChannelFailure {
    /// Why.
    pub error: PhyTargetPortError,
    /// The right to empty the place.
    pub vacate: Vacate<ChipPhy>,
}

/// Register the PHY in the handle's place: the calibrating first
/// `esp_phy_enable`.
///
/// `PHY` is enabled from `RfCold`'s clocks, then `PHY_CALIBRATION`,
/// borrowing `PHY`'s hold; neither can refuse, so taking `RfCold` is the
/// acceptance point. The registration then runs over the handle's state;
/// `PHY_CALIBRATION` is released after it whatever its outcome, and `PHY`
/// stays held while RF is open, or is released after a failure.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register<P, D: PhyShortDelay, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    phy: &mut PhyHandle<'_, ChipPhy>,
    cold: RfCold<ChipPhy>,
    platform: &mut P,
    config: PhyRegisterConfig,
    observer: O,
) -> Result<Registered, RegistrationFailure> {
    let mut held = radio.enable_phy_clocks(cold.into_module());
    let calibration = radio.enable_calibration_clocks(&mut held);
    let result = register_state::<P, _, D, O>(
        timer,
        platform,
        &mut radio.phy_hardware(),
        phy.state_mut(),
        config,
        observer,
    )
    .await;
    radio.release_calibration_clocks(calibration);
    match result {
        Ok(registration) => {
            registration.witness.spend();
            Ok(Registered {
                open: RfOpen::held(held),
                calibration_cache: registration.calibration_cache,
                outcome: registration.outcome,
                counters: registration.counters,
            })
        }
        Err(failure) => Err(RegistrationFailure {
            failure,
            vacate: Vacate::free(radio.release_phy_clocks(held)),
        }),
    }
}

/// Close RF: the last `esp_phy_disable`. The temperature preflight and
/// `phy_close_rf` run, the temperature sensor powers down (`phy_xpd_tsens`)
/// and `PHY` is released. The registration stays, for [`wake`].
///
/// The acceptance point is the first RF edge: the temperature observation
/// before it changes nothing of what `RfOpen` says, and its recoverable
/// failure gives the proof back.
pub async fn close<P, D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    phy: &mut PhyHandle<'_, ChipPhy>,
    open: RfOpen<ChipPhy>,
    platform: &mut P,
) -> Result<RfClosed<ChipPhy>, CloseFailure> {
    let closed = {
        let mut registers = radio.phy_hardware();
        let observed = radio_lifecycle::observe_temperature_with_hal::<P, D>(
            timer,
            platform,
            &mut registers,
            phy.state_mut(),
        )
        .await;
        match observed {
            Ok(()) => radio_lifecycle::execute_rf_close_with_hal::<D, _>(timer, &mut registers)
                .and_then(|()| {
                    // SOURCE: linked IDF override releases TSENS and the last
                    // peripheral SAR-I2C reference after phy_close_rf.
                    oer_chips_esp32s31_hal::radio::phy::temperature::release(&mut registers)
                        .map_err(|_| PhyTargetPortError::HardwareInvariant)
                })
                .map_err(PhyRfCloseTemperatureFailure::HardwareAmbiguous),
            Err(failure) => Err(failure),
        }
    };
    match closed {
        Ok(()) => Ok(RfClosed::free(radio.release_phy_clocks(open.into_module()))),
        Err(PhyRfCloseTemperatureFailure::Recoverable(error)) => {
            Err(CloseFailure::StillOpen(open, error))
        }
        Err(PhyRfCloseTemperatureFailure::HardwareAmbiguous(error)) => {
            Err(CloseFailure::Failed(error, open.fail()))
        }
    }
}

/// Wake RF from the retained registration: a later first
/// `esp_phy_enable`. `PHY` is enabled from `RfClosed`'s clocks, then
/// `PHY_CALIBRATION`, borrowing it; `phy_wakeup_init` restores the
/// registration without calibration and `PHY_CALIBRATION` is released,
/// whatever the wake's outcome. The owner asks [`crate::owner::tracking_due`]
/// after it.
pub async fn wake<D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    phy: &mut PhyHandle<'_, ChipPhy>,
    closed: RfClosed<ChipPhy>,
) -> Result<RfOpen<ChipPhy>, WakeFailure> {
    let state = phy.state(&closed);
    let mut held = radio.enable_phy_clocks(closed.into_module());
    let calibration = radio.enable_calibration_clocks(&mut held);
    let woken =
        radio_lifecycle::execute_rf_wake_with_hal::<D>(timer, &mut radio.phy_hardware(), state)
            .await;
    radio.release_calibration_clocks(calibration);
    match woken {
        Ok(()) => Ok(RfOpen::held(held)),
        Err(error) => Err(WakeFailure {
            error,
            vacate: Vacate::held(held),
        }),
    }
}

/// Select the Wi-Fi channel: `phy_chip_set_chan`, over the channel
/// operation's registers.
pub async fn select_channel<D: PhyShortDelay, P, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    channel_or_frequency: u16,
    cbw: u8,
    channel: &mut RadioChannelHal<'_, P>,
    phy: &mut PhyHandle<'_, ChipPhy>,
    open: RfOpen<ChipPhy>,
    observer: &mut O,
) -> Result<RfOpen<ChipPhy>, ChannelFailure> {
    match select_phy_channel_with_hal::<D, _, _>(
        timer,
        phy.state_mut(),
        channel_or_frequency,
        cbw,
        channel,
        observer,
    )
    .await
    {
        Ok(()) => Ok(open),
        Err(error) => Err(ChannelFailure {
            error,
            vacate: open.fail(),
        }),
    }
}

/// Switch the Wi-Fi channel with the MAC's restart around it.
pub async fn switch_channel<D: PhyShortDelay, P, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    channel_or_frequency: u16,
    cbw: u8,
    channel: &mut RadioChannelHal<'_, P>,
    phy: &mut PhyHandle<'_, ChipPhy>,
    open: RfOpen<ChipPhy>,
    observer: &mut O,
) -> Result<RfOpen<ChipPhy>, ChannelFailure> {
    match switch_phy_channel_with_hal_and_mac_restart::<D, _, _>(
        timer,
        phy.state_mut(),
        channel_or_frequency,
        cbw,
        channel,
        observer,
    )
    .await
    {
        Ok(()) => Ok(open),
        Err(error) => Err(ChannelFailure {
            error,
            vacate: open.fail(),
        }),
    }
}

/// Run one tracking pass with the protocols running, as the vendor's
/// `phy_param_track_tot` does under its PHY lock: the lent domain
/// serializes the radio, and the tracking graph brackets its RF-sensitive
/// regions with the grant-protect request. The pass's instant is the
/// state's last tracking.
pub async fn track<P, D: PhyShortDelay, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + oer_portable_clock::Clock
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    phy: &mut PhyHandle<'_, ChipPhy>,
    open: RfOpen<ChipPhy>,
    platform: &mut P,
    observer: O,
) -> Result<(RfOpen<ChipPhy>, PhyParamTrackingOutcome), TrackingFailure> {
    let mut tracking = PhyParamTrackingTransition::new(
        crate::tracking::parameters::PhyParamTrackingPolicy::for_registered_state(phy.state(&open)),
    );
    let result = {
        let mut loan = radio.phy_loan();
        let mut port =
            TargetPhyParamTrackingPort::<_, D, _, _>::new(platform, &mut loan, timer, observer);
        run_phy_param_tracking(&mut tracking, phy.state_mut(), &mut port)
            .await
            .map_err(TargetPhyParamTrackingError::Run)
    };
    match result {
        Ok(outcome) => {
            phy.state_mut()
                .mark_tracked(oer_portable_clock::Clock::now(timer));
            Ok((open, outcome))
        }
        Err(error) => Err(TrackingFailure {
            error,
            vacate: open.fail(),
        }),
    }
}

/// Enable the Wi-Fi baseband receive path: the vendor `phy_wifi_enable_set`
/// with `true`, which ESP-IDF's `enable_phy_with_wifi_rx` runs after the PHY
/// is enabled.
pub fn enable_wifi_rx(radio: &mut RadioDomain, _open: &RfOpen<ChipPhy>) {
    radio.enable_wifi_rx();
}

/// Disable the Wi-Fi baseband receive path: `phy_wifi_enable_set` with
/// `false`, before Wi-Fi leaves the PHY.
pub fn disable_wifi_rx(radio: &mut RadioDomain, _open: &RfOpen<ChipPhy>) {
    radio.disable_wifi_rx();
}
