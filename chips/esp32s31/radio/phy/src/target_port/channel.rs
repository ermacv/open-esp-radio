//! `phy_chip_set_chan`'s Wi-Fi path as one plain function: the AGC off,
//! inside it the forced TX/RX its depth asks for, inside that the BBPLL
//! calibration, and in the innermost scope the temperature, the
//! frequency, the bandwidths, the TX capacitance and the TX gain.
//!
//! Three scopes hold the channel's levels, each taken down once on every
//! way out ([`crate::scope::within`]), in the reverse of their set-up: the
//! BBPLL calibration's disable, the force's release its depth selects,
//! then the DC memory's clear and the AGC's enable. The vendor's root runs
//! the same take-downs on its failure paths as on its success (SOURCE:
//! libphy `phy_chip_set_chan`, the AGC's disable at +60 and its enable at
//! +f0; tasks/622, "The AGC: not a level"), so the program's failure
//! traces are the vendor's too: no departure. The host's tests on the
//! device models hold both (`journal_tests::channel`).
//!
//! Every wait in it is a bounded spun settle: the frequency's settles and
//! ready samples ([`crate::analog::rfpll::set_table_frequency`]), the
//! force's settles, and the TX capacitance's write and read, each one
//! whole analog-bus transaction ([`crate::analog::i2c::write_byte`],
//! [`crate::analog::i2c::read_byte`]) whose waits are observation
//! settles. It waits on no timer, so its longest stretch is the whole
//! channel: [`LONGEST_STRETCH`], 10 296 µs of settles and samples at
//! their bounds (the frequency's ready samples nearly all of it), plus its
//! register accesses and the gain memory's 32 entries (63 µs measured,
//! `executor/step/channel_gain.rs` at `561975d93`). The stretch holds off
//! every task of the level the program runs on and every level below it:
//! on the pair's receiver the radio's level task (P2) and the
//! application's executor (P1), which has no deadline; the tracking's
//! restore cut it into 8-entry atoms of about 50 µs before (tasks/622, the
//! owner's word on the channel's timing questions). The levels above (the
//! keeper at P3, the handlers at P4) are not held off.

use core::convert::Infallible;

use oer_chips_esp32s31_hal::{system::owner::SharedPhyAccess, types::PhyBbpllCalibration};

use super::PhyTargetObserver;
use crate::{
    analog::{i2c::Byte, pbus::PhyForceTxRxDepth},
    channel::{
        ChannelRequest, PhyChipChannelFailure as Failure, TX_CAP_ADDRESS, Tuned, tx_cap_value,
        wifi_tx_gain_image,
    },
    executor::wait::PhyShortDelay,
    record::WaitSite,
    scope::{Level, within},
    state::PhyState,
};

/// The channel's longest stretch nested in a caller's pair (the common
/// branch's restore): its enter selects nothing and its leave forces
/// again, one force of the three of [`LONGEST_STRETCH`].
#[cfg(test)]
pub(crate) const NESTED_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        LONGEST_STRETCH.as_micros() - 2 * crate::analog::pbus::FORCE_TXRX_BOUND.as_micros(),
    );

/// The channel's longest stretch, the whole channel, its settles and
/// samples at their bounds, at the outermost depth (its force's set-up,
/// its nested pair's force again and its release, 2 µs each): the
/// temperature's bound, the table frequency's, and the TX capacitance's
/// write and read, one byte's transaction each.
#[cfg(test)]
pub(crate) const LONGEST_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        3 * crate::analog::pbus::FORCE_TXRX_BOUND.as_micros()
            + crate::analog::temperature::TEMPERATURE_BOUND.as_micros()
            + crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
            + 2 * crate::analog::i2c::COMMAND_WAITS
                * crate::executor::wait::poll::OBSERVATION_MICROS,
    );

/// The TX capacitance's byte on the analog bus.
const TX_CAP: Byte = routed_byte!(TX_CAP_ADDRESS);

impl From<Infallible> for Failure {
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
/// The request names no channel of the profile (nothing written), or a
/// procedure stopped it (its site in the record), after the take-downs of
/// the scopes it had opened.
pub fn channel<D, K, R, O>(
    counter: &K,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    depth: PhyForceTxRxDepth,
    request: ChannelRequest,
) -> Result<Tuned, Failure>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyAccess,
    O: PhyTargetObserver,
{
    let tuned = request.validate(state.channel_14_mic_enabled())?;
    within(
        AgcOff {
            registers: &mut *registers,
        },
        |agc: &mut AgcOff<'_, R>| {
            within(
                Forced::<D, _, _> {
                    counter,
                    registers: &mut *agc.registers,
                    depth,
                    delay: core::marker::PhantomData,
                },
                |forced: &mut Forced<'_, '_, D, K, R>| {
                    within(
                        BbpllCalibration {
                            registers: &mut *forced.registers,
                        },
                        |bbpll: &mut BbpllCalibration<'_, R>| {
                            tune::<D, _, _, _>(
                                counter,
                                bbpll.registers,
                                observer,
                                state,
                                depth,
                                tuned,
                            )
                        },
                    )
                },
            )
        },
    )?;
    state.apply_tuned(tuned.tuned);
    Ok(tuned.tuned)
}

/// Inside the three scopes: the temperature, the frequency, the BSS
/// bandwidth, the RX compensation, the TX capacitance, the NRX at the
/// channel's own frequency, the TX gain and its pair's release, the TX
/// capacitance read back into the command memory, the channel's bandwidth
/// and the RX compensation again.
fn tune<D, K, R, O>(
    counter: &K,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    depth: PhyForceTxRxDepth,
    tuned: crate::channel::Validated,
) -> Result<(), Failure>
where
    D: PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: SharedPhyAccess,
    O: PhyTargetObserver,
{
    use oer_chips_esp32s31_hal::radio::phy::{agc, frequency};
    let temperature = crate::analog::temperature::temperature(
        counter,
        registers,
        state.record_mut(),
        WaitSite::ChannelTemperature,
    )
    .map_err(Failure::Temperature)?;
    state.apply_temperature_outcome(temperature);
    observer.temperature_completed(temperature);
    crate::analog::rfpll::set_table_frequency::<D, _>(
        counter,
        registers,
        tuned.frequency,
        state.record_mut(),
        WaitSite::ChannelFrequency,
    )
    .map_err(Failure::Frequency)?;
    let channel = tuned.tuned.channel;
    let cbw = tuned.tuned.cbw;
    frequency::configure_bss_cbw(registers, cbw);
    agc::configure_rx_compensation(registers);
    let capacitance = tx_cap_value(channel, state.tx_results().capacitance().capacitance);
    crate::analog::i2c::write_byte(
        counter,
        registers,
        TX_CAP,
        capacitance,
        state.record_mut(),
        WaitSite::ChannelTxCap,
    )
    .map_err(Failure::TxCap)?;
    // The pinned root accepts off-grid MHz inputs: the frequency's own NRX
    // took the input's MHz, this one the canonical frequency of the
    // truncated channel.
    frequency::configure_nrx_frequency(
        registers,
        u32::from(crate::channel::channel_to_frequency(channel)),
    );
    // DATUM: the gain image, 186 bytes, built in this frame from the TX
    // chain's places and published whole.
    let image = wifi_tx_gain_image(state.tx_results(), channel, state.wifi_tx_gain_base());
    crate::hardware::publish_phy_tx_gain_memory_timed(counter, registers, false, &image);
    // `phy_wifi_set_tx_gain_new` brackets its publication with a pair
    // nested inside this one: its enter selects nothing at any depth past
    // the outermost, its leave forces again at depth one.
    if let Some(force) = depth.nested().leave() {
        crate::analog::pbus::force_txrx::<D, _>(counter, registers, force);
    }
    let captured = crate::analog::i2c::read_byte(
        counter,
        registers,
        TX_CAP,
        state.record_mut(),
        WaitSite::ChannelTxCap,
    )
    .map_err(Failure::TxCap)?;
    frequency::publish_tx_cap(registers, captured);
    frequency::configure_channel_cbw(registers, u32::from(cbw));
    agc::configure_rx_compensation(registers);
    Ok(())
}
