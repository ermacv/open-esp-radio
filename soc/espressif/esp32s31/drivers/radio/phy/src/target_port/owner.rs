//! The PHY's owner on the target: its place, its one guard and the
//! operations of each state of RF.
//!
//! The PHY rests in one place in its owner's frame ([`PhyPlace`]): its
//! module (the radio's domain, the PHY's right and the analog bus), its
//! state, the timer and RF's state. A registration ([`register`]) borrows
//! the place and gives the guard, [`Phy`], whose destructor is the PHY's
//! take-down. The guard is made before the registration's first write, so
//! every way out of the PHY's life takes the PHY down once, in the reverse of
//! its set-up, and no path of failure is written. The borrow is the proof
//! that the PHY is down: while the guard lives a second registration does not
//! compile, and the radio's domain and the right are reached only through it,
//! so the reunion does not compile either.
//!
//! RF's state lies in the place and nowhere else. [`Phy::rf`] lends the view
//! of the state it is in, [`RfOpen`] or [`RfClosed`], with that state's
//! operations alone. An operation takes its view and gives the view of the
//! state it left RF in. Before its first write the place says that RF offers
//! nothing, and only its success says otherwise. So after an operation that
//! failed or was let go [`Phy::rf`] answers [`Rf::Out`]: the PHY stays as the
//! operation left it, under a MAC that may still run, and goes down when the
//! guard's scope ends.
//!
//! The guard is the owner's alone: it is neither `Copy` nor `Clone`, and only
//! a registration makes one.
//!
//! ```compile_fail,E0277
//! use oer_soc_espressif_esp32s31_drivers_radio_phy::{Phy, wait::WaitTally};
//! fn requires_clone<C: Clone>() {}
//! fn check<T>()
//! where
//!     T: oer_portable_time_contracts_clock::Clock + oer_portable_time_contracts_settle::SettleCounter + WaitTally + 'static,
//! {
//!     requires_clone::<Phy<'static, 'static, T>>();
//! }
//! ```
//!
//! A guard is never forgotten (`mem::forget`): its destructor is the PHY's
//! stop.

use core::mem::MaybeUninit;

use oer_ip_espressif_tsens_driver::Settled;
use oer_protocols_radio_regulatory::QuarterDbm;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorSupply;
use oer_soc_espressif_esp32s31_hal::radio::domain::{
    PhyHardware, PhyModule, PhyTakeDown, RadioDomain, Written,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::FrontEndRead;
use oer_soc_espressif_esp32s31_hal::radio::places::{ChipPlaces, RadioPlaces};

use crate::tracking::{
    decision::{Decided, Measured},
    parameters::PhyParamTrackingOutcome,
};

use super::domain::register_state;
use super::{PhyFault, PhyObserver, PhyState, radio_lifecycle};
use crate::channel::ChannelRequest;
use oer_soc_espressif_esp32s31_hal::radio::domain::{ChipPhy, PhyStateRight};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;

/// RF's state, as the place holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::target_port) enum RfState {
    /// RF offers nothing: the PHY at rest, an operation in work, or one that
    /// failed or was let go. The guard tells which: without one the PHY is
    /// at rest.
    Out,
    /// RF open on the channel tuned last.
    Open(ChannelRequest),
    /// RF closed, the registration kept, the channel the wake's.
    Closed(ChannelRequest),
}

/// The PHY's one place in its owner's frame. [`PhyPlace::place`] makes it
/// where it lives, the PHY's take; a registration borrows it for the guard's
/// life.
pub struct PhyPlace<'a, T, P = ChipPlaces>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    pub(in crate::target_port) module: PhyModule<'a, P>,
    pub(in crate::target_port) state: PhyState,
    pub(in crate::target_port) timer: &'a T,
    pub(in crate::target_port) rf: RfState,
}

impl<'a, T> PhyPlace<'a, T>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
{
    /// Make the PHY's place in `slot`, in its owner's frame: the PHY's
    /// take. It holds the radio's domain, the PHY's right and the analog
    /// bus from here to its end ([`Self::over`]).
    pub fn place<'s>(
        slot: &'s mut MaybeUninit<Self>,
        radio: &'a mut RadioDomain,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus,
        timer: &'a T,
    ) -> &'s mut Self {
        Self::over(slot, radio.phy_module(right, bus), timer)
    }
}

impl<'a, T, P> PhyPlace<'a, T, P>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    /// Make the PHY's place in `slot` over its `module`, and write the
    /// production state. It
    /// writes no register: the grant-protect request is a guard that
    /// lives inside a tracking pass alone, so none is programmed at the
    /// take. A registration resets the baseband before its writes, by the
    /// first hold of its clock (the calibration's module); the rest of the
    /// PHY begins from what the take or the last guard's take-down left.
    pub fn over<'s>(
        slot: &'s mut MaybeUninit<Self>,
        module: PhyModule<'a, P>,
        timer: &'a T,
    ) -> &'s mut Self {
        slot.write(Self {
            module,
            state: PhyState::new(crate::PhyConfig::production()),
            timer,
            rf: RfState::Out,
        })
    }
}

impl<T, P> PhyPlace<'_, T, P>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    /// MEASURE (762/3, not for a merge): the record of the last registration, its guard gone.
    pub const fn trial_record(&self) -> &crate::record::PhyRecord {
        self.state.record()
    }

    /// The radio's domain, reached through the place while no guard holds
    /// it.
    pub fn radio(&mut self) -> &mut RadioDomain<P> {
        self.module.radio()
    }

    /// A diagnostic's reading of the front end's settings at rest, while no guard holds the place
    /// ([`PhyModule::read_front_end`]).
    pub fn read_front_end<R>(&mut self, read: impl FnOnce(FrontEndRead<'_, P>) -> R) -> R {
        self.module.read_front_end(read)
    }
}

/// The registered PHY: the borrow of its place, one word. Letting it go
/// takes the PHY down, whatever RF's state.
#[must_use = "letting the guard go takes the PHY down"]
pub struct Phy<'p, 'a, T, P = ChipPlaces>(pub(in crate::target_port) &'p mut PhyPlace<'a, T, P>)
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces;

impl<T, P> Drop for Phy<'_, '_, T, P>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    fn drop(&mut self) {
        let PhyPlace {
            module, timer, rf, ..
        } = &mut *self.0;
        let record = take_down_hardware::<_>(*timer, module);
        module.record_take_down(record);
        *rf = RfState::Out;
    }
}

/// The view of the state RF is in ([`Phy::rf`]).
pub enum Rf<'g, 'a, T, P = ChipPlaces>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    Open(RfOpen<'g, 'a, T, P>),
    Closed(RfClosed<'g, 'a, T, P>),
    /// An operation failed or was let go: RF offers nothing until the
    /// guard's end takes the PHY down.
    Out,
}

/// Wi-Fi's level stands on the registered PHY.
impl<T, P> oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::LendsRadio
    for Phy<'_, '_, T, P>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    type Placement = P;
    fn radio(&mut self) -> &mut RadioDomain<P> {
        Phy::radio(self)
    }
}

impl<'a, T, P> Phy<'_, 'a, T, P>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    /// The view of the state RF is in.
    pub fn rf(&mut self) -> Rf<'_, 'a, T, P> {
        let place = &mut *self.0;
        match place.rf {
            RfState::Open(channel) => Rf::Open(RfOpen { place, channel }),
            RfState::Closed(channel) => Rf::Closed(RfClosed { place, channel }),
            RfState::Out => Rf::Out,
        }
    }

    /// The registered state, whatever RF's.
    pub fn state(&self) -> &PhyState {
        &self.0.state
    }

    /// The radio's domain, reached through the guard while the PHY is
    /// registered, whatever RF's state.
    pub fn radio(&mut self) -> &mut RadioDomain<P> {
        self.0.module.radio()
    }
}

/// RF open, with the PHY module's clocks held: the operations of that
/// state. Two words: the place's borrow and the channel tuned last.
pub struct RfOpen<'g, 'a, T, P = ChipPlaces>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    place: &'g mut PhyPlace<'a, T, P>,
    channel: ChannelRequest,
}

/// RF closed while the registration stays, with the PHY module's clocks
/// released: a wake alone. Two words: the place's borrow and the channel.
pub struct RfClosed<'g, 'a, T, P = ChipPlaces>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    place: &'g mut PhyPlace<'a, T, P>,
    channel: ChannelRequest,
}

macro_rules! registered_view {
    ($view:ident) => {
        impl<T, P> $view<'_, '_, T, P>
        where
            T: oer_portable_time_contracts_clock::Clock
                + oer_portable_time_contracts_settle::SettleCounter
                + crate::wait::WaitTally,
            P: RadioPlaces,
        {
            /// The registered state.
            pub fn state(&self) -> &PhyState {
                &self.place.state
            }

            /// The channel tuned last: the registration's channel step's,
            /// then each channel selection's.
            pub const fn channel(&self) -> ChannelRequest {
                self.channel
            }

            /// The cap the tuned channel puts on every rate's target.
            pub fn channel_power_cap(&self) -> Option<QuarterDbm> {
                self.state().channel_power_cap(self.channel)
            }

            /// The registered state's calibration results now: a diagnostic
            /// report, made once a call.
            pub fn calibration_snapshot(&self) -> crate::PhyCalibrationSnapshot {
                self.state().calibration_snapshot(self.channel)
            }
        }
    };
}

registered_view!(RfOpen);
registered_view!(RfClosed);

/// Register the PHY: the calibrating first `esp_phy_enable`.
///
/// It borrows the PHY's place for the guard's life: the borrow is the proof
/// that the PHY is down (the place's take, or the last guard's take-down),
/// and while a guard lives a second registration does not compile. The guard
/// is made from the borrow before the first write, so from there every way
/// out takes the PHY down (a failure here, the future let go, the guard's
/// end later). Then the PHY module's clocks are held (`PHY`, which clocks the
/// modem's register bus), a new state is written, `PHY_CALIBRATION` is held,
/// the registration runs over the state and `PHY_CALIBRATION` is released
/// after it whatever its outcome. RF is open at its success.
///
/// It reads the sensor eight times, the last four 72 to 220 µs apart. A
/// temperature that crosses an end of its range between two of these has the
/// next reading made within the 300 µs behind the range's write
/// (`BEHIND_A_RANGE`): the vendor's procedure has the same, no plain function
/// waits that long, and the next tracking pass reads again.
#[must_use = "PHY registration must be driven to a terminal result"]
pub async fn register<'p, 'a, T, P, O>(
    place: &'p mut PhyPlace<'a, T, P>,
    mut sensor: Settled<'_, '_, SensorSupply<P>, impl oer_portable_time_contracts_clock::Clock>,
    observer: O,
) -> Result<Phy<'p, 'a, T, P>, PhyFault>
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
    O: PhyObserver,
{
    // The guard first: from here every way out takes the PHY down, the
    // module's clocks' release last.
    let phy = Phy(place);
    let PhyPlace {
        module,
        state,
        timer,
        rf,
    } = &mut *phy.0;
    let mut clocked = module.clocked();
    *state = PhyState::new(crate::PhyConfig::production());
    // The calibration module held for the registration; released when
    // the guard goes, whatever its outcome.
    let mut calibrating = clocked.calibrating();
    let result = register_state::<_, O>(
        *timer,
        &mut calibrating.sensed(sensor.reader()),
        state,
        observer,
    )
    .await;
    drop(calibrating);
    if result.is_err()
        && let Some(byte) = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed(
            crate::analog::i2c::Address::new(0x67, 0),
        )
    {
        state.record_mut().trial_loopback =
            oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_byte(
                oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(
                    &mut clocked.hardware(),
                ),
                byte,
                crate::wait::poll::observation_settle(*timer),
            )
            .ok();
    }
    if result.is_err()
        && let Some(byte) = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed(
            crate::analog::i2c::Address::new(0x63, 0),
        )
    {
        let read = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_byte(
            oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(
                &mut clocked.hardware(),
            ),
            byte,
            crate::wait::poll::observation_settle(*timer),
        )
        .ok();
        let kept = state.record_mut().trial_loopback;
        state.record_mut().trial_loopback = kept
            .zip(read)
            .map(|(loopback, sdm)| (loopback & 0x40) | (sdm & 0x08));
    }
    let channel = result?;
    // REDUNDANT: `WIFI_ENABLE` written 1 at the open's end, as ESP-IDF's
    // adapter does after `esp_phy_enable` (`esp_phy_enable_wrapper`:
    // `phy_wifi_enable_set(1)`). The open has set it already: `phy_bb_init`
    // (the registration) and `phy_wakeup_init` (the wake) each call
    // `phy_wifi_enable_set(1)` (BLOB_S31_WIFI_BB_CFG_WRITERS_20261214;
    // `cargo vendor-run registration` and `wake`). A build with neither
    // this write nor the wake's (HW_S31_PHY_MARKS_20261223) held the bit
    // after the registration and after five wakes, and received as the
    // others. Not known: other boards; it stays until the owner's word.
    oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(&mut clocked.hardware())
        .set_wifi(oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Enabled);
    *rf = RfState::Open(channel);
    Ok(phy)
}

impl<'g, 'a, T, P> RfOpen<'g, 'a, T, P>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    /// The PHY's registers while RF is open: a probe's reading of what the
    /// hardware holds.
    pub fn hardware(&mut self) -> PhyHardware<'_, P> {
        self.place.module.clocked().into_hardware()
    }

    /// MEASURE (762/3, not for a merge): one analog byte, none where no host serves the block or the
    /// transaction did not end.
    pub fn trial_read_analog(&mut self, block: u8, index: u8) -> Option<u8> {
        let byte = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed(
            crate::analog::i2c::Address::new(block, index),
        )?;
        let timer = self.place.timer;
        let mut record = crate::record::PhyRecord::CLEAN;
        crate::analog::i2c::read_byte(
            timer,
            &mut self.place.module.clocked().into_hardware(),
            byte,
            &mut record,
            crate::record::WaitSite::RxGain,
        )
        .ok()
    }

    /// Select the Wi-Fi channel: `phy_chip_set_chan`, over the PHY's own
    /// registers. It touches no register of the MAC's but the PHY's own word in
    /// its block: a MAC that runs is quiet around it, which is its port's.
    ///
    /// # Errors
    ///
    /// The channel's. RF is out, so no view names a channel the hardware does
    /// not hold.
    pub fn select_channel<O: PhyObserver>(
        self,
        mut sensor: Settled<'_, '_, SensorSupply<P>, impl oer_portable_time_contracts_clock::Clock>,
        request: ChannelRequest,
        observer: &mut O,
    ) -> Result<Self, PhyFault> {
        let Self { place, .. } = self;
        place.rf = RfState::Out;
        {
            let mut clocked = place.module.clocked();
            super::channel::channel::<_, _, _>(
                place.timer,
                &mut clocked.sensed(sensor.reader()),
                observer,
                &mut place.state,
                crate::analog::pbus::ForceTxRxDepth::Outermost,
                request,
            )?;
        }
        place.rf = RfState::Open(request);
        Ok(Self {
            place,
            channel: request,
        })
    }

    /// Measure the temperature for a tracking pass: the sensor read once
    /// (the vendor's last child of `phy_param_track_tot`, made before the
    /// pass here), its value and window kept in the state as the record of
    /// what was measured and when, and given as the [`Measured`] a decision
    /// is made on. The children of the pass read the temperature from the
    /// state, which this writes.
    ///
    /// # Errors
    ///
    /// The reading's: the sensor's wait ran out, its site in the record. RF
    /// stays open; nothing of the pass ran.
    pub fn measure_temperature<O: PhyObserver>(
        &mut self,
        mut sensor: Settled<'_, '_, SensorSupply<P>, impl oer_portable_time_contracts_clock::Clock>,
        observer: &mut O,
    ) -> Result<Measured, PhyFault> {
        let PhyPlace {
            module,
            state,
            timer,
            ..
        } = &mut *self.place;
        let mut clocked = module.clocked();
        super::pass::measure(
            *timer,
            &mut clocked.sensed(sensor.reader()),
            state,
            observer,
        )
    }

    /// Run one tracking pass with the protocols running, as the vendor's
    /// `phy_param_track_tot` does under its PHY lock, each branch as
    /// `decided` names it: the guard's domain serializes the radio, and the
    /// tracking graph brackets its RF-sensitive regions with the
    /// grant-protect request. The pass's instant is the state's last
    /// tracking.
    ///
    /// A plain function: every child of the pass is one, and no wait leaves
    /// through the timer; the caller's level is held off for the pass's
    /// length.
    ///
    /// # Errors
    ///
    /// A child's. RF is out.
    pub fn track<O: PhyObserver>(
        self,
        mut sensor: Settled<'_, '_, SensorSupply<P>, impl oer_portable_time_contracts_clock::Clock>,
        mut observer: O,
        decided: Decided,
    ) -> Result<(Self, PhyParamTrackingOutcome), PhyFault> {
        let Self { place, channel } = self;
        place.rf = RfState::Out;
        let PhyPlace {
            module,
            state,
            timer,
            ..
        } = &mut *place;
        let timer = *timer;
        let outcome = {
            let mut clocked = module.clocked();
            let mut protecting = clocked.protecting();
            let mut loan = protecting.loan();
            let (registers, grant) = loan.hardware_and_grant();
            let mut grant = super::Arbiter::<P>(grant);
            let mut registers = oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware::new(
                registers.reborrow(),
                sensor.reader(),
            );
            super::pass::pass::<_, _, _, _>(
                timer,
                &mut registers,
                &mut grant,
                &mut observer,
                state,
                channel,
                decided,
            )?
        };
        state.mark_tracked(oer_portable_time_contracts_clock::Clock::now(timer));
        place.rf = RfState::Open(channel);
        Ok((Self { place, channel }, outcome))
    }
}

impl<'g, 'a, T, P> RfOpen<'g, 'a, T, P>
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    /// Close RF: the last `esp_phy_disable`. The temperature preflight (over
    /// the settled `sensor`, which this operation takes) and `phy_close_rf` run
    /// and `PHY` is released; the sensor's switch-off (`phy_xpd_tsens`, the
    /// override's release) is its owner's, after this close. The
    /// registration stays, for [`RfClosed::wake`].
    ///
    /// # Errors
    ///
    /// The temperature observation's or the close's. RF is out, and the
    /// module's clocks stay held for the take-down.
    pub fn close(
        self,
        mut sensor: Settled<'_, '_, SensorSupply<P>, impl oer_portable_time_contracts_clock::Clock>,
    ) -> Result<RfClosed<'g, 'a, T, P>, PhyFault> {
        let Self { place, channel } = self;
        place.rf = RfState::Out;
        let PhyPlace {
            module,
            state,
            timer,
            ..
        } = &mut *place;
        let timer = *timer;
        let mut clocked = module.clocked();
        {
            let mut registers = clocked.sensed(sensor.reader());
            // REDUNDANT: `WIFI_ENABLE` written 0 at the close's start, as
            // ESP-IDF's adapter does before `esp_phy_disable`
            // (`esp_phy_disable_wrapper`: `phy_wifi_enable_set(0)`). The close
            // writes it 0 again inside `phy_xpd_rf_new` (the RF baseband
            // control's clear; BLOB_S31_WIFI_BB_CFG_WRITERS_20261214). A build
            // without it (HW_S31_PHY_MARKS_20261223) closed and woke RF five
            // times with the same temperature DAC, words and traffic. Not
            // known: other boards, and a frame in the air at the close's start;
            // it stays until the owner's word.
            oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(&mut registers)
                .set_wifi(oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Disabled);
            radio_lifecycle::observe_temperature_with_hal(timer, &mut registers, state)?;
            // The override's release of the sensor after `phy_close_rf`
            // is the sensor's owner's, after this close.
            radio_lifecycle::execute_rf_close_with_hal::<_>(
                timer,
                &mut registers,
                state.record_mut(),
            )?;
        }
        clocked.release();
        place.rf = RfState::Closed(channel);
        Ok(RfClosed { place, channel })
    }
}

impl<'g, 'a, T, P> RfClosed<'g, 'a, T, P>
where
    T: oer_portable_time_contracts_clock::Timer
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    P: RadioPlaces,
{
    /// Wake RF from the retained registration: a later first
    /// `esp_phy_enable`. `PHY` and `PHY_CALIBRATION` are held again;
    /// `phy_wakeup_init` restores the registration without calibration, on
    /// the channel RF was closed on, and `PHY_CALIBRATION` is released,
    /// whatever the wake's outcome. The owner asks
    /// [`crate::owner::tracking_due`] after it.
    ///
    /// # Errors
    ///
    /// The wake's. RF is out, and the module's clocks stay held for the
    /// take-down.
    pub async fn wake(self) -> Result<RfOpen<'g, 'a, T, P>, PhyFault> {
        let Self { place, channel } = self;
        place.rf = RfState::Out;
        {
            let PhyPlace {
                module,
                state,
                timer,
                ..
            } = &mut *place;
            let mut clocked = module.clocked();
            let mut calibrating = clocked.calibrating();
            let woken = radio_lifecycle::execute_rf_wake_with_hal(
                *timer,
                &mut calibrating.hardware(),
                state,
                channel,
            )
            .await;
            drop(calibrating);
            woken?;
            // REDUNDANT: `WIFI_ENABLE` written 1 at the open's end, as
            // ESP-IDF's adapter does after `esp_phy_enable`
            // (`esp_phy_enable_wrapper`: `phy_wifi_enable_set(1)`). The open
            // has set it already: `phy_bb_init` (the registration) and
            // `phy_wakeup_init` (the wake) each call `phy_wifi_enable_set(1)`
            // (BLOB_S31_WIFI_BB_CFG_WRITERS_20261214; `cargo vendor-run
            // registration` and `wake`). The build with neither this write nor
            // the registration's (HW_S31_PHY_MARKS_20261223) held the bit
            // after five wakes (`register`'s mark). Not known: other boards;
            // it stays until the owner's word.
            oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(&mut clocked.hardware())
                .set_wifi(oer_soc_espressif_esp32s31_hal::types::PhyWifiEnable::Enabled);
        }
        place.rf = RfState::Open(channel);
        Ok(RfOpen { place, channel })
    }
}

/// The take-down's hardware, the guard's destructor, in the reverse of the
/// set-up's order, inside the module's take-down frame
/// ([`PhyModule::take_down`]):
///
/// 1. the frame has the PHY's module clock on (RF closed: it switches it on), so the PHY's registers
///    are clocked for the writes. A calibration's level wrote its fields' known values back at its
///    own end, and a pass's request to the arbiter ended with its guard, both inside the operation
///    that made them;
/// 2. the close's edges (`phy_close_rf`), each of them;
/// 3. the PHY's own power, enable and reset fields are written off
///    (`own_fields::switch_off`); configuration is the next take's;
/// 4. the frame releases the PHY's module, which this function has no way to leave out. The
///    calibration's ended with its own guard.
///
/// No wait but the bounded settles of its writes, and no refusal: a write
/// that misses its bound is in the answer, and the rest goes on. Generic
/// over the module's placement, so that a host test runs it over a
/// journal.
pub(crate) fn take_down_hardware<P: oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces>(
    timer: &(
         impl oer_portable_time_contracts_clock::Clock
         + oer_portable_time_contracts_settle::SettleCounter
         + crate::wait::WaitTally
         + ?Sized
     ),
    module: &mut PhyModule<'_, P>,
) -> PhyTakeDown {
    let close_control =
        module.take_down(|registers| take_down_phy_registers::<_>(timer, registers));
    PhyTakeDown { close_control }
}

/// The PHY's take-down on its registers: every edge of the RF's close (the
/// AGC's disable among them), the PHY's own fields switched off. The sensor is its owner's. No refusal: a write that misses its bound is in the
/// answer, and the rest goes on.
pub(in crate::target_port) fn take_down_phy_registers<
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
>(
    timer: &(
         impl oer_portable_time_contracts_clock::Clock
         + oer_portable_time_contracts_settle::SettleCounter
         + crate::wait::WaitTally
         + ?Sized
     ),
    registers: &mut R,
) -> Written {
    // The take-down's own record: a bus write that missed its bound is in
    // its answer; the close's writes all run whatever one of them met.
    let mut record = crate::record::PhyRecord::CLEAN;
    let close_control =
        match radio_lifecycle::execute_rf_close_with_hal::<_>(timer, registers, &mut record) {
            Ok(()) => Written::Made,
            Err(_) => Written::Missed,
        };
    oer_soc_espressif_esp32s31_hal::radio::phy::own_fields::switch_off(registers);
    close_control
}
