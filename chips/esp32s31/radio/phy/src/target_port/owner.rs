//! The owner's operations on the target: registration, close, wake, the
//! channel and a tracking pass, each lent the radio domain and taking the
//! view of RF its life is in and giving the next; and the take-down, which
//! takes the handle from any state.
//!
//! An operation is a plain `async fn`. Its failure gives no view: the
//! handle is the owner's again, and its two calls are [`take_down`] or
//! [`register`], which takes the PHY down first. Letting
//! an operation's future go ends its borrows the same way; the take-down is
//! made for that end too, and a stand run checks it, but no product path
//! lets an operation on hardware go.

use oer_chips_esp32s31_hal::radio::domain::{Owed, RadioDomain};
use oer_chips_esp32s31_hal::radio::ieee80211::channel::RadioChannelHal;
use oer_chips_esp32s31_hal::radio::phy::temperature::TemperaturePowerError;

use super::domain::{PhyRegisterFailed, register_state};
use super::*;
use crate::owner::{
    ChipPhy, PhyHandle, PhyPlace, PhyStateRight, RfClosed, RfOpen, TakeDownWrites, Written,
};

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
    /// What the take-down of a touched handle, made first, wrote.
    pub taken_down: TakeDownWrites,
}

/// A registration that did not complete: its cause. No view is left; the
/// handle's two calls are the take-down or a registration again.
#[derive(Debug)]
pub struct RegistrationFailure {
    /// The registration's failure.
    pub failure: PhyRegisterFailed,
    /// What the take-down of a touched handle, made first, wrote.
    pub taken_down: TakeDownWrites,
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
/// It is lent the handle and nothing more of the PHY, and is valid from any
/// state. On a handle touched since its fill (registered before, failed,
/// or an operation let go) it first takes the PHY down as [`take_down`]
/// does: the restore obligations, the close's edges, TSENS and the
/// modules, then a new state. That costs the take-down's writes and a
/// whole registration's calibration; on a handle not touched it costs
/// nothing. Then the handle is marked touched, `PHY` is held by its right,
/// then `PHY_CALIBRATION`; none of this can refuse, so the call is the
/// acceptance point. The registration runs over the handle's state;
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
    platform: &mut P,
    config: PhyRegisterConfig,
    observer: O,
) -> Result<Registered<'h, 's>, RegistrationFailure> {
    let taken_down = phy.renew(|right| take_down_hardware::<D>(timer, radio, right));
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
                taken_down,
            })
        }
        Err(failure) => Err(RegistrationFailure {
            failure,
            taken_down,
        }),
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
                .map(|()| {
                    // SOURCE: linked IDF override releases TSENS and the last
                    // peripheral SAR-I2C reference after phy_close_rf.
                    oer_chips_esp32s31_hal::radio::phy::temperature::release(&mut registers);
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
/// the rest goes on. It leaves the handle as the fill did (`renew`), then
/// empties the place: after it the PHY is as the fill found it.
pub fn take_down<'s, D: PhyShortDelay>(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter),
    radio: &mut RadioDomain,
    mut phy: PhyHandle<'s, ChipPhy>,
) -> TakenDown<'s> {
    let writes = phy.renew(|right| take_down_hardware::<D>(timer, radio, right));
    TakenDown {
        place: phy.into_place(),
        writes,
    }
}

/// The take-down's hardware, of a touched handle, in the reverse of the
/// set-up's order:
///
/// 1. the PHY's module is held (a no-op where an operation left it held),
///    so the PHY's registers are clocked for the writes;
/// 2. the grant-protect request is withdrawn and what the restore slot
///    owed is written back, through the HAL's atoms and, for the Bluetooth
///    TX-power control, its analog registers;
/// 3. the close's edges (`phy_close_rf`), each of them;
/// 4. TSENS and the SAR-I2C reference are released where they are held;
/// 5. the calibration's and the PHY's modules are released.
fn take_down_hardware<D: PhyShortDelay>(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter + ?Sized),
    radio: &mut RadioDomain,
    right: &mut PhyStateRight<ChipPhy>,
) -> TakeDownWrites {
    radio.enable_phy_clocks(right);
    let owed = radio.end_phy_obligations(right);
    let mut registers = radio.phy_hardware(right);
    let bluetooth_restore = write_back(timer, &mut registers, owed);
    let mut close_control = Written::Made;
    for operation in crate::lifecycle::PHY_RF_CLOSE_OPERATIONS {
        if radio_lifecycle::execute_rf_close_step::<D, _>(timer, &mut registers, operation).is_err()
        {
            close_control = Written::Missed;
        }
    }
    oer_chips_esp32s31_hal::radio::phy::temperature::release(&mut registers);
    radio.release_calibration_clocks(right);
    radio.release_phy_clocks(right);
    TakeDownWrites {
        close_control,
        bluetooth_restore,
    }
}

/// The HAL's atoms for what the restore slot owed.
struct HalWriteBack<'a, T: ?Sized, R> {
    timer: &'a T,
    registers: &'a mut R,
}

impl<T, R> crate::owner::WriteBackPort for HalWriteBack<'_, T, R>
where
    T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter + ?Sized,
    R: SharedPhyAccess,
{
    type Error = PhyTargetPortError;
    fn txdc(&mut self, fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxDcPwdetFields) {
        oer_chips_esp32s31_hal::radio::phy::baseband::write_back_txdc_power_detector(
            self.registers,
            fields,
        );
    }
    fn txiq(
        &mut self,
        fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxIqToneControlFields,
    ) {
        oer_chips_esp32s31_hal::radio::phy::baseband::write_back_txiq_tone_control(
            self.registers,
            fields,
        );
    }
    fn rx_dco(&mut self, field: oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField) {
        oer_chips_esp32s31_hal::radio::phy::rx_dco::write_back_control(self.registers, field);
    }
    fn read(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
    ) -> Result<u8, PhyTargetPortError> {
        read_i2c_direct(self.timer, self.registers, register.address())
    }
    fn write(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), PhyTargetPortError> {
        write_i2c_direct(self.timer, self.registers, register.address(), value)
    }
}

/// Write back what the restore slot owed through the HAL's atoms.
fn write_back(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter + ?Sized),
    registers: &mut impl SharedPhyAccess,
    owed: Owed,
) -> Written {
    crate::owner::write_back(&mut HalWriteBack { timer, registers }, owed)
}
