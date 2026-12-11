//! `phy_cal_param_track` as one plain function: the common branch (the
//! D-code, the RX gain and the channel's restore) and the transmit branch
//! (Wi-Fi's TX DC through the power detector and its gain), each run when
//! the temperature has left its reference by the threshold.
//!
//! Each branch's levels are scopes taken down once on every way out
//! ([`crate::scope::within`]), in the reverse of their set-up:
//! - common: the grant protect ⊃ the forced TX/RX ⊃ the Wi-Fi baseband off;
//! - transmit: the grant protect ⊃ the hardware frequency control off ⊃ the
//!   forced TX/RX ⊃ the forced digital gain ⊃ the baseband off ⊃ the
//!   baseband channel at bandwidth 0.
//!
//! The grant's take-down writes the TX gain compensation's restore first,
//! then releases the request: the vendor's `g_phyFuns[48](1)` before
//! `phy_release_grant_protect`, in both branches.
//!
//! SOURCE: libphy `phy_cal_param_track` (Blobray `function-records`, pin
//! `esp32s31/libphy`; tasks/622, "the tracking's vendor failure path"): the
//! root reads no child's answer, so the vendor has no failure path here.
//! Every failure is one of our bounded waits; the take-downs that follow
//! it are ours, and none of the vendor's is skipped.
//!
//! Each result is written into the state's place when its procedure gives
//! it: the D-code's codes, the RX gain's tables, the channel and its
//! temperature, the TX DC's rows; a branch's reference temperature once
//! the branch has ended, so a branch that ended is not run again at the
//! same delta. No commit at the end, no rollback: a pass that fails
//! leaves its caller no PHY (`track` takes `RfOpen` and gives back only
//! the failure, `tests/chip-ui/no_operation_with_a_guard_a_failed_pass_dropped.rs`),
//! so no word a failed branch half wrote is ever read, and its trace ends
//! with the take-downs above (`journal_tests::tracking`).

use core::convert::Infallible;

use oer_chips_esp32s31_hal::{
    system::owner::{PhyInitializationAccess, SharedPhyContext},
    types::{BasebandMode, PhyBbpllCalibration, PhyForcedDigitalGain, PhyGainMemoryEntry},
};

use super::{ObserverSlot, PhyGrantProtectPort, PhyTargetObserver};
use crate::{
    analog::pbus::{ForceTxRx, PhyForceTxRxDepth},
    channel::ChannelRequest,
    executor::wait::PhyShortDelay,
    record::WaitSite,
    scope::{Level, within},
    state::PhyState,
    target_executor::PhyTargetPortError,
    tracking::calibration::PhyCalibrationTrackingFailure as Failure,
    tracking::parameters::CalibrationProgress,
};

/// What ends a pass before its end: the radio's failure, its site in the
/// record, or the port's (the grant's request, the power detector's
/// restore slot).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    Failure(Failure),
    Port(PhyTargetPortError),
}

impl From<Infallible> for Stop {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

impl From<PhyTargetPortError> for Stop {
    fn from(error: PhyTargetPortError) -> Self {
        Self::Port(error)
    }
}

/// The grant protect: requested at its set-up; at its take-down the TX
/// gain compensation restored, then the request released.
struct Granted<'r, 'g, R, G> {
    registers: &'r mut R,
    grant: &'g mut G,
}

impl<R: SharedPhyContext, G: PhyGrantProtectPort> Level for Granted<'_, '_, R, G> {
    type Fault = PhyTargetPortError;

    fn set_up(&mut self) -> Result<(), PhyTargetPortError> {
        self.grant.set_grant_protect(true)
    }

    fn take_down(&mut self) -> Option<PhyTargetPortError> {
        oer_chips_esp32s31_hal::radio::phy::baseband::restore_tx_gain_compensation(self.registers);
        self.grant.set_grant_protect(false).err()
    }
}

/// The grant protect of the TX power's gain publication: requested at its
/// set-up, released at its take-down, with no TX-gain compensation
/// restore (`phy_wifi_set_tx_gain_new` has none, unlike
/// `phy_cal_param_track`).
struct Protected<'r, 'g, R, G> {
    registers: &'r mut R,
    grant: &'g mut G,
}

impl<R, G: PhyGrantProtectPort> Level for Protected<'_, '_, R, G> {
    type Fault = PhyTargetPortError;

    fn set_up(&mut self) -> Result<(), PhyTargetPortError> {
        self.grant.set_grant_protect(true)
    }

    fn take_down(&mut self) -> Option<PhyTargetPortError> {
        self.grant.set_grant_protect(false).err()
    }
}

/// The BBPLL's calibration enabled, disabled at its take-down.
struct BbpllCalibration<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyContext> Level for BbpllCalibration<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
            self.registers,
            PhyBbpllCalibration::Enabled,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
            self.registers,
            PhyBbpllCalibration::Disabled,
        );
        None
    }
}

/// The forced TX/RX of the branch's outermost pair.
struct Forced<'r, 'k, D, K: ?Sized, R> {
    counter: &'k K,
    registers: &'r mut R,
    delay: core::marker::PhantomData<D>,
}

impl<D, K, R> Level for Forced<'_, '_, D, K, R>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        crate::analog::pbus::force_txrx::<D, _>(self.counter, self.registers, ForceTxRx::Hold);
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        crate::analog::pbus::force_txrx::<D, _>(self.counter, self.registers, ForceTxRx::Release);
        None
    }
}

/// The Wi-Fi baseband off: disabled at its set-up, the MAC's baseband
/// enabled at its take-down.
struct BasebandOff<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for BasebandOff<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::disable_wifi(self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::enable_mac_baseband(self.registers);
        None
    }
}

/// The hardware frequency control off: the baseband in its calibration
/// mode, idle again at its take-down.
struct HardwareFrequencyOff<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyContext> Level for HardwareFrequencyOff<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Calibration,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Idle,
        );
        None
    }
}

/// The forced digital gain, both at the vendor's -120.
struct DigitalGain<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyContext> Level for DigitalGain<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Enabled,
            -120,
            -120,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Disabled,
            -120,
            -120,
        );
        None
    }
}

/// The baseband channel at bandwidth 0, the channel's own bandwidth again
/// at its take-down.
struct BandwidthZero<'r, R> {
    registers: &'r mut R,
    cbw: u8,
}

impl<R: SharedPhyContext> Level for BandwidthZero<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::configure_channel_cbw(self.registers, 0);
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::frequency::configure_channel_cbw(
            self.registers,
            self.cbw.into(),
        );
        None
    }
}

/// The longest the RFPLL's correction waits: the hardware frequency
/// control's 2 µs and the tracking's search; the grant, the memory's
/// correction and the take-downs wait on nothing.
#[cfg(test)]
pub(crate) const RFPLL_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(2 + crate::analog::rfpll::TRACK_CAP_BOUND.as_micros());

/// The longest the TX power waits: its force and its release; the BBPLL
/// calibration, the grant and the 32 records wait on nothing.
#[cfg(test)]
pub(crate) const TX_POWER_TRACKING_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(2 * crate::analog::pbus::FORCE_TXRX_BOUND.as_micros());

/// The longest the common branch waits: its force and its release, the
/// PBUS clear, the D-code, the RX gain and the channel's restore nested in
/// its pair.
#[cfg(test)]
pub(crate) const COMMON_BRANCH_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        2 * crate::analog::pbus::FORCE_TXRX_BOUND.as_micros()
            + crate::analog::pbus::PBUS_CLEAR_BOUND.as_micros()
            + crate::analog::dcode::DCODE_BOUND.as_micros()
            + crate::rx::gain::RX_GAIN_BOUND.as_micros()
            + super::channel::NESTED_STRETCH.as_micros(),
    );

/// The longest the transmit branch waits: the hardware frequency control's
/// 2 µs, its force and its release, the PBUS clear, the TX DC through the
/// power detector and the gain pair's force again.
#[cfg(test)]
pub(crate) const TRANSMIT_BRANCH_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        2 + 3 * crate::analog::pbus::FORCE_TXRX_BOUND.as_micros()
            + crate::analog::pbus::PBUS_CLEAR_BOUND.as_micros()
            + crate::tx::dc_power_detector::TX_DC_PWDET_BOUND.as_micros(),
    );

/// `phy_rfpll_cap_track_new` as one plain function: whether the capacitor's
/// correction ran.
///
/// The decision is `tracking::rfpll::Request::is_due` (the temperature's
/// distance from the RFPLL's reference against the threshold). When due,
/// the levels, each taken down once on every way out: the grant protect ⊃
/// the hardware frequency control off (`phy_dis_hw_set_freq_new`: the
/// calibration mode, its 2 µs, the boundary observed) ⊃ the capacitor's
/// search (`phy_rfpll_cap_init_cal_track`) and, for a non-zero delta, the
/// frequency memory's correction (`phy_pll_cap_mem_update`). After the
/// take-downs (`phy_en_hw_set_freq_new`, `phy_release_grant_protect`) the
/// temperature becomes the RFPLL's reference.
///
/// SOURCE: libphy `phy_rfpll_cap_track_new` and
/// `phy_rfpll_cap_correct_track` (Blobray `function-records`, pin
/// `esp32s31/libphy`). No wait leaves through the timer: the settles are
/// 2 µs and 5 µs, each bus wait an observation settle of its own.
///
/// # Errors
///
/// The grant's request, or the bus's fault on a wait that ran out (its
/// site in the record), after the take-downs of the levels it had opened;
/// the reference stays the one before.
pub fn rfpll<D, K, R, G>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    state: &mut PhyState,
    threshold: Option<u8>,
) -> Result<bool, PhyTargetPortError>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
    G: PhyGrantProtectPort,
{
    let request = state.rfpll_tracking_request(threshold);
    if !request.is_due() {
        return Ok(false);
    }
    within(
        Protected { registers, grant },
        |protected: &mut Protected<'_, '_, R, G>| {
            within(
                HardwareFrequencyOff {
                    registers: &mut *protected.registers,
                },
                |frequency: &mut HardwareFrequencyOff<'_, R>| {
                    D::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
                    oer_chips_esp32s31_hal::radio::phy::frequency::observe_software_frequency_boundary(
                        frequency.registers,
                    );
                    let search = crate::analog::rfpll::track_cap::<D, _>(
                        counter,
                        frequency.registers,
                        state.record_mut(),
                        WaitSite::TrackingRfpll,
                    )?;
                    if search.delta() != 0 {
                        crate::analog::frequency::cap_memory(
                            frequency.registers,
                            crate::analog::frequency::PhyFrequencyCapMemoryRequest {
                                correction:
                                    crate::analog::frequency::PhyFrequencyCapCorrection::from_delta(
                                        search.delta(),
                                    ),
                                current_channel: request.current_channel,
                            },
                        );
                    }
                    Ok::<(), PhyTargetPortError>(())
                },
            )
        },
    )?;
    state.commit_rfpll_tracking(request.current_temperature);
    Ok(true)
}

/// `phy_wifi_track_tx_power_new` → `phy_txpwr_cal_track_new` for Wi-Fi as
/// one plain function: whether the gain base changed and was published.
///
/// The decision is `tracking::power`'s. On a change the levels, each
/// taken down once on every way out: the BBPLL calibration ⊃ the grant
/// protect ⊃ the forced TX/RX ⊃ the 32 gain records of Wi-Fi's bank from
/// the table memory's base. After the take-downs the tracking's temperature
/// and gain base are written into the state. The vendor writes them
/// before the publication, which cannot fail there; ours can (the grant's
/// request), and a state written first would then hold a base the
/// hardware does not have, which no later pass mends until the
/// temperature moves again. The records do not depend on the order: the
/// generator takes the base as its argument and reads Wi-Fi's TX results
/// alone.
///
/// SOURCE: libphy `phy_txpwr_cal_track_new` (`phy_bbpll_cal(1)`, the
/// state's writes, `phy_wifi_set_tx_gain_new`, `phy_bbpll_cal(0)` as its
/// tail) and `phy_wifi_set_tx_gain_new` (`phy_acquire_grant_protect`,
/// `phy_force_txrx_off_new(1)`, `phy_set_tx_gain_mem_new(0, 32, ..)`,
/// `phy_force_txrx_off_new(0)`, `phy_release_grant_protect`; Blobray
/// `function-records`, pin `esp32s31/libphy`). The vendor skips the
/// publication when the byte at `phy_param+7` is set; its initial data
/// leaves it clear. No wait leaves through the timer: the force's settles
/// are 1 µs each.
///
/// # Errors
///
/// The grant's request, or a generated record whose seed row neither
/// pinned profile selects (`UnexpectedBinding`, as before), after the
/// take-downs of the levels it had opened; the state keeps the base and
/// the reference it had. A failure in the middle of the publication
/// leaves Wi-Fi's bank half-written: the pass ends with it and its caller
/// (`owner::track`) is left no PHY, so the bank is written whole again
/// only by a new registration.
pub fn tx_power<D, K, R, G>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    state: &mut PhyState,
) -> Result<bool, PhyTargetPortError>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
    G: PhyGrantProtectPort,
{
    let channel = state.current_wifi_channel();
    let decision = crate::tracking::power::decide_tx_power_tracking(
        crate::tracking::power::PhyTxPowerTrackingRequest {
            enabled: true,
            wifi_channel: channel,
        },
        state.tx_power_tracking_parameters(),
    );
    if !decision.update_required {
        return Ok(false);
    }
    within(
        BbpllCalibration { registers },
        |calibration: &mut BbpllCalibration<'_, R>| {
            within(
                Protected {
                    registers: &mut *calibration.registers,
                    grant,
                },
                |protected: &mut Protected<'_, '_, R, G>| {
                    within(
                        Forced::<D, _, _> {
                            counter,
                            registers: &mut *protected.registers,
                            delay: core::marker::PhantomData,
                        },
                        |forced: &mut Forced<'_, '_, D, K, R>| {
                            publish_wifi_gain(forced.registers, state, channel, decision.gain_base)
                        },
                    )
                },
            )
        },
    )?;
    state.set_tx_power_tracking(decision.gain_base);
    Ok(true)
}

/// Wi-Fi's 32 gain records, generated for `channel` at `gain_base` and
/// written from the table memory's base (bank 0).
fn publish_wifi_gain<R: SharedPhyContext>(
    registers: &mut R,
    state: &PhyState,
    channel: u16,
    gain_base: i8,
) -> Result<(), PhyTargetPortError> {
    let mut generator = state.tracking_gain_generator(channel, gain_base);
    let base = oer_chips_esp32s31_hal::radio::phy::memory::read_table_memory_base_index(registers);
    for entry in 0..32u8 {
        let value = crate::channel::next_wifi_tx_gain(&mut generator);
        // The quartet of the general seed view; both pinned profiles select
        // its seed rows, and a record of another row is refused.
        let (seed, config) = state
            .tracking_gain_seed(value.gain_64)
            .ok_or(PhyTargetPortError::UnexpectedBinding)?;
        oer_chips_esp32s31_hal::radio::phy::memory::program_gain_memory_entry(
            registers,
            PhyGainMemoryEntry::transmit(
                base.wrapping_add(entry),
                value.gain_72,
                value.gain_64,
                value.gain_32,
                seed,
                config,
            ),
        );
    }
    Ok(())
}

/// One pass of the calibration tracking over `state`'s places, the
/// threshold overridden by `threshold` where it is some: the branches that
/// ran to their end.
///
/// SOURCE: libphy `phy_cal_param_track`.
///
/// # Errors
///
/// The branch's failure, its site in the record, after the take-downs of
/// the scopes it had opened; the transmit branch does not run after a
/// failed common branch.
pub fn calibration<D, K, R, G, O>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    threshold: Option<u8>,
) -> Result<CalibrationProgress, Stop>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyTargetObserver,
{
    let mut progress = CalibrationProgress::default();
    if state
        .calibration_tracking_parameters(threshold)
        .decision()
        .common
        .is_due()
    {
        common::<D, _, _, _, _>(counter, registers, grant, observer, state)?;
        observer.pass_mark(super::PassMark::CommonEnd, counter.sample());
        state.commit_common_reference();
        progress.common = true;
    }
    // The second delta reads the temperature the common branch's channel
    // wrote, as the vendor's reads `phy_param[0]` after its restore.
    if state
        .calibration_tracking_parameters(threshold)
        .decision()
        .transmit
        .is_due()
    {
        transmit::<D, _, _, _, _>(counter, registers, grant, observer, state)?;
        observer.pass_mark(super::PassMark::TransmitEnd, counter.sample());
        state.commit_transmit_reference();
        progress.transmit = true;
    }
    Ok(progress)
}

/// The common branch: the PBUS clear and the D-code under the force, the
/// RX gain and the channel's restore under the baseband off.
fn common<D, K, R, G, O>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyTargetObserver,
{
    within(
        Granted { registers, grant },
        |granted: &mut Granted<'_, '_, R, G>| {
            within(
                Forced::<D, _, _> {
                    counter,
                    registers: &mut *granted.registers,
                    delay: core::marker::PhantomData,
                },
                |forced: &mut Forced<'_, '_, D, K, R>| {
                    pbus_clear::<D, _, _>(counter, forced.registers, state)?;
                    observer.pass_mark(super::PassMark::CommonPbusClear, counter.sample());
                    let codes = crate::analog::dcode::dcode::<D, _>(
                        counter,
                        forced.registers,
                        state.record_mut(),
                        WaitSite::TrackingDcode,
                    )
                    .map_err(|fault| Stop::Failure(Failure::Dcode(fault)))?;
                    state.apply_dcode_outcome(codes);
                    observer.pass_mark(super::PassMark::CommonDcode, counter.sample());
                    within(
                        BasebandOff {
                            registers: &mut *forced.registers,
                        },
                        |off: &mut BasebandOff<'_, R>| {
                            rx_gain::<D, _, _>(counter, off.registers, state)?;
                            observer.pass_mark(super::PassMark::CommonRxGain, counter.sample());
                            let request = ChannelRequest {
                                channel_or_frequency: state.current_wifi_channel(),
                                cbw: state.current_wifi_channel_bandwidth(),
                            };
                            // The common branch holds the outermost pair; the
                            // restore's pairs are nested in it.
                            crate::target_port::channel::channel::<D, _, _, _>(
                                counter,
                                off.registers,
                                observer,
                                state,
                                PhyForceTxRxDepth::OUTERMOST.nested(),
                                request,
                            )
                            .map(|_| {
                                observer
                                    .pass_mark(super::PassMark::CommonChannel, counter.sample());
                            })
                            .map_err(|failure| Stop::Failure(Failure::Channel(failure)))
                        },
                    )
                },
            )
        },
    )
}

/// The transmit branch: the hardware frequency control off and its 2 µs
/// settle, then under the force and the forced gain the PBUS clear, and
/// under the baseband off at bandwidth 0 the TX DC through the power
/// detector, the gain published from its rows and the gain pair's force
/// again.
fn transmit<D, K, R, G, O>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyTargetObserver,
{
    let cbw = state.current_wifi_channel_bandwidth();
    within(
        Granted { registers, grant },
        |granted: &mut Granted<'_, '_, R, G>| {
            within(
                HardwareFrequencyOff {
                    registers: &mut *granted.registers,
                },
                |frequency: &mut HardwareFrequencyOff<'_, R>| {
                    D::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
                    oer_chips_esp32s31_hal::radio::phy::frequency::observe_software_frequency_boundary(
                        frequency.registers,
                    );
                    within(
                        Forced::<D, _, _> {
                            counter,
                            registers: &mut *frequency.registers,
                            delay: core::marker::PhantomData,
                        },
                        |forced: &mut Forced<'_, '_, D, K, R>| {
                            within(
                                DigitalGain {
                                    registers: &mut *forced.registers,
                                },
                                |gain: &mut DigitalGain<'_, R>| {
                                    pbus_clear::<D, _, _>(counter, gain.registers, state)?;
                                    observer.pass_mark(
                                        super::PassMark::TransmitPbusClear,
                                        counter.sample(),
                                    );
                                    within(
                                        BasebandOff {
                                            registers: &mut *gain.registers,
                                        },
                                        |off: &mut BasebandOff<'_, R>| {
                                            within(
                                                BandwidthZero {
                                                    registers: &mut *off.registers,
                                                    cbw,
                                                },
                                                |zero: &mut BandwidthZero<'_, R>| {
                                                    tx_dc_and_gain::<D, _, _, _>(
                                                        counter,
                                                        zero.registers,
                                                        observer,
                                                        state,
                                                    )
                                                    .map(|done| {
                                                        observer.pass_mark(
                                                            super::PassMark::TransmitTxDcAndGain,
                                                            counter.sample(),
                                                        );
                                                        done
                                                    })
                                                },
                                            )
                                        },
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    )
}

/// The PBUS clear of a branch.
fn pbus_clear<D, K, R>(counter: &K, registers: &mut R, state: &mut PhyState) -> Result<(), Stop>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    crate::analog::pbus::pbus_clear::<D, _>(
        counter,
        registers,
        state.record_mut(),
        WaitSite::TrackingPbusClear,
    )
    .map_err(|_| Stop::Failure(Failure::PbusClearTimedOut))
}

/// The RX gain, whole, over the state's tables: written in their place, as
/// the registration's. Its common reference is the branch's, written at the
/// branch's end.
fn rx_gain<D, K, R>(counter: &K, registers: &mut R, state: &mut PhyState) -> Result<(), Stop>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    let parameters = state.rx_gain_init_parameters();
    let (tables, record) = state.rx_gain_tables_and_record();
    crate::rx::gain::rx_gain::<D, K, R>(counter, registers, parameters, tables, record)
        .map(|_| ())
        .map_err(|fault| Stop::Failure(Failure::RxGain(fault)))
}

/// Under the baseband off at bandwidth 0: the TX DC through the power
/// detector over the state's rows in their place, the gain published from
/// them, and the gain pair's force again (its leave at depth one).
fn tx_dc_and_gain<D, K, R, O>(
    counter: &K,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
    O: PhyTargetObserver,
{
    let slot = ObserverSlot::new(observer);
    let (dc, record) = state.tx_dc_and_record();
    // The search revises the power detector's rows in their place; its
    // count of measurements has no reader.
    let _measurements = super::calibration::tx_dc_pwdet::<D, _, _>(
        counter,
        registers,
        dc,
        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
        &mut super::calibration::Conversions(&slot),
        record,
    )?
    .map_err(|fault| Stop::Failure(Failure::TxDcPwdet(fault)))?;
    // DATUM: the gain image, 186 bytes, built in this frame from the
    // state's places, the new rows among them, and published whole.
    let image =
        state.wifi_tracking_gain_image(state.current_wifi_channel(), state.wifi_tx_gain_base());
    crate::hardware::publish_phy_tx_gain_memory_timed(counter, registers, false, &image);
    if let Some(force) = PhyForceTxRxDepth::OUTERMOST.nested().leave() {
        crate::analog::pbus::force_txrx::<D, _>(counter, registers, force);
    }
    Ok(())
}
