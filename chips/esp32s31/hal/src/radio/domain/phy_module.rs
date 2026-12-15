//! The PHY module: the radio's domain, the PHY's right and the analog bus,
//! held together in the PHY's owner's place.
//!
//! [`RadioDomain::phy_module`] makes the module with no write: it holds the
//! radio's domain and the PHY's right, so nothing else reaches the PHY's
//! registers while it lives. The hold of `PERIPH_PHY_MODULE`'s modem clocks
//! is a level inside it, whose guard is the PHY's owner's (the radio PHY
//! crate's core): [`PhyModule::open_clock`] holds the clocks (the modem's
//! register bus is clocked only by that hold) and gives the proof that
//! they are on, [`PhyModule::close_clock`] takes the proof and releases
//! them. The PHY's registers are lent only against the proof
//! ([`PhyModule::hardware`], [`PhyModule::loan`]), so a PHY whose module
//! clock is off cannot be written; at rest they are read through
//! [`PhyModule::registers_at_rest`].
//!
//! The proof is made only here:
//!
//! ```compile_fail,E0451
//! use oer_chips_esp32s31_hal::radio::domain::PhyClockOn;
//! fn forge() -> PhyClockOn {
//!     PhyClockOn { _private: () }
//! }
//! ```
//!
//! and a close takes it, so nothing is lent after the close:
//!
//! ```compile_fail,E0382
//! use oer_chips_esp32s31_hal::radio::domain::{PhyClockOn, PhyModule};
//! fn after_close(module: &mut PhyModule<'_>, on: PhyClockOn) {
//!     module.close_clock(on);
//!     let _registers = module.hardware(&on);
//! }
//! ```
use super::{ChipPhy, ModemClockModule, PhyHardware, PhyLoan, PhyStateRight, PhyTakeDown};
use super::{RadioDomain, SharedRadioState};
use crate::radio::modem::ownership::CoexistenceBlocks as _;
use crate::radio::phy::registers::{AnalogBus, ChipPlacement, RadioPlacement};

/// The proof that the PHY module's modem clocks are held: made only by
/// the module's take and by [`PhyModule::open_clock`], taken by
/// [`PhyModule::close_clock`]. Neither `Copy` nor `Clone`.
#[must_use = "the proof is what lends the PHY's registers"]
pub struct PhyClockOn {
    _private: (),
}

/// The PHY's module: the radio's domain, the PHY's right and the analog
/// bus. Its clocks are held between [`PhyModule::open_clock`] and
/// [`PhyModule::close_clock`], by the PHY's guard.
#[must_use = "the PHY's place is made from its module"]
pub struct PhyModule<'a, P: RadioPlacement = ChipPlacement> {
    radio: &'a mut RadioDomain<P>,
    _right: &'a mut PhyStateRight<ChipPhy>,
    bus: &'a mut AnalogBus<P>,
}

impl<P: RadioPlacement> RadioDomain<P> {
    /// The PHY's module over the radio's domain, the PHY's right and the
    /// analog bus, with no write: its clocks are held only by
    /// [`PhyModule::open_clock`].
    pub const fn phy_module<'a>(
        &'a mut self,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus<P>,
    ) -> PhyModule<'a, P> {
        PhyModule {
            radio: self,
            _right: right,
            bus,
        }
    }
}

impl<'a> PhyModule<'a> {
    /// The PHY's registers with the powered temperature sensor beside
    /// them, against the clock's proof.
    pub fn sensed<'h>(
        &'h mut self,
        on: &PhyClockOn,
        sensor: &'h crate::peripherals::temperature_sensor::PoweredTemperature<'_>,
    ) -> crate::system::owner::SensedHardware<'h> {
        crate::system::owner::SensedHardware::new(self.hardware(on), sensor.reader())
    }

    /// A module over a host test's domain, its clock taken as on without
    /// a write: the host's domain has no registers behind it. Its drop
    /// releases a module the accounting does not hold, which writes
    /// nothing.
    #[cfg(test)]
    pub(crate) fn for_host_test(
        radio: &'a mut RadioDomain,
        right: &'a mut PhyStateRight<ChipPhy>,
        bus: &'a mut AnalogBus,
    ) -> (Self, PhyClockOn) {
        (
            Self {
                radio,
                _right: right,
                bus,
            },
            PhyClockOn { _private: () },
        )
    }
}

impl<'a, P: RadioPlacement> PhyModule<'a, P> {
    /// The PHY's registers and route state lent at rest, with no proof of
    /// the clock: a reading of what a boot or a take-down left. Nothing
    /// holds the modem's clocks for it; the caller clocks the bus it reads.
    pub fn registers_at_rest(&mut self) -> PhyHardware<'_, P> {
        self.radio.phy_hardware(self.bus)
    }

    /// RF closed, or the PHY taken down: the PHY module's clocks released
    /// (`modem_clock_module_disable` at the last `esp_phy_disable`); only
    /// dependencies no other module holds are switched off.
    pub fn close_clock(&mut self, _on: PhyClockOn) {
        self.radio.release_module(ModemClockModule::Phy);
    }

    /// The PHY module's clocks held (`modem_clock_module_enable`: a
    /// registration's or a wake's `esp_phy_enable`, or the take-down's
    /// writes): the monotonic modem ICG maps are ORed in, then only
    /// dependencies no other module holds are switched on; a hold of a
    /// module held already changes nothing.
    pub fn open_clock(&mut self) -> PhyClockOn {
        self.radio.acquire_module(ModemClockModule::Phy);
        PhyClockOn { _private: () }
    }

    /// One registration's or wake's calibration as a level: the PHY
    /// calibration module's modem clocks held (ESP-IDF's
    /// `phy_module_enable`), against the proof that the PHY module's are,
    /// for the life of the guard, which lends the PHY's registers; its
    /// destructor releases them, whatever the calibration's outcome and
    /// also when its future is let go. No caller holds or releases the
    /// calibration module itself.
    pub fn calibrating(&mut self, _on: &PhyClockOn) -> Calibrating<'_, 'a, P> {
        self.radio.acquire_module(ModemClockModule::PhyCalibration);
        Calibrating { module: self }
    }

    /// Release the PHY calibration module's modem clocks: the calibration
    /// guard's end and the take-down's. A module not held changes nothing.
    fn release_calibration_clocks(&mut self) {
        self.radio.release_module(ModemClockModule::PhyCalibration);
    }

    /// Lend the PHY's registers and route state, against the clock's proof.
    pub fn hardware(&mut self, _on: &PhyClockOn) -> PhyHardware<'_, P> {
        self.radio.phy_hardware(self.bus)
    }

    /// Lend the PHY's registers with the grant-protect request, against the
    /// clock's proof.
    pub fn loan(&mut self, _on: &PhyClockOn) -> PhyLoan<'_, P> {
        self.radio.phy_loan(self.bus)
    }

    /// The radio's domain, reached through the module: what it lends needs
    /// the PHY's right, which the module holds.
    pub fn radio(&mut self) -> &mut RadioDomain<P> {
        self.radio
    }

    /// The PHY's registers and route state for a channel operation, lent
    /// against the clock's proof.
    pub(crate) fn parts_mut(
        &mut self,
        _on: &PhyClockOn,
    ) -> (
        &mut crate::radio::phy::RadioPhyRegisters<P>,
        &mut super::PhyRouteState,
        &mut AnalogBus<P>,
    ) {
        let (registers, restore) = self.radio.phy_parts_mut();
        (registers, restore, self.bus)
    }

    /// End the PHY's obligation in this domain, its take-down's part here:
    /// the grant-protect request is withdrawn where it is programmed. No
    /// wait and no refusal.
    pub fn end_obligations(&mut self) {
        let SharedRadioState {
            registers,
            phy_grant_protected,
            ..
        } = &mut self.radio.state;
        if *phy_grant_protected {
            crate::radio::coex::PhyGrantProtect::new(
                crate::radio::modem::CoexGrantTimerRegisters::new(
                    registers.coexistence.grant_timer(),
                ),
                super::CoexPtiTable::VENDOR.pti(crate::radio::coex::PHY_GRANT_PROTECT_EVENT),
                phy_grant_protected,
            )
            .withdraw();
        }
    }

    /// The PHY's take-down as one frame: the module's clocks held (a hold
    /// of a module held already changes nothing), the obligations ended,
    /// the PHY's registers lent to `run` for the take-down's own writes,
    /// then the calibration module's clocks released and, last, the PHY
    /// module's. The frame takes the clock's proof and gives it back
    /// itself: its body is lent the registers and not the module, so it can
    /// neither keep the clocks held nor release them, and no caller has a
    /// release to forget.
    ///
    /// ```compile_fail,E0499
    /// use oer_chips_esp32s31_hal::radio::domain::PhyModule;
    /// fn body_keeps_the_clock(module: &mut PhyModule<'_>) {
    ///     module.take_down(|_hardware| {
    ///         let _on = module.open_clock();
    ///     });
    /// }
    /// ```
    pub fn take_down<R>(&mut self, run: impl FnOnce(&mut PhyHardware<'_, P>) -> R) -> R {
        let on = self.open_clock();
        self.end_obligations();
        let answer = run(&mut self.hardware(&on));
        self.release_calibration_clocks();
        self.close_clock(on);
        answer
    }

    /// Record what the PHY's take-down's bounded writes did, as the last
    /// take-down's.
    pub fn record_take_down(&mut self, record: PhyTakeDown) {
        self.radio.state.last_phy_take_down = Some(record);
    }
}

/// The PHY calibration module's clocks held for one registration's or
/// wake's calibration ([`PhyModule::calibrating`]): it lends the PHY's
/// registers, and its destructor releases the calibration module.
#[must_use = "letting the guard go releases the calibration module's clocks"]
pub struct Calibrating<'m, 'a, P: RadioPlacement = ChipPlacement> {
    module: &'m mut PhyModule<'a, P>,
}

impl<P: RadioPlacement> Calibrating<'_, '_, P> {
    /// The PHY's registers, against the clock's proof.
    pub fn hardware(&mut self, on: &PhyClockOn) -> PhyHardware<'_, P> {
        self.module.hardware(on)
    }
}

impl Calibrating<'_, '_> {
    /// The PHY's registers with the powered temperature sensor beside
    /// them, against the clock's proof.
    pub fn sensed<'h>(
        &'h mut self,
        on: &PhyClockOn,
        sensor: &'h crate::peripherals::temperature_sensor::PoweredTemperature<'_>,
    ) -> crate::system::owner::SensedHardware<'h> {
        self.module.sensed(on, sensor)
    }
}

impl<P: RadioPlacement> Drop for Calibrating<'_, '_, P> {
    /// The calibration module's release: no wait and no refusal.
    fn drop(&mut self) {
        self.module.release_calibration_clocks();
    }
}

#[cfg(test)]
mod tests {
    use super::{ModemClockModule, PhyModule};

    /// A module the accounting does not hold: its close releases nothing,
    /// and it stays free.
    #[test]
    fn a_module_not_held_closes_and_drops_without_a_write() {
        let mut radio = super::super::tests::radio_domain();
        let mut right = super::PhyStateRight::issued();
        let mut bus = super::super::tests::host_bus();
        {
            let (mut module, on) = PhyModule::for_host_test(&mut radio, &mut right, &mut bus);
            module.close_clock(on);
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
        use oer_tools_test_journal::{AsWritten, JournalLog};

        let mut log = JournalLog::new(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let (inside, after, phy) = with_phy_module(&log, memories, |module| {
            let on = module.open_clock();
            let calibrating = module.calibrating(&on);
            let inside = calibrating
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
        use oer_tools_test_journal::{AsWritten, JournalLog};

        let mut log = JournalLog::new(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let (before, after) = with_phy_module(&log, memories, |module| {
            let _on = module.open_clock();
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
        use oer_chips_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
        use oer_tools_test_journal::{AsWritten, JournalLog};

        let mut log = JournalLog::new(AsWritten);
        let memories = RadioMemories::new(&mut log, 0);
        let (held, body) = with_phy_module(&log, memories, |module| {
            let _on = module.open_clock();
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
