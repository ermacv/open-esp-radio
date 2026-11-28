//! The owner's operations on the target: registration, close, wake, the
//! channel and a tracking pass, each lent the radio domain and taking the
//! view of RF its life is in and giving the next; and the take-down, which
//! takes the handle from any state.
//!
//! An operation is a plain `async fn`. Its failure gives no view: the
//! handle is the owner's again, and its one call is [`take_down`]. Letting
//! an operation's future go ends its borrows the same way; the take-down is
//! made for that end too, and a stand run checks it, but no product path
//! lets an operation on hardware go.

use oer_chips_esp32s31_hal::radio::domain::{AnalogRestore, RadioDomain};
use oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal;
use oer_chips_esp32s31_hal::radio::phy::temperature::TemperaturePowerError;

use super::domain::{PhyRegisterFailed, register_state};
use super::*;
use crate::owner::{ChipPhy, Hardware, PhyHandle, PhyPlace, RfClosed, RfCold, RfOpen};

/// A completed registration: the view that RF is open, and what the
/// registration produced.
#[must_use = "RF stays open until a close takes this view or the take-down"]
pub struct Registered<'h, 's> {
    /// RF is open.
    pub open: RfOpen<'h, 's, ChipPhy>,
    /// The calibration cache the registration made, when it made one.
    pub calibration_cache: Option<PhyCalibrationCache>,
    /// The registration's outcome.
    pub outcome: PhyRegisterOutcome,
    /// The port's counters.
    pub counters: PhyTargetPortCounters,
}

/// A registration that did not complete: its cause. No view is left; the
/// handle's one call is the take-down.
#[derive(Debug)]
pub struct RegistrationFailure {
    /// The registration's failure.
    pub failure: PhyRegisterFailed,
}

/// A close that did not complete, the temperature observation before its
/// first edge among it: its cause. No view is left.
#[derive(Debug)]
pub struct CloseFailure {
    /// Why.
    pub error: PhyTargetPortError,
}

/// A wake that did not complete: its cause. No view is left.
#[derive(Debug)]
pub struct WakeFailure {
    /// Why.
    pub error: PhyTargetPortError,
}

/// A tracking pass that did not complete: its cause. No view is left.
#[derive(Debug)]
pub struct TrackingFailure {
    /// Why.
    pub error: TargetPhyParamTrackingError,
}

/// A channel selection or switch that did not complete: its cause. No view
/// is left.
#[derive(Debug)]
pub struct ChannelFailure {
    /// Why.
    pub error: PhyTargetPortError,
}

/// Register the PHY in the handle's place: the calibrating first
/// `esp_phy_enable`.
///
/// The handle is marked touched, then `PHY` is held by its right, then
/// `PHY_CALIBRATION`; neither can refuse, so taking `RfCold` is the
/// acceptance point. The registration then runs over the handle's state;
/// `PHY_CALIBRATION` is released after it whatever its outcome, and `PHY`
/// stays held while RF is open, or until the take-down after a failure.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register<'h, 's, P, D: PhyShortDelay, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    phy: &'h mut PhyHandle<'s, ChipPhy>,
    cold: RfCold<ChipPhy>,
    platform: &mut P,
    config: PhyRegisterConfig,
    observer: O,
) -> Result<Registered<'h, 's>, RegistrationFailure> {
    cold.spend();
    phy.touch();
    let (state, right) = phy.parts();
    radio.enable_phy_clocks(right);
    radio.enable_calibration_clocks(right);
    let result = register_state::<P, _, D, O>(
        timer,
        platform,
        &mut radio.phy_hardware(right),
        state,
        config,
        observer,
    )
    .await;
    radio.release_calibration_clocks(phy.right_mut());
    match result {
        Ok(registration) => {
            registration.witness.spend();
            Ok(Registered {
                open: RfOpen::of(phy),
                calibration_cache: registration.calibration_cache,
                outcome: registration.outcome,
                counters: registration.counters,
            })
        }
        Err(failure) => Err(RegistrationFailure { failure }),
    }
}

/// Close RF: the last `esp_phy_disable`. The temperature preflight and
/// `phy_close_rf` run, the temperature sensor powers down (`phy_xpd_tsens`)
/// and `PHY` is released. The registration stays, for [`wake`].
///
/// The acceptance point is the view taken: a failure of the temperature
/// observation before the first edge, like any other, leaves the handle to
/// the take-down.
pub async fn close<'h, 's, P, D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    open: RfOpen<'h, 's, ChipPhy>,
    platform: &mut P,
) -> Result<RfClosed<'h, 's, ChipPhy>, CloseFailure> {
    let phy = open.into_handle();
    let closed = {
        let (state, right) = phy.parts();
        let mut registers = radio.phy_hardware(right);
        let observed = radio_lifecycle::observe_temperature_with_hal::<P, D>(
            timer,
            platform,
            &mut registers,
            state,
        )
        .await;
        match observed {
            Ok(()) => radio_lifecycle::execute_rf_close_with_hal::<D, _>(timer, &mut registers)
                .and_then(|()| {
                    // SOURCE: linked IDF override releases TSENS and the last
                    // peripheral SAR-I2C reference after phy_close_rf.
                    oer_chips_esp32s31_hal::radio::phy::temperature::release(&mut registers)
                        .map_err(|_| PhyTargetPortError::HardwareInvariant)
                }),
            Err(
                PhyRfCloseTemperatureFailure::Recoverable(error)
                | PhyRfCloseTemperatureFailure::HardwareAmbiguous(error),
            ) => Err(error),
        }
    };
    match closed {
        Ok(()) => {
            radio.release_phy_clocks(phy.right_mut());
            Ok(RfClosed::of(phy))
        }
        Err(error) => Err(CloseFailure { error }),
    }
}

/// Wake RF from the retained registration: a later first
/// `esp_phy_enable`. `PHY` is held by the handle's right, then
/// `PHY_CALIBRATION`; `phy_wakeup_init` restores the registration without
/// calibration and `PHY_CALIBRATION` is released, whatever the wake's
/// outcome. The owner asks [`crate::owner::tracking_due`] after it.
pub async fn wake<'h, 's, D: PhyShortDelay>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    closed: RfClosed<'h, 's, ChipPhy>,
) -> Result<RfOpen<'h, 's, ChipPhy>, WakeFailure> {
    let phy = closed.into_handle();
    let (state, right) = phy.parts();
    radio.enable_phy_clocks(right);
    radio.enable_calibration_clocks(right);
    let woken = radio_lifecycle::execute_rf_wake_with_hal::<D>(
        timer,
        &mut radio.phy_hardware(right),
        state,
    )
    .await;
    radio.release_calibration_clocks(phy.right_mut());
    match woken {
        Ok(()) => Ok(RfOpen::of(phy)),
        Err(error) => Err(WakeFailure { error }),
    }
}

/// Select the Wi-Fi channel: `phy_chip_set_chan`, over the channel
/// operation's registers.
pub async fn select_channel<'h, 's, D: PhyShortDelay, P, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    channel_or_frequency: u16,
    cbw: u8,
    channel: &mut RadioChannelHal<'_, P>,
    open: RfOpen<'h, 's, ChipPhy>,
    observer: &mut O,
) -> Result<RfOpen<'h, 's, ChipPhy>, ChannelFailure> {
    let phy = open.into_handle();
    match select_phy_channel_with_hal::<D, _, _>(
        timer,
        phy.parts().0,
        channel_or_frequency,
        cbw,
        channel,
        observer,
    )
    .await
    {
        Ok(()) => Ok(RfOpen::of(phy)),
        Err(error) => Err(ChannelFailure { error }),
    }
}

/// Switch the Wi-Fi channel with the MAC's restart around it.
pub async fn switch_channel<'h, 's, D: PhyShortDelay, P, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
     ),
    channel_or_frequency: u16,
    cbw: u8,
    channel: &mut RadioChannelHal<'_, P>,
    open: RfOpen<'h, 's, ChipPhy>,
    observer: &mut O,
) -> Result<RfOpen<'h, 's, ChipPhy>, ChannelFailure> {
    let phy = open.into_handle();
    match switch_phy_channel_with_hal_and_mac_restart::<D, _, _>(
        timer,
        phy.parts().0,
        channel_or_frequency,
        cbw,
        channel,
        observer,
    )
    .await
    {
        Ok(()) => Ok(RfOpen::of(phy)),
        Err(error) => Err(ChannelFailure { error }),
    }
}

/// Run one tracking pass with the protocols running, as the vendor's
/// `phy_param_track_tot` does under its PHY lock: the lent domain
/// serializes the radio, and the tracking graph brackets its RF-sensitive
/// regions with the grant-protect request. The pass's instant is the
/// state's last tracking.
pub async fn track<'h, 's, P, D: PhyShortDelay, O: PhyTargetObserver>(
    timer: &(
         impl oer_portable_cooperate::CooperativeTimer
         + oer_portable_settle::SettleCounter
         + oer_portable_clock::Clock
         + crate::executor::wait::WaitTally
     ),
    radio: &mut RadioDomain,
    open: RfOpen<'h, 's, ChipPhy>,
    platform: &mut P,
    observer: O,
) -> Result<(RfOpen<'h, 's, ChipPhy>, PhyParamTrackingOutcome), TrackingFailure> {
    let mut tracking = PhyParamTrackingTransition::new(
        crate::tracking::parameters::PhyParamTrackingPolicy::for_registered_state(open.state()),
    );
    let phy = open.into_handle();
    let result = {
        let (state, right) = phy.parts();
        let mut loan = radio.phy_loan(right);
        let mut port =
            TargetPhyParamTrackingPort::<_, D, _, _>::new(platform, &mut loan, timer, observer);
        run_phy_param_tracking(&mut tracking, state, &mut port)
            .await
            .map_err(TargetPhyParamTrackingError::Run)
    };
    match result {
        Ok(outcome) => {
            phy.parts()
                .0
                .mark_tracked(oer_portable_clock::Clock::now(timer));
            Ok((RfOpen::of(phy), outcome))
        }
        Err(error) => Err(TrackingFailure { error }),
    }
}

/// Enable the Wi-Fi baseband receive path: the vendor `phy_wifi_enable_set`
/// with `true`, which ESP-IDF's `enable_phy_with_wifi_rx` runs after the PHY
/// is enabled.
pub fn enable_wifi_rx(radio: &mut RadioDomain, _open: &RfOpen<'_, '_, ChipPhy>) {
    radio.enable_wifi_rx();
}

/// Disable the Wi-Fi baseband receive path: `phy_wifi_enable_set` with
/// `false`, before Wi-Fi leaves the PHY.
pub fn disable_wifi_rx(radio: &mut RadioDomain, _open: &RfOpen<'_, '_, ChipPhy>) {
    radio.disable_wifi_rx();
}

/// A bounded analog write of the take-down: made, or missed its bound and
/// recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Written {
    /// Not needed from the state the take-down found.
    NotNeeded,
    /// Made.
    Made,
    /// Its bound passed: the take-down went on.
    Missed,
}

/// What the take-down's bounded analog writes did: its diagnostic beside
/// the emptied place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TakeDownWrites {
    /// The close's write of the RF close control.
    pub close_control: Written,
    /// The Bluetooth TX-power control's restore.
    pub bluetooth_restore: Written,
    /// TSENS and the SAR-I2C reference.
    pub temperature: Temperature,
}

/// What the take-down's release of TSENS found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Temperature {
    /// Held, and released.
    Released,
    /// Not held: a close had released it.
    NotHeld,
    /// The HAL refused the release: its state is not one the take-down's
    /// earlier steps leave (an obligation still pending), recorded.
    Refused,
}

/// The emptied place, with what the take-down's analog writes did.
#[must_use = "the place is the owner's to fill again, or its right for the reunion"]
pub struct TakenDown<'s> {
    /// The place, empty.
    pub place: PhyPlace<'s, ChipPhy>,
    /// The bounded analog writes.
    pub writes: TakeDownWrites,
}

/// Take the PHY down from any state: after a failure, after an operation
/// let go, or at the owner's ordinary end from RF open or closed. A plain
/// function with no wait beyond the bounded settles of its writes; it
/// cannot refuse, and an analog write that misses its bound is recorded and
/// the rest goes on. After it the PHY is as the fill found it.
///
/// From a place never touched it writes nothing. Otherwise, in order:
///
/// 1. the PHY's module is held (a no-op where an operation left it held),
///    so the PHY's registers are clocked for the writes;
/// 2. every calibration's restore obligation is written back, the
///    Bluetooth TX-power control's by its analog writes, and the
///    grant-protect request is withdrawn, so the close's edges run over
///    restored fields;
/// 3. the close's edges (`phy_close_rf`), each of them;
/// 4. TSENS and the SAR-I2C reference are released where they are held;
/// 5. the calibration's and the PHY's modules are released;
/// 6. the place is emptied.
pub fn take_down<'s, D: PhyShortDelay>(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter),
    radio: &mut RadioDomain,
    mut phy: PhyHandle<'s, ChipPhy>,
) -> TakenDown<'s> {
    let writes = match phy.hardware() {
        Hardware::Untouched => TakeDownWrites {
            close_control: Written::NotNeeded,
            bluetooth_restore: Written::NotNeeded,
            temperature: Temperature::NotHeld,
        },
        Hardware::Touched => {
            let right = phy.right_mut();
            radio.enable_phy_clocks(right);
            let bluetooth_restore = match radio.end_phy_obligations(right) {
                AnalogRestore::None => Written::NotNeeded,
                AnalogRestore::Bluetooth => {
                    let written = restore_bluetooth_control(timer, &mut radio.phy_hardware(right));
                    if let Written::Missed = written {
                        radio.abandon_bluetooth_restore(right);
                    }
                    written
                }
            };
            let (close_control, temperature) = {
                let mut registers = radio.phy_hardware(right);
                let mut close_control = Written::Made;
                for operation in crate::lifecycle::PHY_RF_CLOSE_OPERATIONS {
                    if radio_lifecycle::execute_rf_close_step::<D, _>(
                        timer,
                        &mut registers,
                        operation,
                    )
                    .is_err()
                    {
                        close_control = Written::Missed;
                    }
                }
                let temperature = match oer_chips_esp32s31_hal::radio::phy::temperature::release(
                    &mut registers,
                ) {
                    Ok(()) => Temperature::Released,
                    // A close released it already: nothing is held.
                    Err(TemperaturePowerError::NotAcquired) => Temperature::NotHeld,
                    Err(
                        TemperaturePowerError::AlreadyAcquired
                        | TemperaturePowerError::RestorePending,
                    ) => Temperature::Refused,
                };
                (close_control, temperature)
            };
            radio.release_calibration_clocks(right);
            radio.release_phy_clocks(right);
            TakeDownWrites {
                close_control,
                bluetooth_restore,
                temperature,
            }
        }
    };
    TakenDown {
        place: phy.into_place(),
        writes,
    }
}

/// The Bluetooth TX-power control's restore: its `Restore` transaction,
/// each command's start and completion within the direct edge's bound.
fn restore_bluetooth_control(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter),
    registers: &mut impl SharedPhyAccess,
) -> Written {
    use crate::calibration::bluetooth::{PhyBluetoothI2cAction, PhyBluetoothI2cBinding};
    use crate::calibration::cold::{PhyColdI2cError, PhyColdI2cObservation};
    let mut binding = PhyBluetoothI2cBinding::new(
        oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation::Restore,
    );
    // Four registers, each read or written once with a start and an edge.
    for _ in 0..BLUETOOTH_RESTORE_EDGES {
        let advanced = match binding.action() {
            PhyBluetoothI2cAction::Complete => return Written::Made,
            PhyBluetoothI2cAction::StartCommand => {
                crate::executor::wait::poll::bounded(timer, || {
                    match binding.start_target(registers) {
                        Ok(()) => Ok(true),
                        Err(PhyColdI2cError::BusyAtStart) => Ok(false),
                        Err(error) => Err(error),
                    }
                })
            }
            PhyBluetoothI2cAction::AwaitCompletionEdge => {
                crate::executor::wait::poll::bounded(timer, || {
                    binding
                        .observe_target_edge(registers)
                        .map(|observed| matches!(observed, PhyColdI2cObservation::EdgeConsumed))
                })
            }
        };
        if !matches!(advanced, Ok(true)) {
            return Written::Missed;
        }
    }
    match binding.action() {
        PhyBluetoothI2cAction::Complete => Written::Made,
        PhyBluetoothI2cAction::StartCommand | PhyBluetoothI2cAction::AwaitCompletionEdge => {
            Written::Missed
        }
    }
}

/// The most actions of the Bluetooth TX-power control's restore: six
/// commands (two reads and four writes of its four registers), each a start
/// and an edge.
const BLUETOOTH_RESTORE_EDGES: u8 = 12;
