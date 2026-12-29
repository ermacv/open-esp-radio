//! The PHY module: the radio's clocks, the PHY's registers and the analog bus,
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
//! use oer_soc_espressif_esp32s31_hal::radio::phy::{Clocked, PhyModule};
//! fn forge<'m, 'a>(module: &'m mut PhyModule<'a>) -> Clocked<'m, 'a> {
//!     Clocked { module }
//! }
//! ```
//!
//! and a release takes it, so nothing is lent after it:
//!
//! ```compile_fail,E0382
//! use oer_soc_espressif_esp32s31_hal::radio::phy::PhyModule;
//! fn after_release(module: &mut PhyModule<'_>) {
//!     let mut clocked = module.clocked();
//!     clocked.release();
//!     let _registers = clocked.hardware();
//! }
//! ```
use super::{FrontEndRead, PhyHardware, PhyLoan, PhyPartition, WithoutCalibration, front_end_read};
use crate::peripherals::temperature_sensor::Reader;
use crate::power::clock::ModemClockModule;
use crate::radio::clocks::{RadioClocks, WithCalibration, WithCoexistence, WithPhy};
use crate::radio::owner::SensedHardware;
use crate::radio::places::{RadioAnalogBus, RadioPlaces};
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_pac::instances;

/// The PHY's module: the radio's clocks, the PHY's registers and the analog
/// bus.
#[must_use = "the PHY's place is made from its module"]
pub struct PhyModule<'a, P: RadioPlaces = ChipPlaces> {
    clocks: &'a mut RadioClocks<P>,
    registers: &'a mut PhyPartition<P>,
    bus: &'a mut RadioAnalogBus<P>,
}

impl<'a, P: RadioPlaces> PhyModule<'a, P> {
    /// The PHY's module over the three, with no write: its clocks are held only by
    /// [`Self::clocked`].
    pub const fn over(
        clocks: &'a mut RadioClocks<P>,
        registers: &'a mut PhyPartition<P>,
        bus: &'a mut RadioAnalogBus<P>,
    ) -> Self {
        Self {
            clocks,
            registers,
            bus,
        }
    }

    /// A diagnostic's reading of the front end's settings at rest: what a boot or a take-down left. The
    /// module's clocks are held for the reading, which is lent nothing that writes, and released
    /// behind it. The baseband is not read so: its own gates are not this
    /// module's, and a load behind them does not end
    /// (HW_S31_BASEBAND_GATES_OFF_AT_BRING_UP_20261211).
    ///
    /// ```compile_fail,E0596
    /// use oer_soc_espressif_esp32s31_hal::radio::phy::PhyModule;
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
    pub fn clocked(&mut self) -> Clocked<'_, 'a, P> {
        if !self.clocks.holds(ModemClockModule::Phy) {
            self.clocks.acquire(ModemClockModule::Phy);
        }
        Clocked { module: self }
    }

    /// The radio's clocks, reached through the module: Wi-Fi's level holds its own beside the PHY's.
    pub const fn clocks(&mut self) -> &mut RadioClocks<P> {
        self.clocks
    }

    /// The radio's power, clock and reset words, and the modem's register bus: its words and its proof where its
    /// gates read open. Writes nothing.
    pub fn observe_power(
        &self,
    ) -> (
        super::power_words::RadioPowerWords,
        super::power_words::ModemBus<'_>,
    ) {
        super::power_words::observe_power(&self.clocks.parts, &self.registers.registers)
    }

    /// Write the PHY's words in the MAC's block back, which the reset of that block cleared
    /// ([`PhyPartition::write_back_in_the_mac`]).
    pub fn write_back_in_the_mac(
        &mut self,
        width: crate::radio::phy::PhyChannelWidth,
        wifi: &crate::radio::clocks::WifiBusHeld,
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
    /// use oer_soc_espressif_esp32s31_hal::radio::phy::PhyModule;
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
pub struct Clocked<'m, 'a, P: RadioPlaces = ChipPlaces> {
    module: &'m mut PhyModule<'a, P>,
}

impl<'m, 'a, P: RadioPlaces> Clocked<'m, 'a, P> {
    /// RF closed, or the PHY taken down: the PHY module's clocks released
    /// (`modem_clock_module_disable` at the last `esp_phy_disable`); only
    /// dependencies no other module holds are switched off.
    pub fn release(self) {
        self.module.clocks.release(ModemClockModule::Phy);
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
    /// use oer_soc_espressif_esp32s31_hal::radio::phy::Clocked;
    /// fn twice(clocked: &mut Clocked<'_, '_>) {
    ///     let first = clocked.calibrating();
    ///     let _second = clocked.calibrating();
    ///     drop(first);
    /// }
    /// ```
    pub fn calibrating(&mut self) -> Calibrating<'_, 'a, P> {
        self.module.clocks.acquire(ModemClockModule::PhyCalibration);
        Calibrating {
            clocked: Clocked {
                module: &mut *self.module,
            },
        }
    }

    /// Lend the PHY's registers.
    pub fn hardware(&mut self) -> PhyHardware<'_, P> {
        let PhyModule { registers, bus, .. } = &mut *self.module;
        PhyHardware {
            registers: &mut registers.registers,
            bus,
            phy: WithPhy::by_its_guard(),
            clocks: WithoutCalibration::ALONE,
        }
    }

    /// The PHY's registers for the view's whole borrow.
    pub fn into_hardware(self) -> PhyHardware<'m, P> {
        let PhyModule { registers, bus, .. } = self.module;
        PhyHardware {
            registers: &mut registers.registers,
            bus,
            phy: WithPhy::by_its_guard(),
            clocks: WithoutCalibration::ALONE,
        }
    }

    /// Lend the PHY's registers with the powered temperature sensor beside
    /// them.
    pub fn sensed<'h>(
        &'h mut self,
        sensor: Reader<'h, P::At<instances::LpTsens>>,
    ) -> SensedHardware<'h, P> {
        SensedHardware::new(self.hardware(), sensor)
    }

    /// A pass of the PHY's that asks the coexistence's arbiter for the air, as a level: the
    /// coexistence module's clocks held (`PERIPH_COEX_MODULE`) beside the PHY module's for the life
    /// of the guard, which lends the PHY's registers with the request. Where Wi-Fi's module holds
    /// the same clocks, neither the hold nor the release writes.
    pub fn protecting(&mut self) -> Protecting<'_, 'a, P> {
        self.module.clocks.acquire(ModemClockModule::Coexistence);
        Protecting {
            clocked: Clocked {
                module: &mut *self.module,
            },
        }
    }
}

/// The coexistence module's clocks held for a pass of the PHY's ([`Clocked::protecting`]): it lends
/// the PHY's registers with its request to the arbiter, and its destructor releases the module.
#[must_use = "letting the guard go releases the coexistence module's clocks"]
pub struct Protecting<'m, 'a, P: RadioPlaces = ChipPlaces> {
    clocked: Clocked<'m, 'a, P>,
}

impl<P: RadioPlaces> Protecting<'_, '_, P> {
    /// Lend the PHY's registers with the request to the arbiter.
    pub fn loan(&mut self) -> PhyLoan<'_, P> {
        let PhyModule { registers, bus, .. } = &mut *self.clocked.module;
        let PhyPartition {
            registers,
            grant_timer,
            ..
        } = &mut **registers;
        PhyLoan {
            hardware: PhyHardware {
                registers,
                bus,
                phy: WithPhy::by_its_guard(),
                clocks: WithoutCalibration::ALONE,
            },
            grant_timer,
            clock: WithCoexistence::by_its_guard(),
        }
    }
}

impl<P: RadioPlaces> Drop for Protecting<'_, '_, P> {
    /// The coexistence module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.clocked
            .module
            .clocks
            .release(ModemClockModule::Coexistence);
    }
}

/// The PHY calibration module's clocks held for one registration's or
/// wake's calibration ([`Clocked::calibrating`]): it lends the PHY's
/// registers, and its destructor releases the calibration module.
#[must_use = "letting the guard go releases the calibration module's clocks"]
pub struct Calibrating<'m, 'a, P: RadioPlaces = ChipPlaces> {
    clocked: Clocked<'m, 'a, P>,
}

impl<P: RadioPlaces> Calibrating<'_, '_, P> {
    /// The PHY's registers.
    pub fn hardware(&mut self) -> PhyHardware<'_, P, WithCalibration> {
        self.clocked.hardware().with_calibration()
    }

    /// The PHY's registers with the powered temperature sensor beside them.
    pub fn sensed<'h>(
        &'h mut self,
        sensor: Reader<'h, P::At<instances::LpTsens>>,
    ) -> SensedHardware<'h, P, WithCalibration> {
        SensedHardware::new(self.hardware(), sensor)
    }
}

impl<P: RadioPlaces> Drop for Calibrating<'_, '_, P> {
    /// The calibration module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.clocked
            .module
            .clocks
            .release(ModemClockModule::PhyCalibration);
    }
}

#[cfg(test)]
mod tests {
    use super::ModemClockModule;
    use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

    /// The calibration guard over a domain on a journal: the calibration
    /// module held while it lives, released at its end, the PHY module's
    /// hold untouched.
    #[test]
    fn the_calibration_guard_releases_the_calibration_module() {
        use crate::radio::over_journal::with_phy_module;
        use oer_portable_machine_model::JournalLog;

        let log = JournalLog::new(FromFacts);
        let (inside, after, phy) = with_phy_module(&log, |mut module, _sensor| {
            let mut clocked = module.clocked();
            let calibrating = clocked.calibrating();
            let inside = calibrating
                .clocked
                .module
                .clocks
                .holds(ModemClockModule::PhyCalibration);
            drop(calibrating);
            (
                inside,
                module.clocks().holds(ModemClockModule::PhyCalibration),
                module.clocks().holds(ModemClockModule::Phy),
            )
        });
        assert!(inside);
        assert!(!after, "the guard's end releases the calibration module");
        assert!(
            phy,
            "the PHY module's hold is the PHY's guard's, not this one's"
        );
    }

    /// A take-down with RF closed: the frame switches the clocks on for its writes and off behind
    /// them, as it leaves them where it found them on.
    #[test]
    fn a_take_down_with_the_clocks_off_switches_them_on_for_its_body() {
        use crate::radio::over_journal::with_phy_module;
        use oer_portable_machine_model::JournalLog;
        use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
        use oer_soc_espressif_esp32s31_testing_models::radio::modem_bus_clock;

        let log = JournalLog::new(FromFacts);
        let body = with_phy_module(&log, |mut module, _sensor| {
            assert!(!module.clocks().holds(ModemClockModule::Phy));
            module.take_down(|_hardware| modem_bus_clock(&log))
        });
        assert_eq!(body, Some(RegModemClkEn::Enabled));
        assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
    }

    /// Two guards of a pass inside the PHY's module do not stand at once:
    /// each borrows the view (`Clocked::calibrating`, `Clocked::protecting`), so one module is
    /// held once. Each opening after the first is as the first.
    #[test]
    fn a_second_calibration_makes_the_first_one_s_accesses() {
        use crate::radio::over_journal::with_phy_module;
        use oer_portable_machine_model::JournalLog;

        let log = JournalLog::new(FromFacts);
        with_phy_module(&log, |mut module, _sensor| {
            let mut clocked = module.clocked();
            let mut from = log.accesses().len();
            let mut one = || {
                drop(clocked.calibrating());
                let made = log.accesses().split_off(from);
                from = log.accesses().len();
                made.iter()
                    .map(|access| (access.place(), access.direction))
                    .collect::<std::vec::Vec<_>>()
            };
            let first = one();
            assert!(!first.is_empty());
            assert_eq!(one(), first);
        });
    }

    /// The take-down's frame over a domain on a journal whose clock words
    /// answer what was written: the module's clock held before it (as a
    /// registration holds it), and after it the modem's register bus clock,
    /// which the module's last release closes last, reads disabled again.
    #[test]
    fn the_take_down_frame_releases_the_module_s_clock() {
        use crate::radio::over_journal::with_phy_module;
        use oer_portable_machine_model::JournalLog;
        use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
        use oer_soc_espressif_esp32s31_testing_models::radio::modem_bus_clock;

        let log = JournalLog::new(FromFacts);
        let (held, body) = with_phy_module(&log, |mut module, _sensor| {
            let _clocked = module.clocked();
            let held = modem_bus_clock(&log);
            let body = module.take_down(|_hardware| modem_bus_clock(&log));
            (held, body)
        });
        assert_eq!(held, Some(RegModemClkEn::Enabled));
        assert_eq!(body, Some(RegModemClkEn::Enabled), "the body runs clocked");
        assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
    }
}
