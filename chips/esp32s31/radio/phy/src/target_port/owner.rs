//! The PHY's guards on the target: the core's parts and their take-down,
//! and the owner's operations, each taking the guard of RF's state
//! its life is in.
//!
//! An operation is a plain `async fn` that takes the guard by value and
//! gives the next (`close`, `wake`) or the same back (`track`, the
//! channel); its failure, or its future let go, drops the core inside it,
//! and the core's destructor takes the PHY down. So the place that saw a
//! failure is gone, by types.

use core::mem::MaybeUninit;

use oer_chips_esp32s31_hal::radio::domain::{Owed, PhyTakeDown, RadioDomain, Written};
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;

use super::domain::{PhyRegisterFailed, register_state};
use super::{
    PhyParamTrackingOutcome, PhyRegisterOutcome, PhyRfCloseTemperatureFailure, PhyShortDelay,
    PhyState, PhyTargetObserver, PhyTargetPortCounters, PhyTargetPortError, SharedPhyAccess,
    TargetPhyParamTrackingError, radio_lifecycle, read_i2c_direct, select_phy_channel_with_hal,
    switch_phy_channel_with_hal_and_mac_restart, write_i2c_direct,
};
use crate::channel::ChannelRequest;
use crate::owner::{ChipPhy, Core, Parts, PhyStateRight};

/// The parts the PHY's registration borrows from its owner's frame for the
/// life of RF's guards: the radio's domain, the PHY's right, the state in
/// its memory and the timer. Its take-down is the core's destructor.
pub struct PhyParts<'a, T, D>
where
    T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    D: PhyShortDelay,
{
    radio: &'a mut RadioDomain,
    right: &'a mut PhyStateRight<ChipPhy>,
    state: &'a mut PhyState,
    timer: &'a T,
    _delay: core::marker::PhantomData<D>,
}

impl<T, D> Parts for PhyParts<'_, T, D>
where
    T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    D: PhyShortDelay,
{
    fn stop(&mut self) {
        let record = take_down_hardware::<D>(self.timer, self.radio, self.right);
        self.radio.record_phy_take_down(self.right, record);
    }
    fn state(&self) -> &PhyState {
        self.state
    }
    fn state_mut(&mut self) -> &mut PhyState {
        self.state
    }
}

/// The guard that RF is open, on the target.
pub type RfOpen<'a, T, D> = crate::owner::RfOpen<PhyParts<'a, T, D>>;
/// The guard that RF is closed, on the target.
pub type RfClosed<'a, T, D> = crate::owner::RfClosed<PhyParts<'a, T, D>>;

macro_rules! domain_through_the_guard {
    ($guard:ident) => {
        impl<'a, T, D> crate::owner::$guard<PhyParts<'a, T, D>>
        where
            T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
            D: PhyShortDelay,
        {
            /// The radio's domain, reached through the guard while the PHY is
            /// registered.
            pub fn radio(&mut self) -> &mut RadioDomain {
                self.0.parts().radio
            }

            /// The PHY's registers, lent by the right for one borrow: a
            /// probe's reading of what the hardware holds.
            pub fn hardware(&mut self) -> oer_chips_esp32s31_hal::radio::domain::PhyHardware<'_> {
                let parts = self.0.parts();
                parts.radio.phy_hardware(parts.right)
            }
        }
    };
}

domain_through_the_guard!(RfOpen);
domain_through_the_guard!(RfClosed);

/// A completed registration: the guard that RF is open, and what the
/// registration produced.
#[must_use = "letting the guard go takes the PHY down"]
pub struct Registered<'a, T, D>
where
    T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    D: PhyShortDelay,
{
    /// RF is open.
    pub open: RfOpen<'a, T, D>,
    /// The registration's outcome.
    pub outcome: PhyRegisterOutcome,
    /// The port's counters.
    pub counters: PhyTargetPortCounters,
    /// What the restore slot owed at the take, written back: not needed
    /// after a cold start or a take-down.
    pub restore_at_take: Written,
}

/// A registration that did not complete: its cause. The PHY is down; the
/// parts rest in the owner's frame again.
#[derive(Debug)]
pub struct RegistrationFailure {
    /// The registration's failure.
    pub failure: PhyRegisterFailed,
}

/// A close that did not complete, the temperature observation before its
/// first edge among it: its cause. The PHY is down.
#[derive(Debug)]
pub struct CloseFailure {
    /// Why.
    pub error: PhyTargetPortError,
}

/// A wake that did not complete: its cause. The PHY is down.
#[derive(Debug)]
pub struct WakeFailure {
    /// Why.
    pub error: PhyTargetPortError,
}

/// A tracking pass that did not complete: its cause. The PHY is down.
#[derive(Debug)]
pub struct TrackingFailure {
    /// Why.
    pub error: TargetPhyParamTrackingError,
}

/// A channel selection or switch that did not complete: its cause. The PHY
/// is down.
#[derive(Debug)]
pub struct ChannelFailure {
    /// Why.
    pub error: PhyTargetPortError,
}

/// Register the PHY: the calibrating first `esp_phy_enable`.
///
/// It borrows the radio's domain, the PHY's right and the memory of its
/// state from the owner's frame, with the timer, for the life of RF's
/// guards. Its first write is the hold of `PHY`, which clocks the modem's
/// register bus; in the same piece, with no wait and no way out between,
/// the take makes the HAL's state of the PHY idle with its hardware
/// (whatever a forgotten core or a reset left), a new state is written
/// into the memory and the core is made, so from there every way out takes the PHY
/// down (a failure here, the future let go, the guard's drop later). Then
/// `PHY_CALIBRATION` is held; the registration runs over the state;
/// `PHY_CALIBRATION` is released after it whatever its outcome, and `PHY`
/// stays held while RF is open.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register<'a, T, D, P, O>(
    timer: &'a T,
    radio: &'a mut RadioDomain,
    right: &'a mut PhyStateRight<ChipPhy>,
    memory: &'a mut MaybeUninit<PhyState>,
    platform: &mut P,
    observer: O,
) -> Result<Registered<'a, T, D>, RegistrationFailure>
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    // One piece with no wait and no `?`, so no way out lies between the
    // first write and the core that takes it down: the PHY's module is held
    // first, because the modem's register bus is clocked only by that hold
    // (cold, only the vendor's loader holds it); then the take makes the
    // HAL's state of the PHY idle with its hardware, whatever it finds, the
    // new state is moved into its memory, and the core is made. From the
    // core on, every way out takes the PHY down, the module's release among
    // it.
    radio.enable_phy_clocks(right);
    let restore_at_take = idle_hal_state(timer, radio, right);
    let state = memory.write(PhyState::new(crate::PhyConfig::production()));
    let mut core = Core::new(PhyParts {
        radio,
        right,
        state,
        timer,
        _delay: core::marker::PhantomData::<D>,
    });
    let parts = core.parts();
    parts.radio.enable_calibration_clocks(parts.right);
    let result = register_state::<P, _, D, O>(
        timer,
        platform,
        &mut parts.radio.phy_hardware(parts.right),
        parts.state,
        observer,
    )
    .await;
    parts.radio.release_calibration_clocks(parts.right);
    match result {
        Ok(registration) => {
            registration.witness.spend();
            Ok(Registered {
                open: crate::owner::RfOpen(core),
                outcome: registration.outcome,
                counters: registration.counters,
                restore_at_take,
            })
        }
        Err(failure) => Err(RegistrationFailure { failure }),
    }
}

/// Close RF: the last `esp_phy_disable`. The temperature preflight and
/// `phy_close_rf` run, the temperature sensor powers down (`phy_xpd_tsens`)
/// and `PHY` is released. The registration stays, for [`wake`]. A failure,
/// the temperature observation's among them, takes the PHY down.
pub async fn close<'a, T, D, P>(
    open: RfOpen<'a, T, D>,
    _platform: &mut P,
) -> Result<RfClosed<'a, T, D>, CloseFailure>
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    let crate::owner::RfOpen(mut core) = open;
    let parts = core.parts();
    let timer = parts.timer;
    let closed = {
        let mut registers = parts.radio.phy_hardware(parts.right);
        let observed =
            radio_lifecycle::observe_temperature_with_hal(timer, &mut registers, parts.state);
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
            parts.radio.release_phy_clocks(parts.right);
            Ok(crate::owner::RfClosed(core))
        }
        Err(error) => Err(CloseFailure { error }),
    }
}

/// Wake RF from the retained registration: a later first
/// `esp_phy_enable`. `PHY` and `PHY_CALIBRATION` are held again;
/// `phy_wakeup_init` restores the registration without calibration and
/// `PHY_CALIBRATION` is released, whatever the wake's outcome. A failure
/// takes the PHY down. The owner asks [`crate::owner::tracking_due`] after
/// it.
pub async fn wake<'a, T, D>(closed: RfClosed<'a, T, D>) -> Result<RfOpen<'a, T, D>, WakeFailure>
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    let crate::owner::RfClosed(mut core) = closed;
    let parts = core.parts();
    parts.radio.enable_phy_clocks(parts.right);
    parts.radio.enable_calibration_clocks(parts.right);
    let woken = radio_lifecycle::execute_rf_wake_with_hal::<D>(
        parts.timer,
        &mut parts.radio.phy_hardware(parts.right),
        &mut *parts.state,
    )
    .await;
    parts.radio.release_calibration_clocks(parts.right);
    match woken {
        Ok(()) => Ok(crate::owner::RfOpen(core)),
        Err(error) => Err(WakeFailure { error }),
    }
}

/// Select the Wi-Fi channel: `phy_chip_set_chan`, over the channel
/// operation's registers, which the guard's domain and Wi-Fi's client
/// lend.
pub async fn select_channel<'a, T, D, P, O>(
    mut open: RfOpen<'a, T, D>,
    clocked: &mut WifiClocked,
    platform: &mut P,
    request: ChannelRequest,
    observer: &mut O,
) -> Result<RfOpen<'a, T, D>, ChannelFailure>
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    let parts = open.0.parts();
    let mut channel = clocked.channel_hal(platform, parts.radio, parts.right);
    select_phy_channel_with_hal::<D, _, _>(
        parts.timer,
        parts.state,
        request,
        &mut channel,
        observer,
    )
    .await
    .map_err(|error| ChannelFailure { error })?;
    Ok(open)
}

/// Switch the Wi-Fi channel with the MAC's restart around it, over the
/// registers the guard's domain and Wi-Fi's client lend.
pub async fn switch_channel<'a, T, D, P, O>(
    mut open: RfOpen<'a, T, D>,
    clocked: &mut WifiClocked,
    platform: &mut P,
    request: ChannelRequest,
    observer: &mut O,
) -> Result<RfOpen<'a, T, D>, ChannelFailure>
where
    T: oer_portable_cooperate::CooperativeTimer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    let parts = open.0.parts();
    let mut channel = clocked.channel_hal(platform, parts.radio, parts.right);
    switch_phy_channel_with_hal_and_mac_restart::<D, _, _>(
        parts.timer,
        parts.state,
        request,
        &mut channel,
        observer,
    )
    .await
    .map_err(|error| ChannelFailure { error })?;
    Ok(open)
}

/// Run one tracking pass with the protocols running, as the vendor's
/// `phy_param_track_tot` does under its PHY lock: the guard's domain
/// serializes the radio, and the tracking graph brackets its RF-sensitive
/// regions with the grant-protect request. The pass's instant is the
/// state's last tracking.
///
/// A plain function: every child of the pass is one, and no wait leaves
/// through the timer; the caller's level is held off for the pass's
/// length.
pub fn track<'a, T, D, O>(
    mut open: RfOpen<'a, T, D>,
    mut observer: O,
) -> Result<(RfOpen<'a, T, D>, PhyParamTrackingOutcome), TrackingFailure>
where
    T: oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    let parts = open.0.parts();
    let policy =
        crate::tracking::parameters::PhyParamTrackingPolicy::for_registered_state(parts.state);
    let timer = parts.timer;
    let result: Result<_, TargetPhyParamTrackingError> = {
        let mut loan = parts.radio.phy_loan(parts.right);
        let (registers, mut grant) = loan.hardware_and_grant();
        super::pass::pass::<D, _, _, _, _>(
            timer,
            registers,
            &mut grant,
            &mut observer,
            parts.state,
            policy,
        )
    };
    match result {
        Ok(outcome) => {
            parts
                .state
                .mark_tracked(oer_portable_clock::Clock::now(timer));
            Ok((open, outcome))
        }
        Err(error) => Err(TrackingFailure { error }),
    }
}

/// TRIAL (tasks/648, not for a PR): `count` PBUS force tests of the first
/// baseband point, its value with bit 1 set as the RX gain's calibration
/// forces it, then the value it held: the cycles of the `count` tests, read
/// at their two ends.
pub fn trial_force_loop<T, D>(open: &mut RfOpen<'_, T, D>, count: u32) -> u32
where
    T: oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    use crate::analog::pbus::{BB_FIRST, ForceTest, force};
    let parts = open.0.parts();
    let timer = parts.timer;
    let mut loan = parts.radio.phy_loan(parts.right);
    let (registers, _grant) = loan.hardware_and_grant();
    let mut record = crate::record::PhyRecord::CLEAN;
    let site = crate::record::WaitSite::RxGain;
    let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, BB_FIRST);
    let first = timer.sample();
    for _ in 0..count {
        let _ = force(
            timer,
            registers,
            ForceTest::new(BB_FIRST, value | 2),
            &mut record,
            site,
        );
    }
    let spent = timer.sample().wrapping_sub(first);
    let _ = force(
        timer,
        registers,
        ForceTest::new(BB_FIRST, value),
        &mut record,
        site,
    );
    spent
}

/// TRIAL (tasks/674, not for a PR): one analog byte, at (`block`, `index`),
/// read whole on the open RF; none where no host serves the block or the
/// transaction did not end.
pub fn trial_read_analog<T, D>(open: &mut RfOpen<'_, T, D>, block: u8, index: u8) -> Option<u8>
where
    T: oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    let parts = open.0.parts();
    let timer = parts.timer;
    let mut loan = parts.radio.phy_loan(parts.right);
    let (registers, _grant) = loan.hardware_and_grant();
    let byte = oer_chips_esp32s31_hal::peripherals::analog_bus::routed(
        crate::analog::i2c::Address::new(block, index),
    )?;
    let mut record = crate::record::PhyRecord::CLEAN;
    crate::analog::i2c::read_byte(
        timer,
        registers,
        byte,
        &mut record,
        crate::record::WaitSite::RxGain,
    )
    .ok()
}

/// Enable the Wi-Fi baseband receive path: the vendor `phy_wifi_enable_set`
/// with `true`, which ESP-IDF's `enable_phy_with_wifi_rx` runs after the PHY
/// is enabled.
pub fn enable_wifi_rx<T, D>(open: &mut RfOpen<'_, T, D>)
where
    T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    D: PhyShortDelay,
{
    open.radio().enable_wifi_rx();
}

/// Disable the Wi-Fi baseband receive path: `phy_wifi_enable_set` with
/// `false`, before Wi-Fi leaves the PHY.
pub fn disable_wifi_rx<T, D>(open: &mut RfOpen<'_, T, D>)
where
    T: oer_portable_clock::Clock + oer_portable_settle::SettleCounter,
    D: PhyShortDelay,
{
    open.radio().disable_wifi_rx();
}

/// Make the HAL's state of the PHY idle with its hardware: the
/// grant-protect request withdrawn, what the restore slot owed written
/// back (through the HAL's atoms and, for the Bluetooth TX-power control,
/// its analog registers), TSENS and the SAR-I2C reference released where
/// they are held. Each finds nothing and writes nothing after a cold start
/// or a take-down. The take's opening, with the PHY's module held; the
/// take-down runs the same atoms around the close's edges.
fn idle_hal_state(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter + ?Sized),
    radio: &mut RadioDomain,
    right: &mut PhyStateRight<ChipPhy>,
) -> Written {
    let owed = radio.end_phy_obligations(right);
    let mut registers = radio.phy_hardware(right);
    let restore = write_back(timer, &mut registers, owed);
    oer_chips_esp32s31_hal::radio::phy::temperature::release(&mut registers);
    restore
}

/// The take-down's hardware, the core's destructor, in the reverse of the
/// set-up's order:
///
/// 1. the PHY's module is held (a no-op where an operation left it held),
///    so the PHY's registers are clocked for the writes;
/// 2. the grant-protect request is withdrawn and what the restore slot
///    owed is written back, through the HAL's atoms and, for the Bluetooth
///    TX-power control, its analog registers;
/// 3. the close's edges (`phy_close_rf`), each of them;
/// 4. TSENS and the SAR-I2C reference are released where they are held;
/// 5. the PHY's own power, enable and reset fields are written off
///    (`own_fields::switch_off`); configuration is the next take's;
/// 6. the calibration's and the PHY's modules are released.
///
/// No wait but the bounded settles of its writes, and no refusal: a write
/// that misses its bound is in the answer, and the rest goes on.
fn take_down_hardware<D: PhyShortDelay>(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter + ?Sized),
    radio: &mut RadioDomain,
    right: &mut PhyStateRight<ChipPhy>,
) -> PhyTakeDown {
    radio.enable_phy_clocks(right);
    let owed = radio.end_phy_obligations(right);
    let mut registers = radio.phy_hardware(right);
    let bluetooth_restore = write_back(timer, &mut registers, owed);
    let close_control = take_down_phy_registers::<D, _>(timer, &mut registers);
    radio.release_calibration_clocks(right);
    radio.release_phy_clocks(right);
    PhyTakeDown {
        close_control,
        bluetooth_restore,
    }
}

/// The PHY's take-down on its registers: every edge of the RF's close (the
/// AGC's disable among them), TSENS released, the PHY's own fields
/// switched off. No refusal: a write that misses its bound is in the
/// answer, and the rest goes on.
pub(in crate::target_port) fn take_down_phy_registers<
    D: PhyShortDelay,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
>(
    timer: &(impl oer_portable_clock::Clock + oer_portable_settle::SettleCounter + ?Sized),
    registers: &mut R,
) -> Written {
    let mut close_control = Written::Made;
    for operation in crate::lifecycle::PHY_RF_CLOSE_OPERATIONS {
        if radio_lifecycle::execute_rf_close_step::<D, _>(timer, registers, operation).is_err() {
            close_control = Written::Missed;
        }
    }
    oer_chips_esp32s31_hal::radio::phy::temperature::release(registers);
    oer_chips_esp32s31_hal::radio::phy::own_fields::switch_off(registers);
    close_control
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
    fn read(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
    ) -> Result<u8, PhyTargetPortError> {
        read_i2c_direct(self.timer, self.registers, register.request())
    }
    fn write(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), PhyTargetPortError> {
        write_i2c_direct(self.timer, self.registers, register.request(), value)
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
