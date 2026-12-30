//! The PHY module: the radio's clocks and the PHY's registers, the analog bus among them,
//! held together in the PHY's owner's place.
//!
//! [`PhyModule::over`] makes the module with no write: it borrows the
//! PHY's registers, so nothing else reaches them while it lives. Whether
//! `PERIPH_PHY_MODULE`'s modem clocks are
//! held is the clocks' accounting's to know, and no value outside the
//! module says it: [`PhyModule::clocked`] asks, switches them on where they are
//! off (the modem's register bus is clocked only by such a hold), and lends [`Clocked`], the one view that lends the PHY's
//! registers. [`Clocked::release`] takes the view and switches the clocks
//! off; a view let go leaves them held. So a PHY whose module clock is off
//! cannot be written, and what a diagnostic reads of it at rest
//! ([`PhyModule::read_front_end`]) is read with the clocks held for the reading.
//!
//! The view is made only here:
//!
//! ```compile_fail,E0451
//! use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::{Clocked, PhyModule};
//! fn forge<'m>(module: &'m mut PhyModule<'_>) -> Clocked<'m> {
//!     Clocked { clocks: todo!(), registers: todo!() }
//! }
//! ```
//!
//! and a release takes it, so nothing is lent after it:
//!
//! ```compile_fail,E0382
//! use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::PhyModule;
//! fn after_release(module: &mut PhyModule<'_>) {
//!     let mut clocked = module.clocked();
//!     clocked.release();
//!     let _registers = clocked.hardware();
//! }
//! ```
use super::{FrontEndRead, PhyHardware, PhyLoan, PhyRegisters, SensedHardware, front_end_read};
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Reader;
use oer_soc_espressif_esp32s31_hal::radio::clocks::{
    CalibrationHeld, CoexistenceHeld, PhyHeld, RadioClocks, WithCalibration, WithoutCalibration,
};
use oer_soc_espressif_esp32s31_hal::radio::partitions::PhyPartition;
use oer_soc_espressif_esp32s31_hal::radio::places::RadioPlaces;

/// The PHY's module: the radio's clocks and the PHY's registers.
#[must_use = "the PHY's place is made from its module"]
pub struct PhyModule<'a, P: RadioPlaces = ChipPlaces> {
    clocks: &'a mut RadioClocks<P>,
    registers: &'a mut PhyRegisters<P>,
}

impl<'a, P: RadioPlaces> PhyModule<'a, P> {
    /// The PHY's module over the two, with no write: its clocks are held only by
    /// [`Self::clocked`].
    pub const fn over(clocks: &'a mut RadioClocks<P>, registers: &'a mut PhyRegisters<P>) -> Self {
        Self { clocks, registers }
    }

    /// A diagnostic's reading of the front end's settings at rest: what a boot or a take-down left. The
    /// module's clocks are held for the reading, which is lent nothing that writes, and released
    /// behind it. The baseband is not read so: its own gates are not this
    /// module's, and a load behind them does not end
    /// (HW_S31_BASEBAND_GATES_OFF_AT_BRING_UP_20261211).
    ///
    /// ```compile_fail,E0596
    /// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::PhyModule;
    /// fn written(module: &mut PhyModule<'_>) {
    ///     module.read_front_end(|front_end| front_end.baseband.restore_tx_gain_compensation());
    /// }
    /// ```
    pub fn read_front_end<R>(&mut self, read: impl FnOnce(FrontEndRead<'_, P>) -> R) -> R {
        let mut clocked = self.clocked();
        let answer = read(front_end_read(&clocked.hardware()));
        clocked.release();
        answer
    }

    /// The module with its clocks on. Where RF is closed, or the PHY is not registered, they are
    /// off, and this switches them on (`modem_clock_module_enable`: a registration's or a wake's
    /// `esp_phy_enable`, or the writes of a take-down with RF closed): the dependencies that no
    /// other module holds, and the modem's power state where nobody holds any. Where RF is open
    /// they are on, and it writes nothing.
    pub fn clocked(&mut self) -> Clocked<'_, P> {
        Clocked {
            clocks: self.clocks.hold_phy(),
            registers: self.registers,
        }
    }

    /// The radio's clocks, reached through the module: Wi-Fi's level holds its own beside the PHY's.
    pub const fn clocks(&mut self) -> &mut RadioClocks<P> {
        self.clocks
    }

    /// Write the PHY's words in the MAC's block back, which the reset of that block cleared
    /// ([`PhyRegisters::write_back_in_the_mac`]).
    pub fn write_back_in_the_mac(
        &mut self,
        width: oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth,
        wifi: &oer_soc_espressif_esp32s31_hal::radio::clocks::WifiBusHeld,
    ) {
        self.registers.write_back_in_the_mac(width, wifi);
    }

    /// The PHY's take-down as one frame: the module's clocks on, the PHY's
    /// registers lent to `run` for the take-down's own writes, then the module's clocks
    /// released. No calibration stands here: its guard borrows the module and ended before. The
    /// frame's body is lent the registers and not the module, so it can
    /// neither keep the clocks held nor release them, and no caller has a
    /// release to forget.
    ///
    /// ```compile_fail,E0500
    /// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::PhyModule;
    /// fn body_keeps_the_clock(module: &mut PhyModule<'_>) {
    ///     module.take_down(|_hardware| {
    ///         let _clocked = module.clocked();
    ///     });
    /// }
    /// ```
    pub fn take_down<R>(&mut self, run: impl FnOnce(&mut PhyHardware<'_, P>) -> R) -> R {
        let mut clocked = self.clocked();
        let answer = run(&mut clocked.hardware());
        clocked.release();
        answer
    }
}

/// The PHY's module with its clocks held: the one view that lends the PHY's
/// registers. Letting it go leaves the clocks held; [`Self::release`]
/// switches them off.
pub struct Clocked<'m, P: RadioPlaces = ChipPlaces> {
    clocks: PhyHeld<'m, P>,
    registers: &'m mut PhyRegisters<P>,
}

impl<'m, P: RadioPlaces> Clocked<'m, P> {
    /// RF closed, or the PHY taken down: the PHY module's clocks released
    /// (`modem_clock_module_disable` at the last `esp_phy_disable`); only
    /// dependencies no other module holds are switched off.
    pub fn release(self) {
        self.clocks.release();
    }

    /// One registration's or wake's calibration as a level: the PHY
    /// calibration module's modem clocks held (ESP-IDF's
    /// `phy_module_enable`), while the PHY module's are, for the life of the
    /// guard, which lends the PHY's registers; its destructor releases them,
    /// whatever the calibration's outcome and also when its future is let
    /// go. No caller holds or releases the calibration module itself, and a second guard does not
    /// stand beside the first:
    ///
    /// ```compile_fail,E0499
    /// use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::Clocked;
    /// fn twice(clocked: &mut Clocked<'_>) {
    ///     let first = clocked.calibrating();
    ///     let _second = clocked.calibrating();
    ///     drop(first);
    /// }
    /// ```
    pub fn calibrating(&mut self) -> Calibrating<'_, P> {
        Calibrating {
            clocks: self.clocks.calibrating(),
            registers: self.registers,
        }
    }

    /// Lend the PHY's registers.
    pub fn hardware(&mut self) -> PhyHardware<'_, P> {
        let (registers, bus) = self.registers.lent();
        PhyHardware::new(
            registers,
            bus,
            self.clocks.proof(),
            WithoutCalibration::alone(),
        )
    }

    /// The PHY's registers for the view's whole borrow.
    pub fn into_hardware(self) -> PhyHardware<'m, P> {
        let (registers, bus) = self.registers.lent();
        PhyHardware::new(
            registers,
            bus,
            self.clocks.into_proof(),
            WithoutCalibration::alone(),
        )
    }

    /// Lend the PHY's registers with the powered temperature sensor beside
    /// them.
    pub fn sensed<'h>(&'h mut self, sensor: Reader<'h, P::Sensor>) -> SensedHardware<'h, P> {
        SensedHardware::new(self.hardware(), sensor)
    }

    /// A pass of the PHY's that asks the coexistence's arbiter for the air, as a level: the
    /// coexistence module's clocks held (`PERIPH_COEX_MODULE`) beside the PHY module's for the life
    /// of the guard, which lends the PHY's registers with the request. Where Wi-Fi's module holds
    /// the same clocks, neither the hold nor the release writes.
    pub fn protecting(&mut self) -> Protecting<'_, P> {
        Protecting {
            clocks: self.clocks.protecting(),
            registers: self.registers,
        }
    }
}

/// The coexistence module's clocks held for a pass of the PHY's ([`Clocked::protecting`]): it lends
/// the PHY's registers with its request to the arbiter, and its end releases the module.
#[must_use = "letting the guard go releases the coexistence module's clocks"]
pub struct Protecting<'m, P: RadioPlaces = ChipPlaces> {
    clocks: CoexistenceHeld<'m, P>,
    registers: &'m mut PhyRegisters<P>,
}

impl<P: RadioPlaces> Protecting<'_, P> {
    /// Lend the PHY's registers with the request to the arbiter.
    pub fn loan(&mut self) -> PhyLoan<'_, P> {
        let (phy, clock) = self.clocks.proofs();
        let PhyPartition {
            registers,
            analog_bus,
            coexistence,
            shared_radio: _,
        } = &mut self.registers.partition;
        PhyLoan {
            hardware: PhyHardware::new(registers, analog_bus, phy, WithoutCalibration::alone()),
            grant_timer: &mut coexistence.phy_grant_protect_timer,
            clock,
        }
    }
}

/// The PHY calibration module's clocks held for one registration's or
/// wake's calibration ([`Clocked::calibrating`]): it lends the PHY's
/// registers, and its end releases the calibration module.
#[must_use = "letting the guard go releases the calibration module's clocks"]
pub struct Calibrating<'m, P: RadioPlaces = ChipPlaces> {
    clocks: CalibrationHeld<'m, P>,
    registers: &'m mut PhyRegisters<P>,
}

impl<P: RadioPlaces> Calibrating<'_, P> {
    /// The PHY's registers.
    pub fn hardware(&mut self) -> PhyHardware<'_, P, WithCalibration> {
        let (phy, calibration) = self.clocks.proofs();
        let (registers, bus) = self.registers.lent();
        PhyHardware::new(registers, bus, phy, calibration)
    }

    /// The PHY's registers with the powered temperature sensor beside them.
    pub fn sensed<'h>(
        &'h mut self,
        sensor: Reader<'h, P::Sensor>,
    ) -> SensedHardware<'h, P, WithCalibration> {
        SensedHardware::new(self.hardware(), sensor)
    }
}

#[cfg(test)]
mod tests;
