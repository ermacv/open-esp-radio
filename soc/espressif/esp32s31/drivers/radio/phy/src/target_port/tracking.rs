//! `phy_cal_param_track` as one plain function: the common branch (the
//! D-code, the RX gain and the channel's restore) and the transmit branch
//! (Wi-Fi's TX DC through the power detector and its gain), each run when
//! the pass's decision names it.
//!
//! Each branch's levels are scopes taken down once on every way out
//! ([`crate::scope::within`]), in the reverse of their set-up:
//! - common: the grant protect ⊃ the forced TX/RX ⊃ the Wi-Fi baseband off;
//! - transmit: the grant protect ⊃ the hardware frequency control off ⊃ the
//!   forced TX/RX ⊃ the forced digital gain ⊃ the baseband off ⊃ the
//!   baseband channel at bandwidth 0.
//!
//! The grant protect is the HAL's guard (`PhyGrantProtectPort::protect`);
//! inside it a level whose take-down restores the TX gain compensation, so
//! the restore comes before the release: the vendor's `g_phyFuns[48](1)`
//! before `phy_release_grant_protect`, in both branches.
//!
//! SOURCE: libphy `phy_cal_param_track` (Blobray `function-records`, pin
//! `esp32s31/libphy`): the
//! root reads no child's answer, so the vendor has no failure path here.
//! Every failure is one of our bounded waits; the take-downs that follow
//! it are ours, and none of the vendor's is skipped.
//!
//! Each result is written into the state's place when its procedure gives
//! it: the D-code's codes, the RX gain's tables, the channel and its
//! temperature, the TX DC's rows; a branch's reference temperature once
//! the branch has ended, so a branch that ended is not run again at the
//! same delta. No commit at the end, no rollback: a pass that fails
//! leaves RF out (`journal_tests::owner`'s
//! `a_failed_pass_leaves_the_phy_up_and_offers_nothing`), so no operation
//! runs over a word a failed branch half wrote: the next is a registration,
//! which writes the state whole. The failed pass's trace ends
//! with the take-downs above (`journal_tests::tracking`).

use core::convert::Infallible;

use oer_soc_espressif_esp32s31_hal::{
    system::owner::{PhyInitializationAccess, SharedPhyAccess, SharedPhyContext},
    types::{BasebandMode, PhyBbpllCalibration, PhyForcedDigitalGain, PhyGainMemoryEntry},
};

use super::{ObserverSlot, PhyGrantProtectPort, PhyObserver};
use crate::{
    analog::pbus::{ForceTxRx, ForceTxRxDepth},
    fault::PhyFault,
    record::WaitSite,
    scope::{Level, within},
    state::PhyState,
    tracking::parameters::CalibrationProgress,
};

/// The TX gain compensation restored at its take-down: the grant's
/// take-down's first write, inside the grant's guard.
struct Compensated<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyContext> Level for Compensated<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::restore_tx_gain_compensation(
            self.registers,
        );
        Ok(())
    }
}

/// The BBPLL's calibration enabled, disabled at its take-down.
struct BbpllCalibration<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyContext> Level for BbpllCalibration<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
            self.registers,
            PhyBbpllCalibration::Enabled,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
            self.registers,
            PhyBbpllCalibration::Disabled,
        );
        Ok(())
    }
}

/// The forced TX/RX of the branch's outermost pair.
struct Forced<'r, 'k, K: ?Sized, R> {
    counter: &'k K,
    registers: &'r mut R,
}

impl<K, R> Level for Forced<'_, '_, K, R>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        crate::analog::pbus::force_txrx::<_>(self.counter, self.registers, ForceTxRx::Hold);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::analog::pbus::force_txrx::<_>(self.counter, self.registers, ForceTxRx::Release);
        Ok(())
    }
}

/// The Wi-Fi baseband off: disabled at its set-up, the MAC's baseband
/// enabled at its take-down.
struct BasebandOff<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for BasebandOff<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::disable_wifi(self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::enable_mac_baseband(self.registers);
        Ok(())
    }
}

/// `phy_dis_hw_set_freq_new`, whole but for its read of the MAC's microsecond
/// counter: the baseband in its calibration mode, 2 µs, then the read of the frequency
/// memory's number word. The vendor reads the counter before that word and drops the
/// value: a stated difference of the pair `cargo vendor-run pair dis-hw-set-freq`.
pub fn disable_hardware_frequency<K, R>(counter: &K, registers: &mut R)
where
    K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
    R: SharedPhyAccess,
{
    use oer_soc_espressif_esp32s31_hal::radio::phy::frequency;
    frequency::set_baseband_mode(registers, BasebandMode::Calibration);
    crate::wait::short_settle(counter, crate::wait::SETTLE_TWO_MICROS);
    frequency::observe_software_frequency_boundary(registers);
}

/// The hardware frequency control off ([`disable_hardware_frequency`]), idle again at its
/// take-down.
struct HardwareFrequencyOff<'k, 'r, K: ?Sized, R> {
    counter: &'k K,
    registers: &'r mut R,
}

impl<K, R> Level for HardwareFrequencyOff<'_, '_, K, R>
where
    K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
    R: SharedPhyContext,
{
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        disable_hardware_frequency(self.counter, self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::set_baseband_mode(
            self.registers,
            BasebandMode::Idle,
        );
        Ok(())
    }
}

/// The forced digital gain, both at the vendor's -120.
struct DigitalGain<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyContext> Level for DigitalGain<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Enabled,
            -120,
            -120,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_forced_digital_gain(
            self.registers,
            PhyForcedDigitalGain::Disabled,
            -120,
            -120,
        );
        Ok(())
    }
}

/// The baseband channel at bandwidth 0, the channel's own bandwidth again
/// at its take-down.
struct BandwidthZero<'r, R> {
    registers: &'r mut R,
    width: oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth,
}

impl<R: SharedPhyContext> Level for BandwidthZero<'_, R> {
    type SetUpFault = Infallible;
    type TakeDownFault = Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::configure_channel_cbw(
            self.registers,
            oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth::Mhz20,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::frequency::configure_channel_cbw(
            self.registers,
            self.width,
        );
        Ok(())
    }
}

/// The longest the RFPLL's correction waits: the hardware frequency
/// control's 2 µs and the tracking's search; the grant, the memory's
/// correction and the take-downs wait on nothing.
#[cfg(test)]
pub(crate) const RFPLL_BOUND: oer_portable_time_values::Duration = crate::wait::bound::total([
    (1, crate::wait::SETTLE_TWO_MICROS.limit()),
    (1, crate::analog::rfpll::TRACK_CAP_BOUND),
]);

/// The longest the TX power waits: its force and its release; the BBPLL
/// calibration, the grant and the 32 records wait on nothing.
#[cfg(test)]
pub(crate) const TX_POWER_TRACKING_BOUND: oer_portable_time_values::Duration =
    crate::wait::bound::total([(2, crate::analog::pbus::FORCE_TXRX_BOUND)]);

/// The longest the common branch waits: its force and its release, the
/// PBUS clear, the D-code, the RX gain and the channel's restore nested in
/// its pair.
#[cfg(test)]
pub(crate) const COMMON_BRANCH_BOUND: oer_portable_time_values::Duration =
    crate::wait::bound::total([
        (2, crate::analog::pbus::FORCE_TXRX_BOUND),
        (1, crate::analog::pbus::PBUS_CLEAR_BOUND),
        (1, crate::analog::dcode::DCODE_BOUND),
        (1, crate::rx::gain::RX_GAIN_BOUND),
        (1, super::channel::NESTED_STRETCH),
    ]);

/// The longest the transmit branch waits: the hardware frequency control's
/// 2 µs, its force and its release, the PBUS clear, the TX DC through the
/// power detector and the gain pair's force again.
#[cfg(test)]
pub(crate) const TRANSMIT_BRANCH_BOUND: oer_portable_time_values::Duration =
    crate::wait::bound::total([
        (1, crate::wait::SETTLE_TWO_MICROS.limit()),
        (3, crate::analog::pbus::FORCE_TXRX_BOUND),
        (1, crate::analog::pbus::PBUS_CLEAR_BOUND),
        (1, crate::tx::dc_power_detector::TX_DC_PWDET_BOUND),
    ]);

/// `phy_rfpll_cap_track_new` as one plain function: whether the capacitor's
/// correction ran.
///
/// Whether it runs is `branch`, the policy's. When it runs, the levels, each taken down once on every way out: the grant protect ⊃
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
/// The bus's fault on a wait that ran out (its site in the record), after
/// the take-downs of the levels it had opened;
/// the reference stays the one before.
pub fn rfpll<K, R, G>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
    branch: crate::tracking::decision::Branch,
) -> Result<bool, PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
    G: PhyGrantProtectPort,
{
    if let crate::tracking::decision::Branch::Keep = branch {
        return Ok(false);
    }
    let request = state.rfpll_tracking_request(channel);
    let protected = grant.protect();
    let corrected = within(
        HardwareFrequencyOff { counter, registers },
        |frequency: &mut HardwareFrequencyOff<'_, '_, K, R>| {
            let search = crate::analog::rfpll::track_cap::<_>(
                counter,
                frequency.registers,
                state.record_mut(),
                WaitSite::TrackingRfpll,
            )?;
            if search.delta() != 0 {
                crate::analog::frequency::cap_memory(
                    frequency.registers,
                    crate::analog::frequency::PhyFrequencyCapMemoryRequest {
                        correction: crate::analog::frequency::PhyFrequencyCapCorrection::from_delta(
                            search.delta(),
                        ),
                        current: request.current,
                    },
                );
            }
            Ok::<(), PhyFault>(())
        },
    );
    drop(protected);
    corrected?;
    state.commit_rfpll_tracking(request.current_temperature);
    Ok(true)
}

/// `phy_wifi_track_tx_power_new` → `phy_txpwr_cal_track_new` for Wi-Fi as
/// one plain function: whether the gain base changed and was published.
///
/// Whether the gain base is recomputed is `recompute`, the policy's; it is
/// published when it differs (`tracking::power`). On a change the levels, each
/// taken down once on every way out: the BBPLL calibration ⊃ the grant
/// protect ⊃ the forced TX/RX ⊃ the 32 gain records of Wi-Fi's bank from
/// the table memory's base. After the take-downs the tracking's temperature
/// and gain base are written into the state. The vendor writes them
/// before the publication; neither can fail, and the records do not
/// depend on the order: the generator takes the base as its argument and
/// reads Wi-Fi's TX results alone.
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
pub fn tx_power<K, R, G>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
    recompute: crate::tracking::decision::Branch,
) -> bool
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
    G: PhyGrantProtectPort,
{
    let frequency = channel.frequency;
    let decision = crate::tracking::power::decide_tx_power_tracking(
        state.tx_power_tracking_parameters(),
        recompute,
    );
    if !decision.update_required {
        return false;
    }
    let Ok(()) = within(
        BbpllCalibration { registers },
        |calibration: &mut BbpllCalibration<'_, R>| {
            let protected = grant.protect();
            let published = within(
                Forced::<_, _> {
                    counter,
                    registers: &mut *calibration.registers,
                },
                |forced: &mut Forced<'_, '_, K, R>| {
                    publish_wifi_gain(forced.registers, state, frequency, decision.gain_base);
                    Ok::<(), Infallible>(())
                },
            );
            drop(protected);
            published
        },
    );
    state.set_tx_power_tracking(decision.gain_base);
    true
}

/// Wi-Fi's 32 gain records, generated for `frequency` at `gain_base` and
/// written from the table memory's base (bank 0).
fn publish_wifi_gain<R: SharedPhyContext>(
    registers: &mut R,
    state: &PhyState,
    frequency: crate::analog::rfpll::TableFrequency,
    gain_base: i8,
) {
    let mut generator = state.tracking_gain_generator(frequency, gain_base);
    let base =
        oer_soc_espressif_esp32s31_hal::radio::phy::memory::read_table_memory_base_index(registers);
    for entry in 0..32u8 {
        let crate::channel::WifiTxGain { value, row } =
            crate::channel::next_wifi_tx_gain(&mut generator);
        // The quartet of the general seed view: Wi-Fi's middle table holds
        // the three rows both pinned profiles select, and no other.
        let (seed, config) = state.tracking_gain_seed(row);
        oer_soc_espressif_esp32s31_hal::radio::phy::memory::program_gain_memory_entry(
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
}

/// One pass of the calibration tracking over `state`'s places: the common
/// branch when `branches` says it runs, then the transmit branch when it
/// does, both decided before either runs on the measurement
/// `branches.decided_at`, which each commits as its reference. The branches that
/// ran to their end.
///
/// SOURCE: libphy `phy_cal_param_track`. The vendor decides the transmit
/// branch after the common one, on the reading its channel's restore made,
/// and commits that reading; ours decides both on the pass's measurement
/// (the owner's word, 2026-12-14).
///
/// # Errors
///
/// The branch's failure, its site in the record, after the take-downs of
/// the scopes it had opened; the transmit branch does not run after a
/// failed common branch.
pub fn calibration<K, R, G, O>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
    branches: crate::tracking::decision::CalibrationBranches,
) -> Result<CalibrationProgress, crate::fault::PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess
        + SharedPhyContext
        + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyObserver,
{
    use crate::tracking::decision::{Branch, CalibrationBranches};
    let CalibrationBranches {
        common,
        transmit,
        decided_at,
    } = branches;
    let mut progress = CalibrationProgress::default();
    if let Branch::Run = common {
        self::common::<_, _, _, _>(counter, registers, grant, observer, state, channel)?;
        state.commit_common_reference(decided_at);
        progress.common = crate::tracking::parameters::Commit::Committed;
    }
    if let Branch::Run = transmit {
        self::transmit::<_, _, _, _>(counter, registers, grant, observer, state, channel)?;
        state.commit_transmit_reference(decided_at);
        progress.transmit = crate::tracking::parameters::Commit::Committed;
    }
    Ok(progress)
}

/// The common branch: the PBUS clear and the D-code under the force, the
/// RX gain and the channel's restore under the baseband off.
fn common<K, R, G, O>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), crate::fault::PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess
        + SharedPhyContext
        + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyObserver,
{
    let protected = grant.protect();
    let ended = within(
        Compensated { registers },
        |granted: &mut Compensated<'_, R>| {
            within(
                Forced::<_, _> {
                    counter,
                    registers: &mut *granted.registers,
                },
                |forced: &mut Forced<'_, '_, K, R>| {
                    pbus_clear::<_, _>(counter, forced.registers, state)?;
                    let codes = crate::analog::dcode::dcode::<_>(
                        counter,
                        forced.registers,
                        state.record_mut(),
                        WaitSite::TrackingDcode,
                    )?;
                    state.apply_dcode_outcome(codes);
                    within(
                        BasebandOff {
                            registers: &mut *forced.registers,
                        },
                        |off: &mut BasebandOff<'_, R>| {
                            rx_gain::<_, _>(counter, off.registers, state)?;
                            let request = channel;
                            // The common branch holds the outermost pair; the
                            // restore's pairs are nested in it.
                            crate::target_port::channel::channel::<_, _, _>(
                                counter,
                                off.registers,
                                observer,
                                state,
                                ForceTxRxDepth::Outermost.nested(),
                                request,
                            )
                        },
                    )
                },
            )
        },
    );
    drop(protected);
    ended
}

/// The transmit branch: the hardware frequency control off and its 2 µs
/// settle, then under the force and the forced gain the PBUS clear, and
/// under the baseband off at bandwidth 0 the TX DC through the power
/// detector, the gain published from its rows and the gain pair's force
/// again.
fn transmit<K, R, G, O>(
    counter: &K,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), crate::fault::PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyObserver,
{
    let width = channel.width;
    let protected = grant.protect();
    let ended = within(
        Compensated { registers },
        |granted: &mut Compensated<'_, R>| {
            within(
                HardwareFrequencyOff {
                    counter,
                    registers: &mut *granted.registers,
                },
                |frequency: &mut HardwareFrequencyOff<'_, '_, K, R>| {
                    within(
                        Forced::<_, _> {
                            counter,
                            registers: &mut *frequency.registers,
                        },
                        |forced: &mut Forced<'_, '_, K, R>| {
                            within(
                                DigitalGain {
                                    registers: &mut *forced.registers,
                                },
                                |gain: &mut DigitalGain<'_, R>| {
                                    pbus_clear::<_, _>(counter, gain.registers, state)?;
                                    within(
                                        BasebandOff {
                                            registers: &mut *gain.registers,
                                        },
                                        |off: &mut BasebandOff<'_, R>| {
                                            within(
                                                BandwidthZero {
                                                    registers: &mut *off.registers,
                                                    width,
                                                },
                                                |zero: &mut BandwidthZero<'_, R>| {
                                                    tx_dc_and_gain::<_, _, _>(
                                                        counter,
                                                        zero.registers,
                                                        observer,
                                                        state,
                                                        channel,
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
        },
    );
    drop(protected);
    ended
}

/// The PBUS clear of a branch.
fn pbus_clear<K, R>(
    counter: &K,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    crate::analog::pbus::pbus_clear::<_>(
        counter,
        registers,
        state.record_mut(),
        WaitSite::TrackingPbusClear,
    )
}

/// The RX gain, whole, over the state's tables: written in their place, as
/// the registration's. Its common reference is the branch's, written at the
/// branch's end.
fn rx_gain<K, R>(
    counter: &K,
    registers: &mut R,
    state: &mut PhyState,
) -> Result<(), crate::fault::PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
{
    let parameters = state.rx_gain_init_parameters();
    let (tables, record) = state.rx_gain_tables_and_record();
    crate::rx::gain::rx_gain::<K, R>(counter, registers, parameters, tables, record)
}

/// Under the baseband off at bandwidth 0: the TX DC through the power
/// detector over the state's rows in their place, the gain published from
/// them, and the gain pair's force again (its leave at depth one).
fn tx_dc_and_gain<K, R, O>(
    counter: &K,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
) -> Result<(), crate::fault::PhyFault>
where
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: SharedPhyContext,
    O: PhyObserver,
{
    let slot = ObserverSlot::new(observer);
    let (dc, record) = state.tx_dc_and_record();
    // The search revises the power detector's rows in their place; its
    // count of measurements has no reader.
    let _measurements = super::calibration::tx_dc_pwdet::<_, _>(
        counter,
        registers,
        dc,
        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
        &mut super::calibration::Conversions(&slot),
        record,
    )?;
    // DATUM: the gain image, 186 bytes, built in this frame from the
    // state's places, the new rows among them, and published whole.
    let image = state.wifi_tracking_gain_image(channel.frequency, state.wifi_tx_gain_base());
    // `phy_wifi_set_tx_gain_new` brackets its publication with a pair
    // nested inside the pass's.
    let Ok(()) = crate::scope::within(
        crate::analog::pbus::ForceTxRxPair {
            counter,
            registers,
            depth: ForceTxRxDepth::Outermost.nested(),
        },
        |pair| {
            crate::hardware::publish_phy_tx_gain_memory(pair.registers, &image);
            Ok::<_, core::convert::Infallible>(())
        },
    );
    Ok(())
}
