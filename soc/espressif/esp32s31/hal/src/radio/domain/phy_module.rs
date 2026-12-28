//! The PHY module: the radio's domain, the PHY's right and the analog bus,
//! held together in the PHY's owner's place.
//!
//! [`RadioDomain::phy_module`] makes the module with no write: it holds the
//! radio's domain and the PHY's right, so nothing else reaches the PHY's
//! registers while it lives. Whether `PERIPH_PHY_MODULE`'s modem clocks are
//! held is the domain's accounting's to know, and no value outside the
//! module says it: [`PhyModule::clocked`] holds them (the modem's register
//! bus is clocked only by that hold), a hold of what is held writing
//! nothing, and lends [`Clocked`], the one view that lends the PHY's
//! registers. [`Clocked::release`] takes the view and switches the clocks
//! off; a view let go leaves them held. So a PHY whose module clock is off
//! cannot be written; at rest it is read through
//! [`PhyModule::registers_at_rest`].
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
use crate::radio::phy::registers::{ChipPlacement, RadioPlacement};
use crate::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;

/// The PHY's module: the radio's domain, the PHY's right and the analog
/// bus.
#[must_use = "the PHY's place is made from its module"]
pub struct PhyModule<'a, P: RadioPlacement = ChipPlacement> {
    radio: &'a mut RadioDomain<P>,
    _right: &'a mut PhyStateRight<ChipPhy>,
    bus: &'a mut AnalogBus<P::I2c, P::I2cRam>,
}

impl<P: RadioPlacement> RadioDomain<P> {
    /// The PHY's module over the radio's domain, the PHY's right and the
    /// analog bus, with no write: its clocks are held only by
    /// [`PhyModule::clocked`].
    pub const fn phy_module<'a>(
        &'a mut self,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus<P::I2c, P::I2cRam>,
    ) -> PhyModule<'a, P> {
        PhyModule {
            radio: self,
            _right: right,
            bus,
        }
    }
}

#[cfg(test)]
impl<'a> PhyModule<'a> {
    /// The view over a host test's domain, its clocks taken as held without
    /// a write: the host's domain has no registers behind it.
    pub(crate) fn clocked_for_host_test(&mut self) -> Clocked<'_, 'a> {
        Clocked { module: self }
    }
}

impl<'a, P: RadioPlacement> PhyModule<'a, P> {
    /// The PHY's registers and route state lent at rest, with no hold of
    /// the clock: a reading of what a boot or a take-down left. Nothing
    /// holds the modem's clocks for it; the caller clocks the bus it reads.
    pub fn registers_at_rest(&mut self) -> PhyHardware<'_, P> {
        self.radio.phy_hardware(self.bus)
    }

    /// The module with its clocks held (`modem_clock_module_enable`: a
    /// registration's or a wake's `esp_phy_enable`, or the take-down's
    /// writes). The first hold ORs the monotonic modem ICG maps in and
    /// switches on the dependencies no other module holds; a hold of a
    /// module held already writes nothing.
    pub fn clocked(&mut self) -> Clocked<'_, 'a, P> {
        self.radio.acquire_module(ModemClockModule::Phy);
        Clocked { module: self }
    }

    /// The radio's domain, reached through the module: what it lends needs
    /// the PHY's right, which the module holds.
    pub fn radio(&mut self) -> &mut RadioDomain<P> {
        self.radio
    }

    /// The PHY's take-down as one frame: the module's clocks held, the PHY's
    /// registers lent to `run` for the take-down's own writes, then the
    /// calibration module's clocks released and, last, the PHY module's. The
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
        clocked.release_calibration_clocks();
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
pub struct Clocked<'m, 'a, P: RadioPlacement = ChipPlacement> {
    module: &'m mut PhyModule<'a, P>,
}

impl<'m, 'a, P: RadioPlacement> Clocked<'m, 'a, P> {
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
    /// go. No caller holds or releases the calibration module itself.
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

    /// Release the PHY calibration module's modem clocks: the calibration
    /// guard's end and the take-down's. A module not held changes nothing.
    fn release_calibration_clocks(&mut self) {
        self.module
            .radio
            .release_module(ModemClockModule::PhyCalibration);
    }

    /// Lend the PHY's registers and route state.
    pub fn hardware(&mut self) -> PhyHardware<'_, P> {
        self.module.radio.phy_hardware(self.module.bus)
    }

    /// The PHY's registers and route state for the view's whole borrow.
    pub fn into_hardware(self) -> PhyHardware<'m, P> {
        self.module.radio.phy_hardware(self.module.bus)
    }

    /// Lend the PHY's registers with the powered temperature sensor beside
    /// them.
    pub fn sensed<'h>(&'h mut self, sensor: Reader<'h, P::Tsens>) -> SensedHardware<'h, P> {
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
pub struct Protecting<'m, 'a, P: RadioPlacement = ChipPlacement> {
    clocked: Clocked<'m, 'a, P>,
}

impl<P: RadioPlacement> Protecting<'_, '_, P> {
    /// Lend the PHY's registers with the request to the arbiter.
    pub fn loan(&mut self) -> PhyLoan<'_, P> {
        let module = &mut *self.clocked.module;
        module.radio.phy_loan(module.bus)
    }
}

impl<P: RadioPlacement> Drop for Protecting<'_, '_, P> {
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
pub struct Calibrating<'m, 'a, P: RadioPlacement = ChipPlacement> {
    clocked: Clocked<'m, 'a, P>,
}

impl<P: RadioPlacement> Calibrating<'_, '_, P> {
    /// The PHY's registers.
    pub fn hardware(&mut self) -> PhyHardware<'_, P, WithCalibration> {
        self.clocked.hardware().with_calibration()
    }

    /// The PHY's registers with the powered temperature sensor beside them.
    pub fn sensed<'h>(
        &'h mut self,
        sensor: Reader<'h, P::Tsens>,
    ) -> SensedHardware<'h, P, WithCalibration> {
        SensedHardware::new(self.hardware(), sensor)
    }
}

impl<P: RadioPlacement> Drop for Calibrating<'_, '_, P> {
    /// The calibration module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.clocked.release_calibration_clocks();
    }
}

#[cfg(test)]
mod tests {
    use super::ModemClockModule;

    /// A module the accounting does not hold: its release releases nothing,
    /// and it stays free.
    #[test]
    fn a_module_not_held_is_released_without_a_write() {
        let mut radio = super::super::tests::radio_domain();
        let mut right = super::PhyStateRight::issued();
        let mut bus = super::super::tests::host_bus();
        {
            let mut module = radio.phy_module(&mut right, &mut bus);
            module.clocked_for_host_test().release();
        }
        assert!(!radio.module_held(ModemClockModule::Phy));
        right.returned();
        let _parts = radio.into_parts();
    }

    /// The calibration guard over a domain on a journal: the calibration
    /// module held while it lives, released at its end, the PHY module's
    /// hold untouched.
    #[test]
    fn the_calibration_guard_releases_the_calibration_module() {
        use crate::radio::phy::registers::journal::{RadioMemories, with_phy_module};
        use oer_portable_machine_model::{AsWritten, JournalLog};

        let mut log = JournalLog::new(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let (inside, after, phy) = with_phy_module(&log, memories, |mut module, _sensor| {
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
        })
        .expect("each memory holds its block's window");
        assert!(inside);
        assert!(!after, "the guard's end releases the calibration module");
        assert!(
            phy,
            "the PHY module's hold is the PHY's guard's, not this one's"
        );
    }

    /// The take-down's frame releases the calibration module too: held
    /// before the frame (as a registration let go inside its calibration
    /// leaves it; the accounting's hold, since the guard ends before the
    /// frame can begin), free after it.
    #[test]
    fn the_take_down_frame_releases_the_calibration_module() {
        use crate::radio::phy::registers::journal::{RadioMemories, with_phy_module};
        use oer_portable_machine_model::{AsWritten, JournalLog};

        let mut log = JournalLog::new(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let (before, after) = with_phy_module(&log, memories, |mut module, _sensor| {
            let _clocked = module.clocked();
            module
                .radio
                .acquire_module(ModemClockModule::PhyCalibration);
            let before = module.radio().module_held(ModemClockModule::PhyCalibration);
            module.take_down(|_hardware| ());
            (
                before,
                module.radio().module_held(ModemClockModule::PhyCalibration),
            )
        })
        .expect("each memory holds its block's window");
        assert!(before, "the calibration module is held before the frame");
        assert!(!after, "the frame releases the calibration module");
    }

    /// The take-down's frame over a domain on a journal whose clock words
    /// answer what was written: the module's clock held before it (as a
    /// registration holds it), and after it the modem's register bus clock,
    /// which the module's last release closes last, reads disabled again.
    #[test]
    fn the_take_down_frame_releases_the_module_s_clock() {
        use crate::radio::phy::registers::journal::{
            RadioMemories, modem_bus_clock, with_phy_module,
        };
        use oer_portable_machine_model::{AsWritten, JournalLog};
        use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;

        let mut log = JournalLog::new(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let (held, body) = with_phy_module(&log, memories, |mut module, _sensor| {
            let _clocked = module.clocked();
            let held = modem_bus_clock(&log);
            let body = module.take_down(|_hardware| modem_bus_clock(&log));
            (held, body)
        })
        .expect("each memory holds its block's window");
        assert_eq!(held, Some(RegModemClkEn::Enabled));
        assert_eq!(body, Some(RegModemClkEn::Enabled), "the body runs clocked");
        assert_eq!(modem_bus_clock(&log), Some(RegModemClkEn::Disabled));
    }
}
