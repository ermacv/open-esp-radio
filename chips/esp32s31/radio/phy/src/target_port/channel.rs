//! `phy_chip_set_chan`'s Wi-Fi path as one program: the AGC off, inside it
//! the forced TX/RX its depth asks for, inside that the BBPLL calibration,
//! and in the innermost scope the temperature, the frequency, the
//! bandwidths, the TX capacitance and the TX gain.
//!
//! Three scopes hold the channel's levels, each taken down once on every
//! way out ([`crate::scope::within_waiting`]), in the reverse of their
//! set-up: the BBPLL calibration's disable, the force's release its depth
//! selects, then the DC memory's clear and the AGC's enable. The vendor's
//! root runs the same take-downs on its failure paths as on its success
//! (SOURCE: libphy `phy_chip_set_chan`, the AGC's disable at +60 and its
//! enable at +f0; tasks/622, "The AGC: not a level"), so the program's
//! failure traces are the vendor's too: no departure. The host's tests on
//! the device models hold both (`journal_tests::channel`).
//!
//! Its waits: the frequency's settles and ready samples (spun, bounded by
//! [`crate::analog::rfpll::set_table_frequency`]), the force's settles
//! (spun) and the TX capacitance's two bus transactions, whose busy start
//! and completion edges wait on the timer.
//!
//! Its longest stretch between two of its timer waits runs from its start
//! to the TX capacitance write's first wait: the AGC's disable, the
//! force's two settles, the BBPLL calibration's enable, the temperature
//! (at most 200 µs of observation settles), the frequency (its two
//! settles and its ready samples, at most 10 010 µs) and the BSS
//! bandwidth with the RX compensation: [`LONGEST_STRETCH`], 10 212 µs of
//! settles and samples at their bounds, plus its register accesses. The
//! two other stretches are the force's settles and the gain memory's 32
//! entries (63 µs measured, `executor/step/channel_gain.rs` at `561975d93`) between the two bus
//! transactions, and the force's settles with the take-downs after them.
//! The stretch holds off every task of the level the program runs on and
//! every level below it: on the pair's receiver the radio's level task
//! (P2) and the application's executor (P1), which has no deadline; the
//! tracking's restore cut it into 8-entry atoms of about 50 µs before
//! (tasks/622, the owner's word on the channel's timing questions). The
//! levels above (the keeper at P3, the handlers at P4) are not held off.

use core::convert::Infallible;

use oer_chips_esp32s31_hal::{system::owner::SharedPhyAccess, types::PhyBbpllCalibration};

use super::{PhyTargetObserver, PhyTargetPortError, Timer};
use crate::{
    analog::{i2c::Address, pbus::PhyForceTxRxDepth},
    calibration::cold::{
        PhyColdI2cAction, PhyColdI2cError, PhyColdI2cOutcome, PhyColdI2cRequest,
        PhyColdI2cTransaction,
    },
    channel::{
        ChannelRequest, PhyChipChannelFailure as Failure, TX_CAP_ADDRESS, Tuned, tx_cap_value,
        wifi_tx_gain_image,
    },
    executor::wait::{Kind, PhyShortDelay, delay},
    record::WaitSite,
    scope::{Level, within_waiting},
    state::PhyState,
};

/// The longest stretch between two of the program's timer waits, its
/// settles and samples at their bounds: the force's two settles, the
/// temperature's bound and the table frequency's (see the module's head).
#[cfg(test)]
pub(crate) const LONGEST_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        crate::analog::pbus::FORCE_TXRX_BOUND.as_micros()
            + crate::analog::temperature::TEMPERATURE_BOUND.as_micros()
            + crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros(),
    );

/// What ends the channel before its end: the radio's failure, its site in
/// the record, or the port's (a wait the timer refused).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stop {
    Failure(Failure),
    Port(PhyTargetPortError),
}

impl From<Infallible> for Stop {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

/// The AGC off: set up by its disable, taken down by the DC memory's clear
/// and its enable.
struct AgcOff<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyAccess> Level for AgcOff<'_, R> {
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        oer_chips_esp32s31_hal::radio::phy::agc::disable(self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        oer_chips_esp32s31_hal::radio::phy::agc::clear_dc_memory(self.registers);
        oer_chips_esp32s31_hal::radio::phy::agc::enable(self.registers);
        None
    }
}

/// The forced TX/RX of `phy_force_txrx_off_new`'s pair at `depth`: what
/// its enter and its leave select, nothing where they select nothing.
struct Forced<'r, 'k, D, K: ?Sized, R> {
    counter: &'k K,
    registers: &'r mut R,
    depth: PhyForceTxRxDepth,
    delay: core::marker::PhantomData<D>,
}

impl<D, K, R> Level for Forced<'_, '_, D, K, R>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyAccess,
{
    type Fault = Infallible;

    fn set_up(&mut self) -> Result<(), Infallible> {
        if let Some(force) = self.depth.enter() {
            crate::analog::pbus::force_txrx::<D, _>(self.counter, self.registers, force);
        }
        Ok(())
    }

    fn take_down(&mut self) -> Option<Infallible> {
        if let Some(force) = self.depth.leave() {
            crate::analog::pbus::force_txrx::<D, _>(self.counter, self.registers, force);
        }
        None
    }
}

/// The BBPLL's calibration: enabled at its set-up, disabled at its
/// take-down.
struct BbpllCalibration<'r, R> {
    registers: &'r mut R,
}

impl<R: SharedPhyAccess> Level for BbpllCalibration<'_, R> {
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

/// The channel `request` names, tuned inside the callers' `depth` of forced
/// TX/RX, over `state`'s places: the TX chain's results are read, the
/// temperature it reads and the channel it tunes are written. Its answer:
/// what it tuned.
///
/// SOURCE: libphy `phy_chip_set_chan`, its Wi-Fi AP/STA path for channels
/// 1 to 13.
///
/// # Errors
///
/// [`Stop::Failure`]: the request names no channel of the profile
/// (nothing written), or a procedure stopped it (its site in the record),
/// after the take-downs of the scopes it had opened. [`Stop::Port`]: the
/// timer refused a wait of the TX capacitance's bus.
pub(crate) async fn channel<D, T, R, O>(
    timer: &T,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    depth: PhyForceTxRxDepth,
    request: ChannelRequest,
) -> Result<Tuned, Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: SharedPhyAccess,
    O: PhyTargetObserver,
{
    let tuned = request
        .validate(state.channel_14_mic_enabled())
        .map_err(Stop::Failure)?;
    within_waiting(
        AgcOff {
            registers: &mut *registers,
        },
        async |agc: &mut AgcOff<'_, R>| {
            within_waiting(
                Forced::<D, _, _> {
                    counter: timer,
                    registers: &mut *agc.registers,
                    depth,
                    delay: core::marker::PhantomData,
                },
                async |forced: &mut Forced<'_, '_, D, T, R>| {
                    within_waiting(
                        BbpllCalibration {
                            registers: &mut *forced.registers,
                        },
                        async |bbpll: &mut BbpllCalibration<'_, R>| {
                            tune::<D, _, _, _>(
                                timer,
                                bbpll.registers,
                                observer,
                                state,
                                depth,
                                tuned,
                            )
                            .await
                        },
                    )
                    .await
                },
            )
            .await
        },
    )
    .await?;
    state.apply_tuned(tuned.tuned);
    Ok(tuned.tuned)
}

/// Inside the three scopes: the temperature, the frequency, the BSS
/// bandwidth, the RX compensation, the TX capacitance, the NRX at the
/// channel's own frequency, the TX gain and its pair's release, the TX
/// capacitance read back into the command memory, the channel's bandwidth
/// and the RX compensation again.
async fn tune<D, T, R, O>(
    timer: &T,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    depth: PhyForceTxRxDepth,
    tuned: crate::channel::Validated,
) -> Result<(), Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: SharedPhyAccess,
    O: PhyTargetObserver,
{
    use oer_chips_esp32s31_hal::radio::phy::{agc, frequency};
    let temperature = crate::analog::temperature::temperature(
        timer,
        registers,
        state.record_mut(),
        WaitSite::ChannelTemperature,
    )
    .map_err(|fault| Stop::Failure(Failure::Temperature(fault)))?;
    state.apply_temperature_outcome(temperature);
    observer.temperature_completed(temperature);
    crate::analog::rfpll::set_table_frequency::<D, _>(
        timer,
        registers,
        tuned.frequency,
        state.record_mut(),
        WaitSite::ChannelFrequency,
    )
    .map_err(|fault| Stop::Failure(Failure::Frequency(fault)))?;
    let channel = tuned.tuned.channel;
    let cbw = tuned.tuned.cbw;
    frequency::configure_bss_cbw(registers, cbw);
    agc::configure_rx_compensation(registers);
    bus::<D, _>(
        timer,
        registers,
        PhyColdI2cRequest::write_byte(
            TX_CAP_ADDRESS,
            tx_cap_value(channel, state.tx_results().capacitance().capacitance),
        ),
    )
    .await?;
    // The pinned root accepts off-grid MHz inputs: the frequency's own NRX
    // took the input's MHz, this one the canonical frequency of the
    // truncated channel.
    frequency::configure_nrx_frequency(
        registers,
        u32::from(crate::channel::channel_to_frequency(channel)),
    );
    {
        // DATUM: the gain image, 186 bytes, built in this frame from the TX
        // chain's places and published whole; it ends before the next wait,
        // so the future keeps none of it.
        let image = wifi_tx_gain_image(state.tx_results(), channel, state.wifi_tx_gain_base());
        crate::hardware::publish_phy_tx_gain_memory(registers, false, &image);
    }
    // `phy_wifi_set_tx_gain_new` brackets its publication with a pair
    // nested inside this one: its enter selects nothing at any depth past
    // the outermost, its leave forces again at depth one.
    if let Some(force) = depth.nested().leave() {
        crate::analog::pbus::force_txrx::<D, _>(timer, registers, force);
    }
    let captured = bus::<D, _>(
        timer,
        registers,
        PhyColdI2cRequest::read_byte(TX_CAP_ADDRESS),
    )
    .await?;
    frequency::publish_tx_cap(registers, captured);
    frequency::configure_channel_cbw(registers, u32::from(cbw));
    agc::configure_rx_compensation(registers);
    Ok(())
}

/// One byte's transaction on the analog bus: a busy start and each
/// completion edge wait a microsecond on the timer, at most
/// [`crate::HARDWARE_EDGE_LIMIT`] times in all. Its
/// answer: the byte read, or zero for a write.
pub(super) async fn bus<D, T>(
    timer: &T,
    registers: &mut impl SharedPhyAccess,
    request: PhyColdI2cRequest,
) -> Result<u8, Stop>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
{
    let address: Address = request.address();
    let mut transaction = PhyColdI2cTransaction::new(request);
    let refused = |_| Stop::Port(PhyTargetPortError::DeadlineOverflow);
    for _ in 0..crate::HARDWARE_EDGE_LIMIT {
        match transaction.action() {
            PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
                match transaction.start_target(registers) {
                    Ok(()) => {}
                    Err(PhyColdI2cError::BusyAtStart) => delay::<D, _>(timer, Kind::BusBusy, 1)
                        .await
                        .map_err(refused)?,
                    Err(_) => return Err(Stop::Port(PhyTargetPortError::UnexpectedBinding)),
                }
            }
            PhyColdI2cAction::AwaitReadCompletionEdge { .. }
            | PhyColdI2cAction::AwaitWriteCompletionEdge { .. } => {
                delay::<D, _>(timer, Kind::Completion, 1)
                    .await
                    .map_err(refused)?;
                transaction
                    .observe_target_edge(registers)
                    .map_err(|_| Stop::Port(PhyTargetPortError::UnexpectedBinding))?;
            }
            PhyColdI2cAction::Complete(PhyColdI2cOutcome::Read { value, .. }) => return Ok(value),
            PhyColdI2cAction::Complete(PhyColdI2cOutcome::Written { .. }) => return Ok(0),
        }
    }
    Err(Stop::Failure(Failure::I2cTimedOut { address }))
}
