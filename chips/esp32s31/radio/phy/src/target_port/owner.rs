//! The PHY's guards on the target: the core's parts and their take-down,
//! and the owner's operations, each taking the guard of RF's state
//! its life is in.
//!
//! The PHY's place ([`PhyPlace`]) is made once in its owner's frame; a
//! registration borrows it, and the borrow is the guards' core. An
//! operation is a plain `async fn` that takes the guard by value and gives
//! the next (`close`, `wake`) or the same back (`track`, the channel); its
//! failure, or its future let go, drops the core inside it, and the core's
//! destructor takes the PHY down. So the guard that saw a failure is gone,
//! by types, and the place is free for the next registration.

use core::mem::MaybeUninit;

use oer_chips_esp32s31_hal::radio::domain::{
    PhyClockOn, PhyModule, PhyTakeDown, RadioDomain, Written,
};
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocked;

use crate::tracking::{
    decision::{Decided, Measured},
    parameters::PhyParamTrackingOutcome,
};

use super::{
    PhyShortDelay, PhyState, PhyTargetObserver, PhyTargetPortError, TargetPhyParamTrackingError,
    radio_lifecycle, select_phy_channel_with_hal, switch_phy_channel_with_hal_and_mac_restart,
};
use super::{domain::register_state, registration::PhyRegisterFailed};
use crate::channel::ChannelRequest;
use crate::owner::{ChipPhy, Core, Parts, PhyStateRight};
use oer_chips_esp32s31_hal::radio::phy::registers::AnalogBus;

/// The PHY's one place in its owner's frame: its module (the radio's
/// domain, the PHY's right and the analog bus), its state and the timer.
/// [`PhyPlace::place`] makes it where it lives, the PHY's take and the one
/// reset of its block; a registration borrows it for the life of RF's
/// guards, whose core is that borrow, and the core's destructor takes the
/// PHY down. So while a guard lives the place is borrowed, and when it
/// ends the PHY is down: the borrow is the proof.
pub struct PhyPlace<'a, T, D>
where
    T: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    module: PhyModule<'a>,
    state: PhyState,
    timer: &'a T,
    _delay: core::marker::PhantomData<D>,
}

impl<'a, T, D> PhyPlace<'a, T, D>
where
    T: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    /// Make the PHY's place in `slot`, in its owner's frame: the PHY's
    /// take. It holds the radio's domain, the PHY's right and the analog
    /// bus from here to its end, and writes the production state. Its one
    /// reset of the block: the HAL's state of the PHY made idle with its
    /// hardware (the grant-protect request withdrawn where one is
    /// programmed, none after the radio's split). No registration resets
    /// the block again: each begins from what the take or the last
    /// guard's take-down left.
    pub fn place<'s>(
        slot: &'s mut MaybeUninit<Self>,
        radio: &'a mut RadioDomain,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus,
        timer: &'a T,
    ) -> &'s mut Self {
        let place = slot.write(Self {
            module: radio.phy_module(right, bus),
            state: PhyState::new(crate::PhyConfig::production()),
            timer,
            _delay: core::marker::PhantomData,
        });
        place.module.end_obligations();
        place
    }

    /// The radio's domain, reached through the place while no guard holds
    /// it.
    pub fn radio(&mut self) -> &mut RadioDomain {
        self.module.radio()
    }

    /// The PHY's registers at rest, while no guard holds the place: a
    /// reading of what a boot or a take-down left. Nothing holds the
    /// modem's clocks for it; the caller clocks the bus it reads.
    pub fn registers_at_rest(&mut self) -> oer_chips_esp32s31_hal::radio::domain::PhyHardware<'_> {
        self.module.registers_at_rest()
    }
}

impl<T, D> Parts for PhyPlace<'_, T, D>
where
    T: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    type ClockOn = PhyClockOn;
    fn stop(&mut self) {
        let record = take_down_hardware::<D, _>(self.timer, &mut self.module);
        self.module.record_take_down(record);
    }
    fn state(&self) -> &PhyState {
        &self.state
    }
    fn state_mut(&mut self) -> &mut PhyState {
        &mut self.state
    }
}

/// The guard that RF is open, on the target: the borrow of the place `'p`
/// and the channel, two words.
pub type RfOpen<'p, 'a, T, D> = crate::owner::RfOpen<'p, PhyPlace<'a, T, D>>;
/// The guard that RF is closed, on the target: two words.
pub type RfClosed<'p, 'a, T, D> = crate::owner::RfClosed<'p, PhyPlace<'a, T, D>>;

macro_rules! domain_through_the_guard {
    ($guard:ident) => {
        impl<'a, T, D> crate::owner::$guard<'_, PhyPlace<'a, T, D>>
        where
            T: oer_portable_clock::Clock
                + oer_portable_settle::SettleCounter
                + crate::executor::wait::WaitTally,
            D: PhyShortDelay,
        {
            /// The radio's domain, reached through the guard while the PHY is
            /// registered.
            pub fn radio(&mut self) -> &mut RadioDomain {
                self.0.parts().module.radio()
            }
        }
    };
}

domain_through_the_guard!(RfOpen);
domain_through_the_guard!(RfClosed);

impl<'a, T, D> RfOpen<'_, 'a, T, D>
where
    T: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    /// The PHY's registers, lent by the module against the open state's
    /// proof of its clock for one borrow: a probe's reading of what the
    /// hardware holds.
    pub fn hardware(&mut self) -> oer_chips_esp32s31_hal::radio::domain::PhyHardware<'_> {
        let (parts, on) = self.parts_and_clock();
        parts.module.hardware(on)
    }
}

/// A completed registration: the guard that RF is open, and what the
/// registration produced.
#[must_use = "letting the guard go takes the PHY down"]
pub struct Registered<'p, 'a, T, D>
where
    T: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    /// RF is open.
    pub open: RfOpen<'p, 'a, T, D>,
}

/// A registration that did not complete: its cause. The PHY is down; the
/// place is free again.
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
/// is down: no guard is left on a channel the hardware does not hold.
#[derive(Debug)]
pub struct ChannelFailure {
    /// Why.
    pub error: super::ChannelError,
}

/// Register the PHY: the calibrating first `esp_phy_enable`.
///
/// It borrows the PHY's place for the life of RF's guards: the borrow is
/// the proof that the PHY is down (the place's take, or the last guard's
/// take-down), and while a guard lives a second registration does not
/// compile. The core is made from the borrow before the first write, so
/// from there every way out takes the PHY down (a failure here, the future
/// let go, the guard's drop later). Then the PHY module's clocks are held
/// (`PHY`, which clocks the modem's register bus), a new state is written,
/// `PHY_CALIBRATION` is held, the registration runs over the state and
/// `PHY_CALIBRATION` is released after it whatever its outcome; the proof
/// that `PHY` is held is the open guard's.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register<'p, 'a, T, D, O>(
    place: &'p mut PhyPlace<'a, T, D>,
    sensor: &oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature<'_>,
    observer: O,
) -> Result<Registered<'p, 'a, T, D>, RegistrationFailure>
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    // The core first: from here every way out takes the PHY down, the
    // module's clocks' release last.
    let mut core = Core::new(place);
    let parts = core.parts();
    let on = parts.module.open_clock();
    parts.state = PhyState::new(crate::PhyConfig::production());
    let timer = parts.timer;
    // The calibration module held for the registration; released when
    // the guard goes, whatever its outcome.
    let mut calibrating = parts.module.calibrating(&on);
    let result = register_state::<_, D, O>(
        timer,
        &mut calibrating.sensed(&on, sensor),
        &mut parts.state,
        observer,
    )
    .await;
    drop(calibrating);
    if result.is_ok() {
        // REDUNDANT: `WIFI_ENABLE` written 1 at the open's end, as ESP-IDF's
        // adapter does after `esp_phy_enable` (`esp_phy_enable_wrapper`:
        // `phy_wifi_enable_set(1)`). The open has set it already: `phy_bb_init`
        // (the registration) and `phy_wakeup_init` (the wake) each call
        // `phy_wifi_enable_set(1)` (oer-notes research/685, the addendum;
        // `cargo vendor-run registration` and `wake`). Not known: whether the
        // second write of a held value has an effect; it stays until a stand run
        // shows the open without it.
        oer_chips_esp32s31_hal::radio::phy::frequency::enable_wifi(&mut parts.module.hardware(&on));
    }
    match result {
        Ok(channel) => Ok(Registered {
            open: crate::owner::RfOpen(core, channel, on),
        }),
        Err(failure) => Err(RegistrationFailure { failure }),
    }
}

/// Close RF: the last `esp_phy_disable`. The temperature preflight (over
/// the powered `sensor` lent for this operation) and `phy_close_rf` run and
/// `PHY` is released; the sensor's switch-off (`phy_xpd_tsens`, the
/// override's release) is its owner's, after this close. The registration stays, for [`wake`]. A failure,
/// the temperature observation's among them, takes the PHY down.
pub async fn close<'p, 'a, T, D, P>(
    open: RfOpen<'p, 'a, T, D>,
    sensor: &oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature<'_>,
    _platform: &mut P,
) -> Result<RfClosed<'p, 'a, T, D>, CloseFailure>
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    open.close_with(|parts, on| {
        let timer = parts.timer;
        let closed = {
            let mut registers = parts.module.sensed(&on, sensor);
            // REDUNDANT: `WIFI_ENABLE` written 0 at the close's start, as
            // ESP-IDF's adapter does before `esp_phy_disable`
            // (`esp_phy_disable_wrapper`: `phy_wifi_enable_set(0)`). The close
            // writes it 0 again inside `phy_xpd_rf_new` (the RF baseband
            // control's clear; oer-notes research/685, the addendum). Not
            // known: whether the first write, before the close's temperature
            // read, has an effect the second does not; it stays until a stand
            // run shows the close without it.
            oer_chips_esp32s31_hal::radio::phy::frequency::disable_wifi(&mut registers);
            let observed = radio_lifecycle::observe_temperature_with_hal(
                timer,
                &mut registers,
                &mut parts.state,
            );
            match observed {
                Ok(()) => {
                    // The override's release of the sensor after
                    // `phy_close_rf` is the sensor's owner's, after this
                    // close.
                    radio_lifecycle::execute_rf_close_with_hal::<D, _>(
                        timer,
                        &mut registers,
                        parts.state.record_mut(),
                    )
                }
                Err(fault) => Err(PhyTargetPortError::from(fault)),
            }
        };
        match closed {
            Ok(()) => {
                parts.module.close_clock(on);
                Ok(())
            }
            Err(error) => Err(CloseFailure { error }),
        }
    })
}

/// Wake RF from the retained registration: a later first
/// `esp_phy_enable`. `PHY` and `PHY_CALIBRATION` are held again;
/// `phy_wakeup_init` restores the registration without calibration and
/// `PHY_CALIBRATION` is released, whatever the wake's outcome. A failure
/// takes the PHY down. The owner asks [`crate::owner::tracking_due`] after
/// it.
pub async fn wake<'p, 'a, T, D>(
    closed: RfClosed<'p, 'a, T, D>,
) -> Result<RfOpen<'p, 'a, T, D>, WakeFailure>
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
{
    closed
        .wake_with(async |parts: &mut PhyPlace<'a, T, D>, channel| {
            let on = parts.module.open_clock();
            let mut calibrating = parts.module.calibrating(&on);
            let woken = radio_lifecycle::execute_rf_wake_with_hal::<D>(
                parts.timer,
                &mut calibrating.hardware(&on),
                &mut parts.state,
                channel,
            )
            .await;
            drop(calibrating);
            if woken.is_ok() {
                // REDUNDANT: `WIFI_ENABLE` written 1 at the open's end, as ESP-IDF's
                // adapter does after `esp_phy_enable` (`esp_phy_enable_wrapper`:
                // `phy_wifi_enable_set(1)`). The open has set it already: `phy_bb_init`
                // (the registration) and `phy_wakeup_init` (the wake) each call
                // `phy_wifi_enable_set(1)` (oer-notes research/685, the addendum;
                // `cargo vendor-run registration` and `wake`). Not known: whether the
                // second write of a held value has an effect; it stays until a stand run
                // shows the open without it.
                oer_chips_esp32s31_hal::radio::phy::frequency::enable_wifi(
                    &mut parts.module.hardware(&on),
                );
            }
            woken.map(|()| on).map_err(|error| WakeFailure { error })
        })
        .await
}

/// Select the Wi-Fi channel: `phy_chip_set_chan`, over the channel
/// operation's registers, which the guard's domain and Wi-Fi's client
/// lend.
pub async fn select_channel<'p, 'a, T, D, P, O>(
    open: RfOpen<'p, 'a, T, D>,
    clocked: &mut WifiClocked,
    sensor: &oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature<'_>,
    platform: &mut P,
    request: ChannelRequest,
    observer: &mut O,
) -> Result<RfOpen<'p, 'a, T, D>, ChannelFailure>
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    open.tune(
        request,
        async |parts: &mut PhyPlace<'a, T, D>, on, request| {
            let mut channel = clocked.channel_hal(platform, &mut parts.module, on, sensor);
            select_phy_channel_with_hal::<D, _, _>(
                parts.timer,
                &mut parts.state,
                request,
                &mut channel,
                observer,
            )
            .await
            .map_err(|error| ChannelFailure { error })
        },
    )
    .await
}

/// Switch the Wi-Fi channel with the MAC's restart around it, over the
/// registers the guard's domain and Wi-Fi's client lend.
pub async fn switch_channel<'p, 'a, T, D, P, O>(
    open: RfOpen<'p, 'a, T, D>,
    clocked: &mut WifiClocked,
    sensor: &oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature<'_>,
    platform: &mut P,
    request: ChannelRequest,
    observer: &mut O,
) -> Result<RfOpen<'p, 'a, T, D>, ChannelFailure>
where
    T: oer_portable_clock::Timer
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    open.tune(
        request,
        async |parts: &mut PhyPlace<'a, T, D>, on, request| {
            let mut channel = clocked.channel_hal(platform, &mut parts.module, on, sensor);
            switch_phy_channel_with_hal_and_mac_restart::<D, _, _>(
                parts.timer,
                &mut parts.state,
                request,
                &mut channel,
                observer,
            )
            .await
            .map_err(|error| ChannelFailure { error })
        },
    )
    .await
}

/// Measure the temperature for a tracking pass: the sensor read once
/// (the vendor's last child of `phy_param_track_tot`, made before the pass
/// here), its value and window kept in the state as the record of what was
/// measured and when, and given as the [`Measured`] a decision is made on.
/// The children of the pass read the temperature from the state, which
/// this writes.
///
/// # Errors
///
/// The reading's: the sensor's wait ran out, its site in the record. The
/// PHY stays open; nothing of the pass ran.
pub fn measure_temperature<T, D, O>(
    open: &mut RfOpen<'_, '_, T, D>,
    sensor: &oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature<'_>,
    observer: &mut O,
) -> Result<Measured, PhyTargetPortError>
where
    T: oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    let (parts, on) = open.parts_and_clock();
    let timer = parts.timer;
    let mut loan = parts.module.loan(on);
    let (registers, _grant) = loan.hardware_and_grant();
    let mut registers = oer_chips_esp32s31_hal::system::owner::SensedHardware::new(
        registers.reborrow(),
        sensor.reader(),
    );
    super::pass::measure(timer, &mut registers, &mut parts.state, observer)
}

/// Run one tracking pass with the protocols running, as the vendor's
/// `phy_param_track_tot` does under its PHY lock, each branch as `decided`
/// names it: the guard's domain serializes the radio, and the tracking
/// graph brackets its RF-sensitive regions with the grant-protect request.
/// The pass's instant is the state's last tracking.
///
/// A plain function: every child of the pass is one, and no wait leaves
/// through the timer; the caller's level is held off for the pass's
/// length.
pub fn track<'p, 'a, T, D, O>(
    mut open: RfOpen<'p, 'a, T, D>,
    sensor: &oer_chips_esp32s31_hal::peripherals::temperature_sensor::PoweredTemperature<'_>,
    mut observer: O,
    decided: Decided,
) -> Result<(RfOpen<'p, 'a, T, D>, PhyParamTrackingOutcome), TrackingFailure>
where
    T: oer_portable_settle::SettleCounter
        + oer_portable_clock::Clock
        + crate::executor::wait::WaitTally,
    D: PhyShortDelay,
    O: PhyTargetObserver,
{
    let channel = open.1;
    let (parts, on) = open.parts_and_clock();
    let timer = parts.timer;
    let result: Result<_, TargetPhyParamTrackingError> = {
        let mut loan = parts.module.loan(on);
        let (registers, mut grant) = loan.hardware_and_grant();
        let mut registers = oer_chips_esp32s31_hal::system::owner::SensedHardware::new(
            registers.reborrow(),
            sensor.reader(),
        );
        let registers = &mut registers;
        super::pass::pass::<D, _, _, _, _>(
            timer,
            registers,
            &mut grant,
            &mut observer,
            &mut parts.state,
            channel,
            decided,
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

/// The take-down's hardware, the core's destructor, in the reverse of the
/// set-up's order, inside the module's take-down frame
/// ([`PhyModule::take_down`]):
///
/// 1. the frame holds the PHY's module clock (a no-op where RF is open:
///    the accounting's set holds it), so the PHY's registers are clocked
///    for the writes, and withdraws the grant-protect request (a
///    calibration's level writes its fields' known values back at its own
///    end, inside the operation that made it);
/// 2. the close's edges (`phy_close_rf`), each of them;
/// 3. TSENS and the SAR-I2C reference are released where they are held;
/// 4. the PHY's own power, enable and reset fields are written off
///    (`own_fields::switch_off`); configuration is the next take's;
/// 5. the frame releases the calibration's module, then the PHY's module:
///    the last release, which this function has no way to leave out.
///
/// No wait but the bounded settles of its writes, and no refusal: a write
/// that misses its bound is in the answer, and the rest goes on. Generic
/// over the module's placement, so that a host test runs it over a
/// journal.
pub(crate) fn take_down_hardware<
    D: PhyShortDelay,
    P: oer_chips_esp32s31_hal::radio::phy::registers::RadioPlacement,
>(
    timer: &(
         impl oer_portable_clock::Clock
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
         + ?Sized
     ),
    module: &mut PhyModule<'_, P>,
) -> PhyTakeDown {
    let close_control =
        module.take_down(|registers| take_down_phy_registers::<D, _>(timer, registers));
    PhyTakeDown { close_control }
}

/// The PHY's take-down on its registers: every edge of the RF's close (the
/// AGC's disable among them), TSENS released, the PHY's own fields
/// switched off. No refusal: a write that misses its bound is in the
/// answer, and the rest goes on.
pub(in crate::target_port) fn take_down_phy_registers<
    D: PhyShortDelay,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
>(
    timer: &(
         impl oer_portable_clock::Clock
         + oer_portable_settle::SettleCounter
         + crate::executor::wait::WaitTally
         + ?Sized
     ),
    registers: &mut R,
) -> Written {
    // The take-down's own record: a bus write that missed its bound is in
    // its answer; the close's writes all run whatever one of them met.
    let mut record = crate::record::PhyRecord::CLEAN;
    let close_control =
        match radio_lifecycle::execute_rf_close_with_hal::<D, _>(timer, registers, &mut record) {
            Ok(()) => Written::Made,
            Err(_) => Written::Missed,
        };
    oer_chips_esp32s31_hal::radio::phy::own_fields::switch_off(registers);
    close_control
}
