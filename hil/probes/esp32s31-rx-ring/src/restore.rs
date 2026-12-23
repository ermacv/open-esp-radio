//! The fields the PHY's calibrations change and write back, read at the
//! points of a boot: the RX DCO
//! control, TX-DC PWDET's two fields and the first tone path's control,
//! each through the HAL's read-only observer, nothing of them written.
//!
//! At rest (the boot's point, before a registration, after a take-down) no
//! registration is alive: the modem's `MODEM_CONF` is read first through
//! the probe's claim of the modem's clock word; with its APB clock off or
//! its reset held nothing is opened or read. Otherwise the modem's bus
//! clock, when closed, is opened for the read alone and closed right after:
//! the one word written. With RF open the bus is read as the HAL's power
//! observation finds it, and nothing is opened.
//!
//! Built with `restore-fields`, the receiver keeps the boot's table in a
//! `book::Book` and reads the point after each bring-up's channel and after the
//! first tracking pass of its run; built without, its observer is [`Unobserved`], which reads and
//! runs nothing and refuses the table.

use crate::phy::{Phy, Place};
use crate::radio::Radio;
use oer_hil_services_radio_pair::{RestoreAt, RestoreTable};
use oer_soc_espressif_esp32s31_drivers_radio_phy::owner::{ChipPhy, PhyStateRight};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;

/// The receiver's observer of its bring-ups, chosen by its build.
#[cfg(feature = "restore-fields")]
pub(crate) type Observer = book::Book;
/// The receiver's observer of its bring-ups, chosen by its build.
#[cfg(not(feature = "restore-fields"))]
pub(crate) type Observer = Unobserved;

/// What the receiver's session shows its observer: the boot's point, each
/// bring-up's, each take-down's, and the table asked for.
pub(crate) trait Restore: Default {
    /// The radio split, before any request.
    fn boot(&mut self, radio: &mut Radio, right: &mut PhyStateRight<ChipPhy>, bus: &mut AnalogBus);
    /// The PHY at rest, its registration next.
    fn before_registration(&mut self, place: &mut Place<'_, '_>);
    /// RF open at `at`.
    fn open(&mut self, at: RestoreAt, phy: &mut Phy<'_, '_, '_>);
    /// The PHY's guard ended by a take-down.
    fn taken_down(&mut self, place: &mut Place<'_, '_>);
    /// The answer to [`RestoreFields`](oer_hil_services_radio_pair::RestoreFields).
    fn table(&self) -> RestoreTable;
}

/// The observer that reads nothing.
#[cfg(not(feature = "restore-fields"))]
#[derive(Default)]
pub(crate) struct Unobserved;

#[cfg(not(feature = "restore-fields"))]
impl Restore for Unobserved {
    fn boot(
        &mut self,
        _radio: &mut Radio,
        _right: &mut PhyStateRight<ChipPhy>,
        _bus: &mut AnalogBus,
    ) {
    }

    fn before_registration(&mut self, _place: &mut Place<'_, '_>) {}

    fn open(&mut self, _at: RestoreAt, _phy: &mut Phy<'_, '_, '_>) {}

    fn taken_down(&mut self, _place: &mut Place<'_, '_>) {}

    fn table(&self) -> RestoreTable {
        RestoreTable::Refused(oer_hil_services_radio_pair::Refusal::NotBuilt)
    }
}

#[cfg(feature = "restore-fields")]
mod book;
