//! The PHY module: the radio's domain, the PHY's right and the analog bus,
//! held together in the PHY's owner's place.
//!
//! [`RadioDomain::phy_module`] makes the module with no write: it holds the
//! radio's domain and the PHY's right, so nothing else reaches the PHY's
//! registers while it lives. Whether `PERIPH_PHY_MODULE`'s modem clocks are
//! held is the domain's accounting's to know, and no value outside the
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
//! use oer_soc_espressif_esp32s31_hal::radio::domain::{Clocked, PhyModule};
//! fn forge<'m, 'a>(module: &'m mut PhyModule<'a>) -> Clocked<'m, 'a> {
//!     Clocked { module }
//! }
//! ```
//!
//! and a release takes it, so nothing is lent after it:
//!
//! ```compile_fail,E0382
//! use oer_soc_espressif_esp32s31_hal::radio::domain::PhyModule;
//! fn after_release(module: &mut PhyModule<'_>) {
//!     let mut clocked = module.clocked();
//!     clocked.release();
//!     let _registers = clocked.hardware();
//! }
//! ```
use super::RadioDomain;
use super::{
    ChipPhy, ModemClockModule, PhyHardware, PhyLoan, PhyStateRight, PhyTakeDown, WithCalibration,
};
use crate::peripherals::temperature_sensor::Reader;
use crate::places::ChipPlaces;
use crate::radio::owner::SensedHardware;
use crate::radio::phy::{FrontEndRead, front_end_read};
use crate::radio::places::RadioPlaces;
use oer_soc_espressif_esp32s31_pac::instances;

/// The PHY's module: the radio's domain, the PHY's right and the analog
/// bus.
#[must_use = "the PHY's place is made from its module"]
pub struct PhyModule<'a, P: RadioPlaces = ChipPlaces> {
    radio: &'a mut RadioDomain<P>,
    _right: &'a mut PhyStateRight<ChipPhy>,
    bus: &'a mut crate::radio::places::RadioAnalogBus<P>,
}

impl<P: RadioPlaces> RadioDomain<P> {
    /// The PHY's module over the radio's domain, the PHY's right and the
    /// analog bus, with no write: its clocks are held only by
    /// [`PhyModule::clocked`].
    pub const fn phy_module<'a>(
        &'a mut self,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut crate::radio::places::RadioAnalogBus<P>,
    ) -> PhyModule<'a, P> {
        PhyModule {
            radio: self,
            _right: right,
            bus,
        }
    }
}

impl<'a, P: RadioPlaces> PhyModule<'a, P> {
    /// A diagnostic's reading of the front end's settings at rest: what a boot or a take-down left. The
    /// module's clocks are held for the reading, which is lent nothing that writes, and released
    /// behind it. The baseband is not read so: its own gates are not this
    /// module's, and a load behind them does not end
    /// (HW_S31_BASEBAND_GATES_OFF_AT_BRING_UP_20261211).
    ///
    /// ```compile_fail,E0596
    /// use oer_soc_espressif_esp32s31_hal::radio::domain::PhyModule;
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
        if !self.radio.module_held(ModemClockModule::Phy) {
            self.radio.acquire_module(ModemClockModule::Phy);
        }
        Clocked { module: self }
    }

    /// The radio's domain, reached through the module: what it lends needs
    /// the PHY's right, which the module holds.
    pub fn radio(&mut self) -> &mut RadioDomain<P> {
        self.radio
    }

    /// The PHY's take-down as one frame: the module's clocks on, the PHY's
    /// registers lent to `run` for the take-down's own writes, then the module's clocks
    /// released. No calibration stands here: its guard borrows the module and ended before. The
    /// frame's body is lent the registers and not the module, so it can
    /// neither keep the clocks held nor release them, and no caller has a
    /// release to forget.
    ///
    /// ```compile_fail,E0500
    /// use oer_soc_espressif_esp32s31_hal::radio::domain::PhyModule;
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

    /// Record what the PHY's take-down's bounded writes did, as the last
    /// take-down's.
    pub fn record_take_down(&mut self, record: PhyTakeDown) {
        self.radio.state.last_phy_take_down = Some(record);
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
        self.module.radio.release_module(ModemClockModule::Phy);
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
    /// use oer_soc_espressif_esp32s31_hal::radio::domain::Clocked;
    /// fn twice(clocked: &mut Clocked<'_, '_>) {
    ///     let first = clocked.calibrating();
    ///     let _second = clocked.calibrating();
    ///     drop(first);
    /// }
    /// ```
    pub fn calibrating(&mut self) -> Calibrating<'_, 'a, P> {
        self.module
            .radio
            .acquire_module(ModemClockModule::PhyCalibration);
        Calibrating {
            clocked: Clocked {
                module: &mut *self.module,
            },
        }
    }

    /// Lend the PHY's registers.
    pub fn hardware(&mut self) -> PhyHardware<'_, P> {
        self.module.radio.phy_hardware(self.module.bus)
    }

    /// The PHY's registers for the view's whole borrow.
    pub fn into_hardware(self) -> PhyHardware<'m, P> {
        self.module.radio.phy_hardware(self.module.bus)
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
        self.module
            .radio
            .acquire_module(ModemClockModule::Coexistence);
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
        let module = &mut *self.clocked.module;
        module.radio.phy_loan(module.bus)
    }
}

impl<P: RadioPlaces> Drop for Protecting<'_, '_, P> {
    /// The coexistence module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.clocked
            .module
            .radio
            .release_module(ModemClockModule::Coexistence);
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
            .radio
            .release_module(ModemClockModule::PhyCalibration);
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
        use crate::radio::phy::registers::journal::with_phy_module;
        use oer_portable_machine_model::JournalLog;

        let log = JournalLog::new(FromFacts);
        let (inside, after, phy) = with_phy_module(&log, |mut module, _sensor| {
            let mut clocked = module.clocked();
            let calibrating = clocked.calibrating();
            let inside = calibrating
                .clocked
                .module
                .radio
                .module_held(ModemClockModule::PhyCalibration);
            drop(calibrating);
            (
                inside,
                module.radio().module_held(ModemClockModule::PhyCalibration),
                module.radio().module_held(ModemClockModule::Phy),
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
        use crate::radio::phy::registers::journal::with_phy_module;
        use oer_portable_machine_model::JournalLog;
        use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
        use oer_soc_espressif_esp32s31_testing_models::radio::modem_bus_clock;

        let log = JournalLog::new(FromFacts);
        let body = with_phy_module(&log, |mut module, _sensor| {
            assert!(!module.radio().module_held(ModemClockModule::Phy));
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
        use crate::radio::phy::registers::journal::with_phy_module;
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
        use crate::radio::phy::registers::journal::with_phy_module;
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
